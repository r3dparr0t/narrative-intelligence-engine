//! Wiring search to the store (DEC-017): the index is derived from the active vault's
//! live documents and their active revisions, read back from SQLite and the blob store.
//! It is rebuildable at any time; the store stays authoritative.
//!
//! Story filtering (DEC-021) reads current memberships fresh from the store on
//! every search and hands the backend an eligible-document set, so the cached
//! index never carries membership state and a membership change is visible in
//! the very next search without a restart or re-ingest. Entity and motif
//! filtering (DEC-027) works the same way over accepted entities' mentions
//! and accepted motifs' occurrences in each document's active revision.
//! Merged entities and motifs (DEC-029) filter as one group, transitively,
//! like merged stories; annotation still names the record actually
//! present in the document, with group members sorted first so the
//! display cap never hides why a hit matched.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use nie_domain::{
    BlockKind, DecodedSource, DocumentId, DocumentLifecycle, EntityId, EntityLinkKind,
    MembershipRole, MembershipTarget, MotifId, MotifLinkKind, RevisionId, RevisionStatus,
    SourceRootId, StoryId, StoryLinkKind,
};
use nie_search::{
    HitEntity, HitMotif, HitStory, InvertedIndex, SearchBackend, SearchDocument, SearchResults,
};
use nie_storage::{StoreError, StoredDocument};

use crate::app::{App, AppError};

/// What a cached index was built from: the vault and each live document's identity,
/// active revision and path. Any ingest that changes content, paths or the live set
/// changes the key, so a stale index is never served.
pub(crate) type IndexKey = (SourceRootId, Vec<(DocumentId, RevisionId, String)>);

pub(crate) fn live_documents(
    app: &App,
    vault: SourceRootId,
) -> Result<Vec<StoredDocument>, AppError> {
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
        for link in links
            .iter()
            .filter(|link| link.kind() == StoryLinkKind::Merge)
        {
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

/// The entities a filter on `entity` covers: itself plus everything
/// joined to it by current merge links, transitively (DEC-029).
/// Merged entities are one thing for reading; unmerging supersedes
/// the link and the filter narrows again.
fn entity_merge_closure(app: &App, entity: EntityId) -> Result<BTreeSet<EntityId>, AppError> {
    let links = app.store().entity_links(false)?;
    let mut closure: BTreeSet<EntityId> = [entity].into_iter().collect();
    loop {
        let before = closure.len();
        for link in links
            .iter()
            .filter(|link| link.kind() == EntityLinkKind::Merge)
        {
            if closure.contains(&link.entity_a()) {
                closure.insert(link.entity_b());
            }
            if closure.contains(&link.entity_b()) {
                closure.insert(link.entity_a());
            }
        }
        if closure.len() == before {
            return Ok(closure);
        }
    }
}

/// The motifs a filter on `motif` covers, transitively (DEC-029):
/// the motif twin of [`entity_merge_closure`].
fn motif_merge_closure(app: &App, motif: MotifId) -> Result<BTreeSet<MotifId>, AppError> {
    let links = app.store().motif_links(false)?;
    let mut closure: BTreeSet<MotifId> = [motif].into_iter().collect();
    loop {
        let before = closure.len();
        for link in links
            .iter()
            .filter(|link| link.kind() == MotifLinkKind::Merge)
        {
            if closure.contains(&link.motif_a()) {
                closure.insert(link.motif_b());
            }
            if closure.contains(&link.motif_b()) {
                closure.insert(link.motif_a());
            }
        }
        if closure.len() == before {
            return Ok(closure);
        }
    }
}

/// The filters one search can carry (DEC-021, DEC-027). Every present
/// filter must hold (AND), matching how story and role already combine;
/// each names at most one story, role, entity or motif, like the page's
/// dropdowns. Only accepted entities and motifs are filterable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchFilters {
    /// Restrict to a story's current members (merge partners included).
    pub story: Option<StoryId>,
    /// Restrict to memberships with this registered role.
    pub role: Option<MembershipRole>,
    /// Restrict to documents mentioning this accepted entity — or an
    /// entity merged with it (DEC-029) — in their active revision.
    pub entity: Option<EntityId>,
    /// Restrict to documents where this accepted motif — or a motif
    /// merged with it (DEC-029) — occurs in their active revision.
    pub motif: Option<MotifId>,
}

/// Most entities or motifs annotated on one hit (DEC-027). The filtered
/// one, when a filter is in force, always shows; the rest are the most
/// mentioned, then label order. Annotation is display context, so the
/// cap keeps a crowded note's line readable; the filter itself is not
/// capped.
pub const MAX_HIT_ANNOTATIONS: usize = 20;

/// What one search needs from the store besides the index: the eligible
/// documents when filtering, and the memberships, entities and motifs
/// that annotate hits.
pub(crate) struct SearchScope {
    eligible: Option<BTreeSet<DocumentId>>,
    by_document: HashMap<DocumentId, Vec<ResolvedMembership>>,
    entities_by_document: HashMap<DocumentId, Vec<HitEntity>>,
    motifs_by_document: HashMap<DocumentId, Vec<HitMotif>>,
    entity_filter: Option<BTreeSet<EntityId>>,
    motif_filter: Option<BTreeSet<MotifId>>,
}

/// Resolve the filters against current memberships and accepted
/// entity/motif presence (DEC-021, DEC-027), read fresh on every
/// search. A document is eligible when every present filter holds:
/// a current membership names it (directly or via a block) with the
/// story/role asked for, an accepted entity is mentioned in its
/// active revision, an accepted motif occurs there. Stale evidence —
/// mentions or occurrences naming an older revision — neither
/// includes nor annotates. An unknown story, entity or motif is
/// refused, never silently an empty answer.
pub(crate) fn search_scope(app: &App, filters: &SearchFilters) -> Result<SearchScope, AppError> {
    let closure = filters.story.map(|id| merge_closure(app, id)).transpose()?;
    let memberships = current_memberships(app)?;

    // Presence is read even unfiltered: hits are annotated either way.
    let entity_presence = app.store().entity_presence()?;
    if let Some(entity) = filters.entity {
        if !app
            .store()
            .entities()?
            .iter()
            .any(|record| record.entity.id() == entity)
        {
            return Err(StoreError::UnknownEntity(entity).into());
        }
    }
    let motif_presence = app.store().motif_presence()?;
    if let Some(motif) = filters.motif {
        if !app
            .store()
            .motifs()?
            .iter()
            .any(|record| record.motif.id() == motif)
        {
            return Err(StoreError::UnknownMotif(motif).into());
        }
    }

    // Each present filter contributes its eligible set; the search
    // runs on their intersection, before any hit cap (DEC-021).
    let mut eligible: Option<BTreeSet<DocumentId>> = None;
    let mut restrict = |set: BTreeSet<DocumentId>| {
        eligible = Some(match eligible.take() {
            None => set,
            Some(current) => current.intersection(&set).copied().collect(),
        });
    };
    if closure.is_some() || filters.role.is_some() {
        restrict(
            memberships
                .iter()
                .filter(|membership| {
                    closure
                        .as_ref()
                        .is_none_or(|set| set.contains(&membership.story_id))
                        && filters.role.is_none_or(|wanted| membership.role == wanted)
                })
                .map(|membership| membership.document_id)
                .collect(),
        );
    }
    let entity_group = filters
        .entity
        .map(|entity| entity_merge_closure(app, entity))
        .transpose()?;
    if let Some(group) = &entity_group {
        restrict(
            entity_presence
                .iter()
                .filter(|presence| group.contains(&presence.entity_id))
                .map(|presence| presence.document_id)
                .collect(),
        );
    }
    let motif_group = filters
        .motif
        .map(|motif| motif_merge_closure(app, motif))
        .transpose()?;
    if let Some(group) = &motif_group {
        restrict(
            motif_presence
                .iter()
                .filter(|presence| group.contains(&presence.motif_id))
                .map(|presence| presence.document_id)
                .collect(),
        );
    }

    let mut by_document: HashMap<DocumentId, Vec<ResolvedMembership>> = HashMap::new();
    for membership in memberships {
        by_document
            .entry(membership.document_id)
            .or_default()
            .push(membership);
    }
    let mut entities_by_document: HashMap<DocumentId, Vec<HitEntity>> = HashMap::new();
    for presence in entity_presence {
        entities_by_document
            .entry(presence.document_id)
            .or_default()
            .push(HitEntity {
                entity_id: presence.entity_id,
                label: presence.label,
                kind: presence.kind,
                mention_count: presence.mention_count,
            });
    }
    let mut motifs_by_document: HashMap<DocumentId, Vec<HitMotif>> = HashMap::new();
    for presence in motif_presence {
        motifs_by_document
            .entry(presence.document_id)
            .or_default()
            .push(HitMotif {
                motif_id: presence.motif_id,
                label: presence.label,
                occurrence_count: presence.occurrence_count,
            });
    }
    Ok(SearchScope {
        eligible,
        by_document,
        entities_by_document,
        motifs_by_document,
        entity_filter: entity_group,
        motif_filter: motif_group,
    })
}

impl SearchScope {
    /// The eligible documents when any filter is in force.
    pub(crate) fn eligible(&self) -> Option<&BTreeSet<DocumentId>> {
        self.eligible.as_ref()
    }
}

/// Search an index within a scope, then annotate the hits.
pub(crate) fn run(index: &InvertedIndex, query: &str, scope: &SearchScope) -> SearchResults {
    let mut results = index.search_filtered(query, scope.eligible.as_ref());
    annotate(&mut results, scope);
    results
}

/// Annotate each hit with the document's current memberships (all of
/// them, filtered or not), the accepted entities present in its
/// active revision and the accepted motifs occurring there, and mark
/// matches lying inside a member block of the indexed revision
/// (DEC-021, DEC-027). Shared by lexical, semantic and hybrid hits
/// (DEC-025): everything is read fresh, so no index ever serves stale
/// membership or stale evidence. Annotation replaces, never stacks.
pub(crate) fn annotate(results: &mut SearchResults, scope: &SearchScope) {
    for hit in &mut results.hits {
        if let Some(entities) = scope.entities_by_document.get(&hit.document_id) {
            let mut entities = entities.clone();
            entities.sort_by(|a, b| {
                let filtered = |entity: &HitEntity| {
                    scope
                        .entity_filter
                        .as_ref()
                        .is_some_and(|group| group.contains(&entity.entity_id))
                };
                filtered(b)
                    .cmp(&filtered(a))
                    .then_with(|| b.mention_count.cmp(&a.mention_count))
                    .then_with(|| a.label.cmp(&b.label))
                    .then_with(|| a.entity_id.as_uuid().cmp(&b.entity_id.as_uuid()))
            });
            entities.truncate(MAX_HIT_ANNOTATIONS);
            hit.entities = entities;
        }
        if let Some(motifs) = scope.motifs_by_document.get(&hit.document_id) {
            let mut motifs = motifs.clone();
            motifs.sort_by(|a, b| {
                let filtered = |motif: &HitMotif| {
                    scope
                        .motif_filter
                        .as_ref()
                        .is_some_and(|group| group.contains(&motif.motif_id))
                };
                filtered(b)
                    .cmp(&filtered(a))
                    .then_with(|| b.occurrence_count.cmp(&a.occurrence_count))
                    .then_with(|| a.label.cmp(&b.label))
                    .then_with(|| a.motif_id.as_uuid().cmp(&b.motif_id.as_uuid()))
            });
            motifs.truncate(MAX_HIT_ANNOTATIONS);
            hit.motifs = motifs;
        }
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
