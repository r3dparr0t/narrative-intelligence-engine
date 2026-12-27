//! Entity and relation candidate storage (DEC-023): the v4 → v5
//! migration upgrades an existing database in place, mentions dedupe,
//! and a rejected name does not resurface under another kind.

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
            "DROP TABLE embedding_chunk;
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
    assert_eq!(SCHEMA_VERSION, 8);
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
    // candidate), reject, then re-propose under another kind: the
    // rejected name suppresses it.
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
    let counts = store
        .insert_entity_proposals(&[proposal(EntityKind::Person)], 600)
        .unwrap();
    assert_eq!(counts.new_candidates, 0);
    assert_eq!(counts.suppressed, 1);
    assert!(store
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .is_empty());
    assert!(store.entities().unwrap().is_empty());
}
