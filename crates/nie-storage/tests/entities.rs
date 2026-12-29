//! Entity and relation candidate storage (DEC-023): the v4 → v5
//! migration upgrades an existing database in place, mentions dedupe,
//! and a rejected name does not resurface under the same kind, while
//! another kind may still queue (DEC-023, author's 2026-12-29 choice).

use nie_domain::{
    Block, BlockKind, BlockTree, CandidateDecision, DecodedSource, DocumentId, EntityId,
    EntityKind, JudgementId, ParsedDocument, ProposalSource, RawSource, ReviewState, RevisionId,
    SourceRootId, VaultPath,
};
use nie_storage::{
    NewDocumentRecord, NewEntityCandidate, NewMention, ParseRecord, RevisionPayload,
    RevisionRecord, ScanCommit, Store, DATABASE_FILE, SCHEMA_VERSION,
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
fn a_v4_database_upgrades_in_place_and_entity_candidates_work() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let document_id = DocumentId::from_uuid(Uuid::from_u128(1));
    let revision_id = RevisionId::from_uuid(Uuid::from_u128(101));
    let bytes = "ایرج در تهران بود.\n".as_bytes();

    // A database as schema v4 left it: no entity/relation tables,
    // user_version = 4, with a document inside. (Built with the current
    // code, then rolled back to the v4 shape — the migration only adds
    // tables.)
    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut commit = ScanCommit::empty(root, 100, 200);
        commit.created.push(NewDocumentRecord {
            document_id,
            path: VaultPath::new("کاتب.md").unwrap(),
            revision: RevisionRecord {
                revision_id,
                document_id,
                payload: RevisionPayload::Decoded {
                    raw: RawSource::new(bytes.to_vec()),
                    bom_len: 0,
                },
            },
        });
        commit.parses.push(ParseRecord {
            revision_id,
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
             PRAGMA user_version = 4;",
        )
        .unwrap();
    }

    // Reopening migrates to v5 without losing the document.
    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    assert_eq!(store.documents(root).unwrap().len(), 1);
    assert!(store
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .is_empty());

    let proposal = |kind: EntityKind| NewEntityCandidate {
        name: "ایرج".into(),
        normalized_name: "ایرج".into(),
        kind,
        source: ProposalSource::Model,
        model_name: Some("fake".into()),
        mention: NewMention {
            document_id,
            revision_id,
            block_id: None,
            raw_start: 0,
            raw_end: "ایرج".len() as u64,
            surface_form: "ایرج".into(),
            evidence_text: "ایرج".into(),
            source: ProposalSource::Model,
        },
    };

    // Propose, propose again (same mention: duplicate, no second
    // candidate), reject as a character, then re-propose: the same
    // kind stays suppressed, another kind queues and can be accepted,
    // and the recorded rejection is preserved untouched.
    let counts = store
        .insert_entity_proposals(&[proposal(EntityKind::Character)], 300)
        .unwrap();
    assert_eq!(counts.new_candidates, 1);
    assert_eq!(counts.mentions_added, 1);
    let counts = store
        .insert_entity_proposals(&[proposal(EntityKind::Character)], 400)
        .unwrap();
    assert_eq!(counts.new_candidates, 0);
    assert_eq!(counts.duplicates, 1);

    let pending = store
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].mentions.len(), 1);
    assert_eq!(pending[0].mentions[0].evidence_text, "ایرج");
    let candidate = pending[0].id;
    store
        .judge_entity_candidate(
            JudgementId::from_uuid(Uuid::from_u128(50)),
            EntityId::from_uuid(Uuid::from_u128(51)),
            candidate,
            CandidateDecision::Reject,
            None,
            "منوچهر",
            None,
            500,
        )
        .unwrap();
    // Same kind: suppressed by the recorded rejection.
    let counts = store
        .insert_entity_proposals(&[proposal(EntityKind::Character)], 600)
        .unwrap();
    assert_eq!(counts.new_candidates, 0);
    assert_eq!(counts.suppressed, 1);
    // Another kind: queues afresh.
    let counts = store
        .insert_entity_proposals(&[proposal(EntityKind::Person)], 700)
        .unwrap();
    assert_eq!(counts.new_candidates, 1);
    assert_eq!(counts.suppressed, 0);
    let pending = store
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, EntityKind::Person);
    // And it can be accepted; the character rejection stays recorded.
    store
        .judge_entity_candidate(
            JudgementId::from_uuid(Uuid::from_u128(52)),
            EntityId::from_uuid(Uuid::from_u128(53)),
            pending[0].id,
            CandidateDecision::Accept,
            Some(EntityKind::Person),
            "منوچهر",
            None,
            800,
        )
        .unwrap();
    let entities = store.entities().unwrap();
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].entity.kind(), EntityKind::Person);
    let rejected = store
        .entity_candidates(Some(ReviewState::Rejected))
        .unwrap();
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].kind, EntityKind::Character);
}

#[test]
fn a_v8_database_upgrades_in_place_and_entity_split_works() {
    // DEC-029: schema v9 adds link/judgement/assignment tables and
    // widens the entity candidate source CHECK for split-created
    // candidates, rebuilding the table with every row copied.
    use nie_domain::{
        EntityJudgement, EntityJudgementKind, EntityLink, EntityLinkId, EntityLinkKind, MentionId,
    };

    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let document_id = DocumentId::from_uuid(Uuid::from_u128(1));
    let revision_id = RevisionId::from_uuid(Uuid::from_u128(101));
    let bytes = "ایرج آمد و ایرج رفت.\n".as_bytes();
    let entity_id = EntityId::from_uuid(Uuid::from_u128(51));

    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut commit = ScanCommit::empty(root, 100, 200);
        commit.created.push(NewDocumentRecord {
            document_id,
            path: VaultPath::new("کاتب.md").unwrap(),
            revision: RevisionRecord {
                revision_id,
                document_id,
                payload: RevisionPayload::Decoded {
                    raw: RawSource::new(bytes.to_vec()),
                    bom_len: 0,
                },
            },
        });
        commit.parses.push(ParseRecord {
            revision_id,
            parsed: parsed_for(bytes),
        });
        store.commit_scan(commit).unwrap();
        let mention = |start: u64| NewMention {
            document_id,
            revision_id,
            block_id: None,
            raw_start: start,
            raw_end: start + "ایرج".len() as u64,
            surface_form: "ایرج".into(),
            evidence_text: "ایرج".into(),
            source: ProposalSource::Frontmatter,
        };
        let proposal = |start: u64| NewEntityCandidate {
            name: "ایرج".into(),
            normalized_name: "ایرج".into(),
            kind: EntityKind::Character,
            source: ProposalSource::Frontmatter,
            model_name: None,
            mention: mention(start),
        };
        store
            .insert_entity_proposals(&[proposal(0), proposal(19)], 300)
            .unwrap();
        let candidate = store
            .entity_candidates(Some(ReviewState::Unreviewed))
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(candidate.mentions.len(), 2);
        store
            .judge_entity_candidate(
                JudgementId::from_uuid(Uuid::from_u128(50)),
                entity_id,
                candidate.id,
                CandidateDecision::Accept,
                Some(EntityKind::Character),
                "منوچهر",
                None,
                400,
            )
            .unwrap();
    }
    // Roll back to the v8 shape: no merge/split tables, the narrower
    // candidate source CHECK, user_version = 8.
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
             CREATE TABLE entity_candidate_v8 (
                 candidate_id    INTEGER PRIMARY KEY,
                 name            TEXT NOT NULL,
                 normalized_name TEXT NOT NULL,
                 kind            TEXT NOT NULL CHECK (kind IN
                                     ('character', 'person', 'place', 'organization',
                                      'object', 'event', 'concept', 'motif',
                                      'document-world', 'unknown')),
                 source          TEXT NOT NULL CHECK (source IN
                                     ('wikilink', 'frontmatter', 'model')),
                 model_name      TEXT,
                 review_state    TEXT NOT NULL CHECK (review_state IN
                                     ('unreviewed', 'accepted', 'rejected',
                                      'needs_more_evidence')),
                 entity_id       TEXT REFERENCES entity (entity_id),
                 created_at      INTEGER NOT NULL,
                 UNIQUE (normalized_name, kind),
                 CHECK ((review_state = 'accepted') = (entity_id IS NOT NULL))
             ) STRICT;
             INSERT INTO entity_candidate_v8 SELECT * FROM entity_candidate;
             DROP TABLE entity_candidate;
             ALTER TABLE entity_candidate_v8 RENAME TO entity_candidate;
             PRAGMA user_version = 8;",
        )
        .unwrap();
    }

    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    let entities = store.entities().unwrap();
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].mention_count, 2);
    let mentions = store.entity_mentions(entity_id).unwrap();
    assert_eq!(mentions.len(), 2);

    // Split works on the migrated database, and the split-created
    // candidate carries source `split`.
    let judgement = EntityJudgement::new(
        JudgementId::from_uuid(Uuid::from_u128(60)),
        EntityJudgementKind::Split,
        "منوچهر",
        None,
        500,
    )
    .unwrap();
    let link = EntityLink::new(
        EntityLinkId::from_uuid(Uuid::from_u128(61)),
        entity_id,
        EntityId::from_uuid(Uuid::from_u128(52)),
        EntityLinkKind::Split,
        judgement.id(),
        500,
    )
    .unwrap();
    let branch = store
        .split_entity(
            "آقای ایرج",
            "آقایایرج",
            EntityKind::Character,
            &link,
            &judgement,
            JudgementId::from_uuid(Uuid::from_u128(62)),
            &[MentionId::from_stored(mentions[0].id).unwrap()],
            500,
        )
        .unwrap();
    assert_eq!(store.entity_mentions(entity_id).unwrap().len(), 1);
    assert_eq!(store.entity_mentions(branch.id()).unwrap().len(), 1);
    assert_eq!(store.entity_links(false).unwrap().len(), 1);
    let candidates = store.entity_candidates(None).unwrap();
    let split_candidate = candidates
        .iter()
        .find(|candidate| candidate.name == "آقای ایرج")
        .unwrap();
    assert_eq!(split_candidate.source, ProposalSource::Split);
    assert_eq!(split_candidate.review_state, ReviewState::Accepted);
}

#[test]
fn a_v9_database_upgrades_in_place_and_relation_split_works() {
    // DEC-032: schema v10 adds relation link/judgement/assignment
    // tables and widens the relation candidate source CHECK for
    // split-created candidates, rebuilding the table with every row
    // copied.
    use nie_domain::{
        RelationEvidenceId, RelationId, RelationJudgement, RelationJudgementKind, RelationLink,
        RelationLinkId, RelationLinkKind,
    };
    use nie_storage::NewRelationCandidate;

    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let document_id = DocumentId::from_uuid(Uuid::from_u128(1));
    let revision_id = RevisionId::from_uuid(Uuid::from_u128(101));
    let text = "ایرج در تهران زندگی می‌کرد و ایرج در تهران زندگی می‌کرد.\n";
    let bytes = text.as_bytes();
    let relation_id = RelationId::from_uuid(Uuid::from_u128(71));
    let evidence_len = "ایرج در تهران زندگی می‌کرد".len() as u64;
    let second_start = text.rfind("ایرج").unwrap() as u64;

    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut commit = ScanCommit::empty(root, 100, 200);
        commit.created.push(NewDocumentRecord {
            document_id,
            path: VaultPath::new("کاتب.md").unwrap(),
            revision: RevisionRecord {
                revision_id,
                document_id,
                payload: RevisionPayload::Decoded {
                    raw: RawSource::new(bytes.to_vec()),
                    bom_len: 0,
                },
            },
        });
        commit.parses.push(ParseRecord {
            revision_id,
            parsed: parsed_for(bytes),
        });
        store.commit_scan(commit).unwrap();
        let proposal = |start: u64| NewRelationCandidate {
            subject_name: "ایرج".into(),
            subject_normalized: "ایرج".into(),
            predicate: "زندگی می‌کند در".into(),
            predicate_normalized: "زندگیمی‌کنددر".into(),
            object_name: "تهران".into(),
            object_normalized: "تهران".into(),
            source: ProposalSource::Model,
            model_name: Some("fake-model".into()),
            evidence: NewMention {
                document_id,
                revision_id,
                block_id: None,
                raw_start: start,
                raw_end: start + evidence_len,
                surface_form: "ایرج".into(),
                evidence_text: "ایرج در تهران زندگی می‌کرد".into(),
                source: ProposalSource::Model,
            },
        };
        store
            .insert_relation_proposals(&[proposal(0), proposal(second_start)], 300)
            .unwrap();
        let candidate = store
            .relation_candidates(Some(ReviewState::Unreviewed))
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(candidate.evidence.len(), 2);
        store
            .judge_relation_candidate(
                JudgementId::from_uuid(Uuid::from_u128(70)),
                relation_id,
                candidate.id,
                CandidateDecision::Accept,
                Some(("زندگی می‌کند در".into(), "زندگیمی‌کنددر".into())),
                "منوچهر",
                None,
                400,
            )
            .unwrap();
    }
    // Roll back to the v9 shape: no relation merge/split tables, the
    // narrower candidate source CHECK, user_version = 9.
    {
        let conn = rusqlite::Connection::open(data.join(DATABASE_FILE)).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE relation_evidence_assignment;
             DROP TABLE relation_link;
             DROP TABLE relation_judgement;
             CREATE TABLE relation_candidate_v9 (
                 candidate_id         INTEGER PRIMARY KEY,
                 subject_name         TEXT NOT NULL,
                 subject_normalized   TEXT NOT NULL,
                 predicate            TEXT NOT NULL,
                 predicate_normalized TEXT NOT NULL,
                 object_name          TEXT NOT NULL,
                 object_normalized    TEXT NOT NULL,
                 source               TEXT NOT NULL CHECK (source IN
                                          ('wikilink', 'frontmatter', 'model')),
                 model_name           TEXT,
                 review_state         TEXT NOT NULL CHECK (review_state IN
                                          ('unreviewed', 'accepted', 'rejected',
                                           'needs_more_evidence')),
                 relation_id          TEXT REFERENCES relation (relation_id),
                 created_at           INTEGER NOT NULL,
                 UNIQUE (subject_normalized, predicate_normalized, object_normalized),
                 CHECK ((review_state = 'accepted') = (relation_id IS NOT NULL))
             ) STRICT;
             INSERT INTO relation_candidate_v9 SELECT * FROM relation_candidate;
             DROP TABLE relation_candidate;
             ALTER TABLE relation_candidate_v9 RENAME TO relation_candidate;
             PRAGMA user_version = 9;",
        )
        .unwrap();
    }

    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    let relations = store.relations().unwrap();
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].evidence_count, 2);
    let evidence = store.relation_evidence(relation_id).unwrap();
    assert_eq!(evidence.len(), 2);

    // Split works on the migrated database, and the split-created
    // candidate carries source `split`.
    let judgement = RelationJudgement::new(
        JudgementId::from_uuid(Uuid::from_u128(80)),
        RelationJudgementKind::Split,
        "منوچهر",
        None,
        500,
    )
    .unwrap();
    let link = RelationLink::new(
        RelationLinkId::from_uuid(Uuid::from_u128(81)),
        relation_id,
        RelationId::from_uuid(Uuid::from_u128(72)),
        RelationLinkKind::Split,
        judgement.id(),
        500,
    )
    .unwrap();
    let branch = store
        .split_relation(
            "آقای ایرج",
            "آقایایرج",
            "زندگی می‌کند در",
            "زندگیمی‌کنددر",
            "تهران",
            "تهران",
            &link,
            &judgement,
            JudgementId::from_uuid(Uuid::from_u128(82)),
            &[RelationEvidenceId::from_stored(evidence[0].id).unwrap()],
            500,
        )
        .unwrap();
    assert_eq!(store.relation_evidence(relation_id).unwrap().len(), 1);
    assert_eq!(store.relation_evidence(branch.id()).unwrap().len(), 1);
    assert_eq!(store.relation_links(false).unwrap().len(), 1);
    let candidates = store.relation_candidates(None).unwrap();
    let split_candidate = candidates
        .iter()
        .find(|candidate| candidate.subject_name == "آقای ایرج")
        .unwrap();
    assert_eq!(split_candidate.source, ProposalSource::Split);
    assert_eq!(split_candidate.review_state, ReviewState::Accepted);
}
