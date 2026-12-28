//! Embedding chunk storage (DEC-025): the v6 → v7 migration upgrades
//! an existing database in place, vectors round-trip as f32 blobs with
//! their provenance, and re-indexing the same chunk updates the derived
//! row instead of duplicating it. Stale rows (old revision, old model)
//! are kept and ignored by the query, never deleted.

use nie_domain::{
    Block, BlockKind, BlockTree, DecodedSource, DocumentId, ParsedDocument, RawSource, RevisionId,
    SourceRootId, VaultPath,
};
use nie_storage::{
    NewDocumentRecord, NewEmbeddingChunk, ParseRecord, RevisionPayload, RevisionRecord, ScanCommit,
    Store, DATABASE_FILE, SCHEMA_VERSION,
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
fn a_v6_database_upgrades_in_place_and_embedding_chunks_round_trip() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    let document_id = DocumentId::from_uuid(Uuid::from_u128(1));
    let revision_id = RevisionId::from_uuid(Uuid::from_u128(101));
    let text = "سایهٔ خط‌خطی روی دیوار افتاد.\n";
    let bytes = text.as_bytes();

    // A database as schema v6 left it: no embedding table,
    // user_version = 6, with a document inside. (Built with the current
    // code, then rolled back to the v6 shape — the migration only adds
    // a table.)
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
             PRAGMA user_version = 6;",
        )
        .unwrap();
    }

    // Reopening migrates to v7 without losing the document.
    let mut store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 10);
    assert_eq!(store.documents(root).unwrap().len(), 1);
    assert!(store.embedding_chunks("fake-embed").unwrap().is_empty());
    assert_eq!(store.embedding_chunk_count().unwrap(), 0);

    let chunk = NewEmbeddingChunk {
        document_id,
        revision_id,
        block_id: None,
        raw_start: 0,
        raw_end: text.trim_end().len() as u64,
        decoded_start: 0,
        decoded_end: text.trim_end().len() as u64,
        in_heading: false,
        chunk_text: text.trim_end().to_string(),
        chunk_hash: [7u8; 32],
        model: "fake-embed".to_string(),
        vector: vec![1.0, 0.5, -0.25],
    };
    store
        .upsert_embedding_chunks(std::slice::from_ref(&chunk), 300)
        .unwrap();
    let stored = store.embedding_chunks("fake-embed").unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].document_id, document_id);
    assert_eq!(stored[0].revision_id, revision_id);
    assert_eq!(stored[0].chunk_text, text.trim_end());
    assert_eq!(stored[0].chunk_hash, [7u8; 32]);
    assert_eq!(stored[0].dimension, 3);
    assert_eq!(stored[0].vector, vec![1.0, 0.5, -0.25]);
    // Another model's vectors are a separate set; the old rows stay.
    assert!(store.embedding_chunks("other-embed").unwrap().is_empty());

    // Re-indexing the same chunk (same document, revision, span, model)
    // updates the derived row; it does not duplicate it.
    let mut changed = chunk.clone();
    changed.vector = vec![0.0, 1.0, 0.0];
    store
        .upsert_embedding_chunks(std::slice::from_ref(&changed), 400)
        .unwrap();
    let stored = store.embedding_chunks("fake-embed").unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].vector, vec![0.0, 1.0, 0.0]);
    assert_eq!(store.embedding_chunk_count().unwrap(), 1);
}
