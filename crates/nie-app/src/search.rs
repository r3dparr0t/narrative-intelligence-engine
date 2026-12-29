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
//! display cap never hides why a hit matched. Source, relation-type,
//! modified-date and review-state filtering (DEC-031) reads the same
//! way: fresh from the store on every search, AND-composed with the
//! rest, before the hit cap in every mode.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use nie_domain::{
    BlockKind, DecodedSource, DocumentId, DocumentLifecycle, EntityId, EntityLinkKind,
    MembershipRole, MembershipTarget, MotifId, MotifLinkKind, RelationId, RelationLinkKind,
    RevisionId, RevisionStatus, SourceRootId, StoryId, StoryLinkKind,
};
use nie_search::{
    HitEntity, HitMotif, HitRelation, HitStory, InvertedIndex, SearchBackend, SearchDocument,
    SearchResults,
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

/// The relations a relation-type filter covers (DEC-032 as amended
/// 2026-12-29): predicate synonymy everywhere. A current merge link
/// between relations carrying two predicates declares those
/// predicates synonyms, transitively, so the filter covers every
/// accepted relation carrying the chosen predicate or any synonym
/// of it — including relations never merged themselves — plus
/// everything joined to any of them by current merge links, whose
/// predicates join the synonym set in turn. Unmerging removes the
/// link and with it the synonymy it carried, unless another current
/// link still joins the predicates. Returns the covered relation
/// ids and the synonym predicate set. Annotation still names only
/// the relation actually evidenced in a document.
fn relation_synonym_closure(
    app: &App,
    predicate: &str,
) -> Result<(BTreeSet<RelationId>, BTreeSet<String>), AppError> {
    let relations = app.store().relations()?;
    let links = app.store().relation_links(false)?;
    let mut predicates: BTreeSet<String> = [predicate.to_string()].into_iter().collect();
    let mut closure: BTreeSet<RelationId> = BTreeSet::new();
    loop {
        let before = (closure.len(), predicates.len());
        for record in &relations {
            if predicates.contains(record.relation.predicate()) {
                closure.insert(record.relation.id());
            }
        }
        for link in links
            .iter()
            .filter(|link| link.kind() == RelationLinkKind::Merge)
        {
            if closure.contains(&link.relation_a()) {
                closure.insert(link.relation_b());
            }
            if closure.contains(&link.relation_b()) {
                closure.insert(link.relation_a());
            }
        }
        for record in &relations {
            if closure.contains(&record.relation.id()) {
                predicates.insert(record.relation.predicate().to_string());
            }
        }
        if (closure.len(), predicates.len()) == before {
            return Ok((closure, predicates));
        }
    }
}

/// One relation-type dropdown value (DEC-032): an accepted
/// predicate, and its synonym predicates through relation merge
/// links, so the page can name them together
/// («ساکن است در = زندگی می‌کند در») like merged entities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationTypeGroup {
    /// The accepted predicate this value filters by.
    pub predicate: String,
    /// Other predicates in its merge group, sorted.
    pub merged_with: Vec<String>,
}

/// The relation-type dropdown values with their merge groups
/// (DEC-031, DEC-032), predicate order.
pub(crate) fn relation_type_groups(app: &App) -> Result<Vec<RelationTypeGroup>, AppError> {
    let relations = app.store().relations()?;
    let mut predicates: Vec<String> = relations
        .iter()
        .map(|record| record.relation.predicate().to_string())
        .collect();
    predicates.sort();
    predicates.dedup();
    let mut groups = Vec::new();
    for predicate in predicates {
        let (_, synonyms) = relation_synonym_closure(app, &predicate)?;
        let merged_with: Vec<String> = synonyms
            .into_iter()
            .filter(|other| other != &predicate)
            .collect();
        groups.push(RelationTypeGroup {
            predicate,
            merged_with,
        });
    }
    Ok(groups)
}

/// Whether a document still awaits a human judgement (DEC-031): an
/// unreviewed or needs-more-evidence candidate in any queue —
/// continuity, story membership, entity, relation, motif — names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewFilter {
    /// Only documents a judgement is still owed on.
    Pending,
    /// Only documents with nothing awaiting judgement.
    None,
}

impl ReviewFilter {
    /// Stable text for the API.
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewFilter::Pending => "pending",
            ReviewFilter::None => "none",
        }
    }

    /// Inverse of [`ReviewFilter::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "pending" => ReviewFilter::Pending,
            "none" => ReviewFilter::None,
            _ => return None,
        })
    }
}

/// The source of a vault-relative path (DEC-031): its top-level
/// folder, or `.` for a note at the vault root. Search already runs
/// inside one active vault, so the source root itself cannot divide
/// results; the folder a note lives in is the honest subdivision the
/// data carries.
pub(crate) fn source_of(path: &str) -> &str {
    match path.split_once('/') {
        Some((folder, _)) => folder,
        None => ".",
    }
}

/// The values the source and relation-type dropdowns offer (DEC-031):
/// sources present among the active vault's live documents, and
/// predicates of accepted relations. Both sorted, duplicates removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchFilterValues {
    /// Top-level folders present, `.` for the vault root.
    pub sources: Vec<String>,
    /// Predicates of accepted relations (the relation types).
    pub relation_types: Vec<String>,
    /// The same predicates with the predicates merged with them
    /// (DEC-032), for naming merged types together in the dropdown.
    pub relation_type_groups: Vec<RelationTypeGroup>,
}

/// The filters one search can carry (DEC-021, DEC-027, DEC-031).
/// Every present filter must hold (AND), matching how story and role
/// already combine; each names at most one value, like the page's
/// dropdowns. Only accepted entities, motifs and relations are
/// filterable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
    /// Restrict to one source (DEC-031): a top-level folder of the
    /// active vault, or `.` for notes at its root.
    pub source: Option<String>,
    /// Restrict to documents where an accepted relation with this
    /// predicate, a synonym of it through relation merge links, or
    /// a relation merged with one carrying either (DEC-032) is
    /// evidenced in the active revision (DEC-031).
    pub relation_type: Option<String>,
    /// Restrict to documents whose source file was last modified at
    /// or after this instant (Unix ms, DEC-031). A document with no
    /// recorded modified time never matches a date filter.
    pub modified_from_ms: Option<i64>,
    /// Restrict to documents whose source file was last modified at
    /// or before this instant (Unix ms, DEC-031).
    pub modified_to_ms: Option<i64>,
    /// Restrict by whether a judgement is still owed (DEC-031).
    pub review: Option<ReviewFilter>,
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
    relations_by_document: HashMap<DocumentId, Vec<HitRelation>>,
    pending_review: BTreeSet<DocumentId>,
    entity_filter: Option<BTreeSet<EntityId>>,
    motif_filter: Option<BTreeSet<MotifId>>,
    relation_filter: Option<BTreeSet<RelationId>>,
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
///
/// Source, relation-type, modified-date and review-state filters
/// (DEC-031) resolve against the active vault's live documents the
/// same way: a source no live document sits under and a predicate no
/// accepted relation carries are refused, an inverted date range is
/// refused, and a document with no recorded modified time matches no
/// date filter.
pub(crate) fn search_scope(
    app: &App,
    vault: SourceRootId,
    filters: &SearchFilters,
) -> Result<SearchScope, AppError> {
    if let (Some(from), Some(to)) = (filters.modified_from_ms, filters.modified_to_ms) {
        if from > to {
            return Err(StoreError::InvalidSearchFilter(
                "the modified-from instant is after the modified-to instant".to_string(),
            )
            .into());
        }
    }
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

    // Relation presence is read even unfiltered: hits are annotated
    // either way (DEC-031).
    let relation_presence = app.store().relation_presence()?;
    let mut relation_group = None;
    if let Some(predicate) = &filters.relation_type {
        let seeds: BTreeSet<RelationId> = app
            .store()
            .relations()?
            .iter()
            .filter(|record| record.relation.predicate() == predicate)
            .map(|record| record.relation.id())
            .collect();
        if seeds.is_empty() {
            return Err(StoreError::UnknownRelationType(predicate.clone()).into());
        }
        // Predicate synonymy everywhere (DEC-032 amendment): the
        // filter covers every relation carrying this predicate or a
        // synonym, merged or not; annotation still names the
        // relation actually evidenced in the document.
        let (group, _) = relation_synonym_closure(app, predicate)?;
        restrict(
            relation_presence
                .iter()
                .filter(|presence| group.contains(&presence.relation_id))
                .map(|presence| presence.document_id)
                .collect(),
        );
        relation_group = Some(group);
    }
    // Pending review is read even unfiltered: hits say whether a
    // judgement is still owed on them (DEC-031).
    let pending_review: BTreeSet<DocumentId> = app
        .store()
        .pending_review_documents()?
        .into_iter()
        .collect();
    if filters.source.is_some()
        || filters.modified_from_ms.is_some()
        || filters.modified_to_ms.is_some()
        || filters.review.is_some()
    {
        let live = live_documents(app, vault)?;
        if let Some(source) = &filters.source {
            let set: BTreeSet<DocumentId> = live
                .iter()
                .filter(|document| source_of(document.path.as_str()) == source)
                .map(|document| document.document_id)
                .collect();
            if set.is_empty() {
                return Err(StoreError::UnknownSource(source.clone()).into());
            }
            restrict(set);
        }
        if filters.modified_from_ms.is_some() || filters.modified_to_ms.is_some() {
            restrict(
                app.store()
                    .document_modified_at_ms(vault)?
                    .into_iter()
                    .filter(|(_, modified)| {
                        modified.is_some_and(|at| {
                            filters.modified_from_ms.is_none_or(|from| at >= from)
                                && filters.modified_to_ms.is_none_or(|to| at <= to)
                        })
                    })
                    .map(|(document, _)| document)
                    .collect(),
            );
        }
        if let Some(review) = filters.review {
            restrict(
                live.iter()
                    .map(|document| document.document_id)
                    .filter(|document| match review {
                        ReviewFilter::Pending => pending_review.contains(document),
                        ReviewFilter::None => !pending_review.contains(document),
                    })
                    .collect(),
            );
        }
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
    let mut relations_by_document: HashMap<DocumentId, Vec<HitRelation>> = HashMap::new();
    for presence in relation_presence {
        relations_by_document
            .entry(presence.document_id)
            .or_default()
            .push(HitRelation {
                relation_id: presence.relation_id,
                subject: presence.subject_name,
                predicate: presence.predicate,
                object: presence.object_name,
                evidence_count: presence.evidence_count,
            });
    }
    Ok(SearchScope {
        eligible,
        by_document,
        entities_by_document,
        motifs_by_document,
        relations_by_document,
        pending_review,
        entity_filter: entity_group,
        motif_filter: motif_group,
        relation_filter: relation_group,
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
/// active revision, the accepted motifs occurring there, the
/// accepted relations evidenced there and whether review is still
/// owed on it, and mark matches lying inside a member block of the
/// indexed revision (DEC-021, DEC-027, DEC-031). Shared by lexical,
/// semantic and hybrid hits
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
        if let Some(relations) = scope.relations_by_document.get(&hit.document_id) {
            let mut relations = relations.clone();
            relations.sort_by(|a, b| {
                let filtered = |relation: &HitRelation| {
                    scope
                        .relation_filter
                        .as_ref()
                        .is_some_and(|group| group.contains(&relation.relation_id))
                };
                filtered(b)
                    .cmp(&filtered(a))
                    .then_with(|| b.evidence_count.cmp(&a.evidence_count))
                    .then_with(|| a.predicate.cmp(&b.predicate))
                    .then_with(|| a.subject.cmp(&b.subject))
                    .then_with(|| a.object.cmp(&b.object))
                    .then_with(|| a.relation_id.as_uuid().cmp(&b.relation_id.as_uuid()))
            });
            relations.truncate(MAX_HIT_ANNOTATIONS);
            hit.relations = relations;
        }
        hit.pending_review = scope.pending_review.contains(&hit.document_id);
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
