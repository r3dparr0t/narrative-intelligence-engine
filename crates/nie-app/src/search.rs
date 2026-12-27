//! Wiring search to the store (DEC-017): the index is derived from the active vault's
//! live documents and their active revisions, read back from SQLite and the blob store.
//! It is rebuildable at any time; the store stays authoritative.
//!
//! Story filtering (DEC-021) reads current memberships fresh from the store on
//! every search and hands the backend an eligible-document set, so the cached
//! index never carries membership state and a membership change is visible in
//! the very next search without a restart or re-ingest.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use nie_domain::{
    BlockKind, DecodedSource, DocumentId, DocumentLifecycle, MembershipRole, MembershipTarget,
    RevisionId, RevisionStatus, SourceRootId, StoryId, StoryLinkKind,
};
use nie_search::{HitStory, InvertedIndex, SearchBackend, SearchDocument, SearchResults};
use nie_storage::{StoreError, StoredDocument};

use crate::app::{App, AppError};

/// What a cached index was built from: the vault and each live document's identity,
/// active revision and path. Any ingest that changes content, paths or the live set
/// changes the key, so a stale index is never served.
pub(crate) type IndexKey = (SourceRootId, Vec<(DocumentId, RevisionId, String)>);

pub(crate) fn live_documents(app: &App, vault: SourceRootId) -> Result<Vec<StoredDocument>, AppError> {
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
pub(crate) fn headings(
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

pub(crate) fn file_title(document: &StoredDocument) -> Option<String> {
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

/// One current membership resolved to the document it makes a member.
/// Block memberships also carry the block's revision and raw range, so a
/// match can be marked as lying inside the member block (DEC-021).
struct ResolvedMembership {
    story_id: StoryId,
    label: String,
    role: MembershipRole,
    document_id: DocumentId,
    block: Option<(RevisionId, Range<u64>)>,
}

/// Every current (non-superseded) membership, resolved to its document.
/// Superseded memberships never include a document and never annotate.
fn current_memberships(app: &App) -> Result<Vec<ResolvedMembership>, AppError> {
    let mut resolved = Vec::new();
    for view in app.stories()? {
        for membership in &view.memberships {
            let (document_id, block) = match membership.target() {
                MembershipTarget::Document(document) => (document, None),
                MembershipTarget::Block(block) => {
                    let Some(found) = app.store().block_document(block)? else {
                        continue; // a block the store no longer knows names nothing
                    };
                    (
                        found.document_id,
                        Some((
                            found.revision_id,
                            found.raw_start.max(0) as u64..found.raw_end.max(0) as u64,
                        )),
                    )
                }
            };
            resolved.push(ResolvedMembership {
                story_id: view.story.id(),
                label: view.story.label().to_string(),
                role: membership.role(),
                document_id,
                block,
            });
        }
    }
    Ok(resolved)
}

/// The stories a filter on `story` covers: itself plus everything joined to
/// it by current merge links, transitively. Merged stories are one story
/// for reading (DEC-018 keeps both ids; DEC-021 reads through the link);
/// unmerging supersedes the link and the filter narrows again.
fn merge_closure(app: &App, story: StoryId) -> Result<BTreeSet<StoryId>, AppError> {
    if app.store().story(story)?.is_none() {
        return Err(StoreError::UnknownStory(story).into());
    }
    let links = app.store().story_links(false)?;
    let mut closure: BTreeSet<StoryId> = [story].into_iter().collect();
    loop {
        let before = closure.len();
        for link in links.iter().filter(|link| link.kind() == StoryLinkKind::Merge) {
            if closure.contains(&link.story_a()) {
                closure.insert(link.story_b());
            }
            if closure.contains(&link.story_b()) {
                closure.insert(link.story_a());
            }
        }
        if closure.len() == before {
            return Ok(closure);
        }
    }
}

/// What one search needs from the store besides the index: the eligible
/// documents when filtering, and the memberships that annotate hits.
pub(crate) struct StoryScope {
    eligible: Option<BTreeSet<DocumentId>>,
    by_document: HashMap<DocumentId, Vec<ResolvedMembership>>,
}

/// Resolve a story/role filter against current memberships (DEC-021).
/// A document is eligible when a current membership names it directly or
/// names one of its blocks; block membership includes the whole document
/// (matches inside the block are marked, not required). An unknown story
/// is refused, never silently an empty answer.
pub(crate) fn story_scope(
    app: &App,
    story: Option<StoryId>,
    role: Option<MembershipRole>,
) -> Result<StoryScope, AppError> {
    let closure = story.map(|id| merge_closure(app, id)).transpose()?;
    let memberships = current_memberships(app)?;
    let eligible = if closure.is_none() && role.is_none() {
        None
    } else {
        Some(
            memberships
                .iter()
                .filter(|membership| {
                    closure
                        .as_ref()
                        .is_none_or(|set| set.contains(&membership.story_id))
                        && role.is_none_or(|wanted| membership.role == wanted)
                })
                .map(|membership| membership.document_id)
                .collect(),
        )
    };
    let mut by_document: HashMap<DocumentId, Vec<ResolvedMembership>> = HashMap::new();
    for membership in memberships {
        by_document
            .entry(membership.document_id)
            .or_default()
            .push(membership);
    }
    Ok(StoryScope {
        eligible,
        by_document,
    })
}

impl StoryScope {
    /// The eligible documents when a story/role filter is in force.
    pub(crate) fn eligible(&self) -> Option<&BTreeSet<DocumentId>> {
        self.eligible.as_ref()
    }
}

/// Search an index within a story scope, then annotate the hits.
pub(crate) fn run(index: &InvertedIndex, query: &str, scope: &StoryScope) -> SearchResults {
    let mut results = index.search_filtered(query, scope.eligible.as_ref());
    annotate(&mut results, scope);
    results
}

/// Annotate each hit with the document's current memberships (all of
/// them, filtered or not) and mark matches lying inside a member
/// block of the indexed revision (DEC-021). Shared by lexical,
/// semantic and hybrid hits (DEC-025): membership is read fresh, so
/// no index ever serves stale membership.
pub(crate) fn annotate(results: &mut SearchResults, scope: &StoryScope) {
    for hit in &mut results.hits {
        let Some(memberships) = scope.by_document.get(&hit.document_id) else {
            continue;
        };
        let mut stories: Vec<HitStory> = memberships
            .iter()
            .map(|membership| HitStory {
                story_id: membership.story_id,
                label: membership.label.clone(),
                role: membership.role,
                via_block: membership.block.is_some(),
            })
            .collect();
        stories.sort_by(|a, b| {
            a.label
                .cmp(&b.label)
                .then_with(|| a.role.as_str().cmp(b.role.as_str()))
                .then_with(|| a.via_block.cmp(&b.via_block))
        });
        stories.dedup();
        hit.stories = stories;
        for found in &mut hit.matches {
            found.in_member_block = memberships.iter().any(|membership| {
                membership.block.as_ref().is_some_and(|(revision, range)| {
                    *revision == hit.revision_id
                        && !found.raw_ranges.is_empty()
                        && found
                            .raw_ranges
                            .iter()
                            .all(|raw| range.start <= raw.start && raw.end <= range.end)
                })
            });
        }
    }
    }
