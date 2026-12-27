//! Wiring search to the store (DEC-017): the index is derived from the active vault's
//! live documents and their active revisions, read back from SQLite and the blob store.
//! It is rebuildable at any time; the store stays authoritative.

use std::ops::Range;
use std::sync::Arc;

use nie_domain::{
    BlockKind, DecodedSource, DocumentId, DocumentLifecycle, RevisionId, RevisionStatus,
    SourceRootId,
};
use nie_search::{InvertedIndex, SearchBackend, SearchDocument, SearchResults};
use nie_storage::StoredDocument;

use crate::app::{App, AppError};

/// What a cached index was built from: the vault and each live document's identity,
/// active revision and path. Any ingest that changes content, paths or the live set
/// changes the key, so a stale index is never served.
pub(crate) type IndexKey = (SourceRootId, Vec<(DocumentId, RevisionId, String)>);

fn live_documents(app: &App, vault: SourceRootId) -> Result<Vec<StoredDocument>, AppError> {
    Ok(app
        .store()
        .documents(vault)?
        .into_iter()
        .filter(|document| document.lifecycle == DocumentLifecycle::Live)
        .collect())
}

fn key_of(vault: SourceRootId, documents: &[StoredDocument]) -> IndexKey {
    (
        vault,
        documents
            .iter()
            .map(|document| {
                (
                    document.document_id,
                    document.active_revision,
                    document.path.as_str().to_string(),
                )
            })
            .collect(),
    )
}

/// Heading title ranges (decoded) and the first heading's text, from the stored parse.
/// A missing or unreadable parse means no boost and no heading title, never a failed
/// search: the text itself is still searchable.
fn headings(
    app: &App,
    document: &StoredDocument,
    source: &DecodedSource,
) -> (Vec<Range<u64>>, Option<String>) {
    let mut ranges = Vec::new();
    let mut title = None;
    let parsed = app
        .store()
        .load_parse(document.active_revision, app.parser_version())
        .ok()
        .flatten();
    if let Some(parsed) = parsed {
        for block in parsed.tree().blocks() {
            if let BlockKind::Heading { title: span, .. } = block.kind() {
                if title.is_none() {
                    title = source
                        .text_of_raw(*span)
                        .ok()
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty());
                }
                if let Ok(decoded) = source.raw_to_decoded(*span) {
                    ranges.push(decoded.start()..decoded.end());
                }
            }
        }
    }
    (ranges, title)
}

fn file_title(document: &StoredDocument) -> Option<String> {
    let name = document.path.file_name();
    let stem = name.strip_suffix(".md").unwrap_or(name);
    (!stem.is_empty()).then(|| stem.to_string())
}

/// Build a fresh index for a vault from the store.
pub(crate) fn build_index(
    app: &App,
    vault: SourceRootId,
) -> Result<(IndexKey, Arc<InvertedIndex>), AppError> {
    let documents = live_documents(app, vault)?;
    let key = key_of(vault, &documents);
    let mut search_documents = Vec::new();
    for document in &documents {
        let status = document
            .revisions
            .iter()
            .find(|revision| revision.revision_id == document.active_revision)
            .map(|revision| revision.status);
        if status != Some(RevisionStatus::Decoded) {
            continue; // undecodable, binary or oversized: identity kept, no text to search
        }
        let raw = app.store().raw_bytes(document.active_revision)?;
        let Ok(source) = DecodedSource::decode(raw) else {
            continue; // stored as decoded but no longer decodes: skip, never guess
        };
        let (heading_ranges, heading_title) = headings(app, document, &source);
        search_documents.push(SearchDocument {
            document_id: document.document_id,
            revision_id: document.active_revision,
            path: document.path.as_str().to_string(),
            title: heading_title.or_else(|| file_title(document)),
            source,
            heading_ranges,
        });
    }
    Ok((key, Arc::new(InvertedIndex::build(search_documents)?)))
}

/// The key the current store state would produce, without building an index.
pub(crate) fn current_key(app: &App, vault: SourceRootId) -> Result<IndexKey, AppError> {
    Ok(key_of(vault, &live_documents(app, vault)?))
}

/// Search an index (the backend seam lives in `nie-search`).
pub(crate) fn run(index: &InvertedIndex, query: &str) -> SearchResults {
    index.search(query)
}
