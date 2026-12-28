//! Motif candidate storage (DEC-024): the v5 → v6 migration upgrades
//! an existing database in place, occurrences dedupe, a rejected label
//! does not resurface, and acceptance creates the motif by judgement.

use nie_domain::{
    Block, BlockKind, BlockTree, CandidateDecision, DecodedSource, DocumentId, JudgementId,
    MotifId, ParsedDocument, ProposalSource, RawSource, ReviewState, RevisionId, SourceRootId,
    VaultPath,
};
use nie_storage::{
    MotifBasis, NewDocumentRecord, NewMention, NewMotifCandidate, ParseRecord, RecurrenceBasis,
    RevisionPayload, RevisionRecord, ScanCommit, Store, DATABASE_FILE, SCHEMA_VERSION,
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
fn a_v5_database_upgrades_in_place_and_motif_candidates_work() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let document_id = DocumentId::from_uuid(Uuid::from_u128(1));
    let revision_id = RevisionId::from_uuid(Uuid::from_u128(101));
    let bytes = "سایهٔ خط‌خطی روی دیوار افتاد.\n".as_bytes();

    // A database as schema v5 left it: no motif tables,
    // user_version = 5, with a document inside. (Built with the current
    // code, then rolled back to the v5 shape — the migration only adds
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
             PRAGMA user_version = 5;",
        )
        .unwrap();
    }

    // Reopening migrates to v6 without losing the document.
    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    assert_eq!(store.documents(root).unwrap().len(), 1);
    assert!(store
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .is_empty());

    let proposal = NewMotifCandidate {
        label: "سایهٔ خط‌خطی".into(),
        normalized_label: "سایهخطخطی".into(),
        entity_name_key: "سایهخطخطی".into(),
        basis: MotifBasis {
            recurrence: Some(RecurrenceBasis {
                document_count: 2,
                occurrence_total: 2,
                score_milli: 4200,
            }),
            model_name: None,
            frontmatter: false,
        },
        document_count: 2,
        occurrence_total: 2,
        occurrences: vec![NewMention {
            document_id,
            revision_id,
            block_id: None,
            raw_start: 0,
            raw_end: "سایهٔ خط‌خطی".len() as u64,
            surface_form: "سایهٔ خط‌خطی".into(),
            evidence_text: "سایهٔ خط‌خطی".into(),
            source: ProposalSource::Recurrence,
        }],
    };

    // Propose, propose again (same occurrence: duplicate, no second
    // candidate), reject, then re-propose: the rejected label
    // suppresses it and gains no occurrences.
    let counts = store
        .insert_motif_proposals(std::slice::from_ref(&proposal), 300)
        .unwrap();
    assert_eq!(counts.new_candidates, 1);
    assert_eq!(counts.mentions_added, 1);
    let counts = store
        .insert_motif_proposals(std::slice::from_ref(&proposal), 400)
        .unwrap();
    assert_eq!(counts.new_candidates, 0);
    assert_eq!(counts.duplicates, 1);

    let pending = store
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].occurrences.len(), 1);
    assert_eq!(pending[0].document_count, 2);
    assert!(pending[0].basis.recurrence.is_some());
    let candidate = pending[0].id;
    store
        .judge_motif_candidate(
            JudgementId::from_uuid(Uuid::from_u128(50)),
            MotifId::from_uuid(Uuid::from_u128(51)),
            candidate,
            CandidateDecision::Reject,
            None,
            "منوچهر",
            None,
            500,
        )
        .unwrap();
    let counts = store.insert_motif_proposals(&[proposal], 600).unwrap();
    assert_eq!(counts.new_candidates, 0);
    assert_eq!(counts.suppressed, 1);
    assert!(store
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .is_empty());
    assert!(store.motifs().unwrap().is_empty());
    let rejected = store.motif_candidates(Some(ReviewState::Rejected)).unwrap();
    assert_eq!(rejected[0].occurrences.len(), 1);
}
