//! Story-membership candidate storage (DEC-022): the v3 → v4 migration
//! upgrades an existing database in place, and a rejected candidate's
//! (story, document) pair does not resurface when re-proposed.

use nie_domain::{
    Block, BlockKind, BlockTree, DecodedSource, DocumentId, JudgementId, JudgementKind,
    MembershipCandidateDecision, MembershipCandidateSignal, MembershipId, MembershipRole,
    ParsedDocument, RawSource, ReviewState, RevisionId, SourceRootId, Story, StoryId,
    StoryJudgement, VaultPath,
};
use nie_storage::{
    NewDocumentRecord, NewMembershipCandidate, ParseRecord, RevisionPayload, RevisionRecord,
    ScanCommit, Store, StoreError, DATABASE_FILE, SCHEMA_VERSION,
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

fn document(id: u128, path: &str, bytes: &[u8]) -> (NewDocumentRecord, ParseRecord) {
    let document_id = DocumentId::from_uuid(Uuid::from_u128(id));
    let revision_id = RevisionId::from_uuid(Uuid::from_u128(id + 100));
    (
        NewDocumentRecord {
            document_id,
            path: VaultPath::new(path).unwrap(),
            revision: RevisionRecord {
                revision_id,
                document_id,
                payload: RevisionPayload::Decoded {
                    raw: RawSource::new(bytes.to_vec()),
                    bom_len: 0,
                },
            },
        },
        ParseRecord {
            revision_id,
            parsed: parsed_for(bytes),
        },
    )
}

#[test]
fn a_v3_database_upgrades_in_place_and_candidates_work() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let doc = DocumentId::from_uuid(Uuid::from_u128(1));

    // A database as schema v3 left it: story and continuity tables present,
    // no candidate tables, user_version = 3, with a story and a document
    // inside. (Built with the current code, then rolled back to the v3
    // shape — the migration only adds tables.)
    let story_id = StoryId::from_uuid(Uuid::from_u128(11));
    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut commit = ScanCommit::empty(root, 100, 200);
        let (record, parse) = document(1, "کاتب.md", "# کاتب\nمتن\n".as_bytes());
        commit.created.push(record);
        commit.parses.push(parse);
        store.commit_scan(commit).unwrap();
        let judgement = StoryJudgement::new(
            JudgementId::from_uuid(Uuid::from_u128(10)),
            JudgementKind::CreateStory,
            "منوچهر",
            None,
            None,
            300,
        )
        .unwrap();
        let story = Story::new(story_id, "کاتب", None, 300).unwrap();
        store.create_story(&story, &judgement).unwrap();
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
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }

    // Reopening migrates to v4 without losing the story or the document.
    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    assert_eq!(store.stories().unwrap().len(), 1);
    assert!(store
        .membership_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .is_empty());

    // The candidate tables are usable on the migrated database: propose,
    // reject, and re-proposing the same pair inserts nothing (the pair is
    // the resurface key, whatever the signal).
    let proposal = |signals: Vec<MembershipCandidateSignal>| NewMembershipCandidate {
        story_id,
        document_id: doc,
        signals,
        rule: "story-membership-signals".into(),
    };
    assert_eq!(
        store
            .insert_membership_candidates(
                &[proposal(vec![MembershipCandidateSignal::HeadingTitle])],
                400,
            )
            .unwrap(),
        1
    );
    let pending = store
        .membership_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].story_label, "کاتب");
    assert_eq!(pending[0].document_path.as_str(), "کاتب.md");
    let candidate_id = pending[0].id;

    store
        .judge_membership_candidate(
            JudgementId::from_uuid(Uuid::from_u128(20)),
            JudgementId::from_uuid(Uuid::from_u128(21)),
            MembershipId::from_uuid(Uuid::from_u128(22)),
            candidate_id,
            MembershipCandidateDecision::Reject,
            None,
            "منوچهر",
            None,
            500,
        )
        .unwrap();
    assert_eq!(
        store
            .insert_membership_candidates(
                &[proposal(vec![MembershipCandidateSignal::FileName])],
                600,
            )
            .unwrap(),
        0,
        "a rejected pair resurfaced under a different signal"
    );
    assert!(store
        .membership_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .membership_candidate_judgements(candidate_id)
            .unwrap()
            .len(),
        1
    );

    // Re-judgement supersedes: changing a rejection to an acceptance
    // creates the membership through the gate with the chosen role, and
    // the history keeps both judgements.
    let (_, membership) = store
        .judge_membership_candidate(
            JudgementId::from_uuid(Uuid::from_u128(30)),
            JudgementId::from_uuid(Uuid::from_u128(31)),
            MembershipId::from_uuid(Uuid::from_u128(32)),
            candidate_id,
            MembershipCandidateDecision::Accept,
            Some(MembershipRole::Primary),
            "منوچهر",
            None,
            700,
        )
        .unwrap();
    let membership = membership.expect("acceptance creates a membership");
    assert_eq!(membership.role(), MembershipRole::Primary);
    let judgements = store.membership_candidate_judgements(candidate_id).unwrap();
    assert_eq!(judgements.len(), 2);
    assert!(judgements[1].supersedes().is_some());
    assert_eq!(judgements[1].membership_id(), Some(membership.id()));

    // An accepted candidate cannot be judged again, and an unknown one is
    // named, not a panic.
    assert!(matches!(
        store.judge_membership_candidate(
            JudgementId::from_uuid(Uuid::from_u128(40)),
            JudgementId::from_uuid(Uuid::from_u128(41)),
            MembershipId::from_uuid(Uuid::from_u128(42)),
            candidate_id,
            MembershipCandidateDecision::Reject,
            None,
            "منوچهر",
            None,
            800,
        ),
        Err(StoreError::InvalidStoryOperation(_))
    ));
    let unknown = nie_domain::MembershipCandidateId::from_stored(999).unwrap();
    assert!(matches!(
        store.judge_membership_candidate(
            JudgementId::from_uuid(Uuid::from_u128(50)),
            JudgementId::from_uuid(Uuid::from_u128(51)),
            MembershipId::from_uuid(Uuid::from_u128(52)),
            unknown,
            MembershipCandidateDecision::Reject,
            None,
            "منوچهر",
            None,
            900,
        ),
        Err(StoreError::UnknownMembershipCandidate(_))
    ));
}
