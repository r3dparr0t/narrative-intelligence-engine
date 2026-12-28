//! Story storage (DEC-018): the v1 → v2 migration upgrades an existing database
//! in place, and the judgement gate is enforced by the schema itself.

use nie_domain::{
    Block, BlockKind, BlockTree, DecodedSource, DocumentId, JudgementId, JudgementKind,
    MembershipId, MembershipRole, MembershipTarget, ParsedDocument, RawSource, RevisionId,
    SourceRootId, Story, StoryId, StoryJudgement, StoryMembership, VaultPath,
};
use nie_storage::{
    NewDocumentRecord, ParseRecord, RevisionPayload, RevisionRecord, ScanCommit, Store,
    DATABASE_FILE, SCHEMA_VERSION,
};
use tempfile::tempdir;
use uuid::Uuid;

fn parsed_for(bytes: &[u8]) -> ParsedDocument {
    let source = DecodedSource::decode(RawSource::new(bytes.to_vec())).unwrap();
    let blocks = vec![Block::new(
        BlockKind::Paragraph,
        source.raw_span(0, source.raw_len()).unwrap(),
        vec![],
    )];
    ParsedDocument::new(
        BlockTree::build(&source, blocks).unwrap(),
        vec![],
        "v1".into(),
    )
}

#[test]
fn a_v1_database_upgrades_in_place_and_story_tables_work() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let doc = DocumentId::from_uuid(Uuid::from_u128(1));
    let rev = RevisionId::from_uuid(Uuid::from_u128(1));
    let bytes: &[u8] = "داستان قدیمی\n".as_bytes();

    // A database as schema v1 left it: same tables minus the story ones,
    // user_version = 1, with a real document inside. (Built with the current
    // code, then rolled back to the v1 shape — the v1 tables are unchanged
    // by the migration, which only adds tables.)
    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut commit = ScanCommit::empty(root, 100, 200);
        commit.created.push(NewDocumentRecord {
            document_id: doc,
            path: VaultPath::new("a.md").unwrap(),
            revision: RevisionRecord {
                revision_id: rev,
                document_id: doc,
                payload: RevisionPayload::Decoded {
                    raw: RawSource::new(bytes.to_vec()),
                    bom_len: 0,
                },
            },
        });
        commit.parses.push(ParseRecord {
            revision_id: rev,
            parsed: parsed_for(bytes),
        });
        store.commit_scan(commit).unwrap();
    }
    {
        let conn = rusqlite::Connection::open(data.join(DATABASE_FILE)).unwrap();
        conn.execute_batch(
            "DROP TABLE relation_evidence_assignment;
             DROP TABLE relation_link;
             DROP TABLE relation_judgement;
             DROP TABLE motif_occurrence_assignment;
             DROP TABLE motif_link;
             DROP TABLE motif_judgement;
             DROP TABLE entity_mention_assignment;
             DROP TABLE entity_link;
             DROP TABLE entity_judgement;
             DROP TABLE embedding_chunk;
             DROP TABLE motif_candidate_judgement;
             DROP TABLE motif_occurrence;
             DROP TABLE motif_candidate;
             DROP TABLE motif;
             DROP TABLE relation_candidate_judgement;
             DROP TABLE relation_evidence;
             DROP TABLE relation_candidate;
             DROP TABLE relation;
             DROP TABLE entity_candidate_judgement;
             DROP TABLE entity_mention;
             DROP TABLE entity_candidate;
             DROP TABLE entity;
             DROP TABLE story_membership_candidate_judgement;
             DROP TABLE story_membership_candidate;
             DROP TABLE continuity_judgement;
             DROP TABLE story_link;
             DROP TABLE story_membership;
             DROP TABLE story_judgement;
             DROP TABLE story;
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    // Reopening migrates to the current schema without losing the document or its bytes.
    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    let docs = store.documents(root).unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(store.raw_bytes(rev).unwrap().bytes(), bytes);
    assert!(store.stories().unwrap().is_empty());

    // And the story tables are usable on the migrated database.
    let judgement = StoryJudgement::new(
        JudgementId::from_uuid(Uuid::from_u128(10)),
        JudgementKind::AcceptCandidate,
        "منوچهر",
        None,
        Some("test".into()),
        300,
    )
    .unwrap();
    let story = Story::new(StoryId::from_uuid(Uuid::from_u128(11)), "کاتب", None, 300).unwrap();
    let membership = StoryMembership::new(
        MembershipId::from_uuid(Uuid::from_u128(12)),
        story.id(),
        MembershipTarget::Document(doc),
        MembershipRole::Primary,
        judgement.id(),
        300,
    );
    store
        .create_story_with_membership(&story, &membership, &judgement)
        .unwrap();
    assert_eq!(store.stories().unwrap().len(), 1);
    assert_eq!(store.memberships_of(story.id(), false).unwrap().len(), 1);
    assert_eq!(store.story_judgements().unwrap().len(), 1);

    // The gate is in the schema: a membership naming a judgement that does
    // not exist cannot be inserted even by raw SQL with foreign keys on.
    let conn = rusqlite::Connection::open(data.join(DATABASE_FILE)).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let refused = conn.execute(
        "INSERT INTO story_membership
             (membership_id, story_id, document_id, role, judgement_id, created_at)
         VALUES (?1, ?2, ?3, 'primary', ?4, 400)",
        rusqlite::params![
            Uuid::from_u128(99).to_string(),
            story.id().as_uuid().to_string(),
            doc.as_uuid().to_string(),
            Uuid::from_u128(98).to_string(),
        ],
    );
    assert!(refused.is_err(), "no judgement row, no membership");
}

#[test]
fn a_v7_database_upgrades_in_place_and_judgements_survive_the_rebuild() {
    // DEC-028: schema v8 widens the judgement-kind CHECK by rebuilding
    // story_judgement; every row is copied, none rewritten or lost.
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let doc = DocumentId::from_uuid(Uuid::from_u128(1));
    let rev = RevisionId::from_uuid(Uuid::from_u128(1));
    let bytes: &[u8] = "داستان قدیمی\n".as_bytes();
    let story = Story::new(StoryId::from_uuid(Uuid::from_u128(11)), "کاتب", None, 300).unwrap();
    let membership = StoryMembership::new(
        MembershipId::from_uuid(Uuid::from_u128(12)),
        story.id(),
        MembershipTarget::Document(doc),
        MembershipRole::Primary,
        JudgementId::from_uuid(Uuid::from_u128(10)),
        300,
    );
    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut commit = ScanCommit::empty(root, 100, 200);
        commit.created.push(NewDocumentRecord {
            document_id: doc,
            path: VaultPath::new("a.md").unwrap(),
            revision: RevisionRecord {
                revision_id: rev,
                document_id: doc,
                payload: RevisionPayload::Decoded {
                    raw: RawSource::new(bytes.to_vec()),
                    bom_len: 0,
                },
            },
        });
        commit.parses.push(ParseRecord {
            revision_id: rev,
            parsed: parsed_for(bytes),
        });
        store.commit_scan(commit).unwrap();
        let judgement = StoryJudgement::new(
            JudgementId::from_uuid(Uuid::from_u128(10)),
            JudgementKind::AcceptCandidate,
            "منوچهر",
            Some("خودش است".into()),
            Some("test".into()),
            300,
        )
        .unwrap();
        store
            .create_story_with_membership(&story, &membership, &judgement)
            .unwrap();
    }
    // Roll back to the v7 shape: the narrower kind CHECK, user_version = 7.
    {
        let conn = rusqlite::Connection::open(data.join(DATABASE_FILE)).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE relation_evidence_assignment;
             DROP TABLE relation_link;
             DROP TABLE relation_judgement;
             DROP TABLE motif_occurrence_assignment;
             DROP TABLE motif_link;
             DROP TABLE motif_judgement;
             DROP TABLE entity_mention_assignment;
             DROP TABLE entity_link;
             DROP TABLE entity_judgement;
             CREATE TABLE story_judgement_v7 (
                 judgement_id  TEXT PRIMARY KEY,
                 kind          TEXT NOT NULL CHECK (kind IN
                                   ('create_story', 'rename_story', 'add_membership',
                                    'accept_candidate', 'merge', 'unmerge', 'split',
                                    'refine_membership')),
                 decided_by    TEXT NOT NULL,
                 reason        TEXT,
                 candidate_ref TEXT,
                 created_at    INTEGER NOT NULL
             ) STRICT;
             INSERT INTO story_judgement_v7 SELECT * FROM story_judgement;
             DROP TABLE story_judgement;
             ALTER TABLE story_judgement_v7 RENAME TO story_judgement;
             PRAGMA user_version = 7;",
        )
        .unwrap();
    }

    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let judgements = store.story_judgements().unwrap();
    assert_eq!(judgements.len(), 1);
    assert_eq!(judgements[0].decided_by(), "منوچهر");
    assert_eq!(judgements[0].reason(), Some("خودش است"));
    assert_eq!(store.memberships_of(story.id(), false).unwrap().len(), 1);

    // The new kinds are usable on the migrated database.
    let removal = StoryJudgement::new(
        JudgementId::from_uuid(Uuid::from_u128(13)),
        JudgementKind::RemoveMembership,
        "منوچهر",
        None,
        None,
        400,
    )
    .unwrap();
    store.remove_membership(membership.id(), &removal).unwrap();
    assert!(store.memberships_of(story.id(), false).unwrap().is_empty());
    assert_eq!(store.memberships_of(story.id(), true).unwrap().len(), 1);
    assert_eq!(store.story_judgements().unwrap().len(), 2);
}
