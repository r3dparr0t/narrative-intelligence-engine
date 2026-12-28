//! Continuity judgement storage (DEC-019): the v2 → v3 migration upgrades an
//! existing database in place, and a re-proposed hypothesis keeps its
//! recorded decision instead of resurfacing as unreviewed.

use nie_domain::{
    Block, BlockKind, BlockTree, ContinuityBasis, ContinuityDecision, ContinuityHypothesis,
    ContinuityKind, ContinuityRank, DecodedSource, DocumentId, JudgementId, ParsedDocument,
    RawSource, ReviewState, RevisionId, SourceRootId, VaultPath,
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
fn a_v2_database_upgrades_in_place_and_judgements_work() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let earlier = DocumentId::from_uuid(Uuid::from_u128(1));
    let later = DocumentId::from_uuid(Uuid::from_u128(2));

    // A database as schema v2 left it: story tables present, no continuity
    // judgement table, user_version = 2, with a pending hypothesis inside.
    // (Built with the current code, then rolled back to the v2 shape — the
    // migration only adds a table.)
    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut commit = ScanCommit::empty(root, 100, 200);
        for (record, parse) in [
            document(1, "a.md", "داستان\n".as_bytes()),
            document(2, "b.md", "داستان\n".as_bytes()),
        ] {
            commit.created.push(record);
            commit.parses.push(parse);
        }
        commit.hypotheses.push(
            ContinuityHypothesis::new(
                earlier,
                later,
                ContinuityKind::Revival,
                vec![ContinuityBasis::PathMatch],
                ContinuityRank::High,
                "test-rule",
            )
            .unwrap(),
        );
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
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }

    // Reopening migrates to v3 without losing the hypothesis.
    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    let pending = store
        .hypothesis_records(Some(root), Some(ReviewState::Unreviewed))
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].from.path.as_str(), "a.md");
    assert_eq!(pending[0].to.path.as_str(), "b.md");

    // And the judgement table is usable on the migrated database.
    let judgement = store
        .judge_hypothesis(
            JudgementId::from_uuid(Uuid::from_u128(10)),
            pending[0].id,
            ContinuityDecision::Reject,
            "منوچهر",
            Some("یادداشت دیگری است".into()),
            300,
        )
        .unwrap();
    assert_eq!(judgement.decided_by(), "منوچهر");
    assert!(store
        .hypothesis_records(Some(root), Some(ReviewState::Unreviewed))
        .unwrap()
        .is_empty());
    assert_eq!(store.continuity_judgements(pending[0].id).unwrap().len(), 1);

    // Re-proposing the same hypothesis (same ordered pair and kind) on a
    // later scan commit does not resurrect it as pending: the rejection is
    // remembered (I8, I10).
    let mut commit = ScanCommit::empty(root, 400, 500);
    commit.hypotheses.push(
        ContinuityHypothesis::new(
            earlier,
            later,
            ContinuityKind::Revival,
            vec![ContinuityBasis::PathMatch],
            ContinuityRank::High,
            "test-rule",
        )
        .unwrap(),
    );
    store.commit_scan(commit).unwrap();
    let all = store.hypothesis_records(Some(root), None).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].hypothesis.review_state(), ReviewState::Rejected);
}
