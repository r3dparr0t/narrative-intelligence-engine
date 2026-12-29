//! Entity and relation candidate persistence (DEC-023).
//!
//! Deterministic signals and a model propose candidates with exact
//! evidence; the proposal is a candidate record, never an entity or a
//! relation. Accepting creates the accepted record and the candidate
//! judgement in one transaction, so an entity or relation created from a
//! candidate always carries its named human decision. The entity
//! resurface key is (normalized name, kind), and a rejection
//! suppresses only that name under that kind (the author's
//! 2026-12-29 choice, DEC-023); the relation resurface key is the
//! normalized
//! (subject, predicate, object) triple. Mentions accumulate on pending
//! and accepted candidates — new evidence for an accepted entity needs
//! no new judgement — but never on a rejected one. Judgements are
//! append-only; this module contains no DELETE.

use nie_domain::{
    BlockId, CandidateDecision, DocumentId, Entity, EntityCandidateId, EntityCandidateJudgement,
    EntityId, EntityJudgement, EntityJudgementKind, EntityKind, EntityLink, EntityLinkId,
    EntityLinkKind, JudgementId, MentionId, ProposalSource, Relation, RelationCandidateId,
    RelationCandidateJudgement, RelationEvidenceId, RelationId, RelationJudgement,
    RelationJudgementKind, RelationLink, RelationLinkId, RelationLinkKind, ReviewState, RevisionId,
    VaultPath,
};
use rusqlite::{params, OptionalExtension, Transaction};
use uuid::Uuid;

use crate::error::StoreError;
use crate::store::{corrupt, doc_from, doc_text, path_from, rev_from, Store};
use crate::story::{judgement_from, judgement_text, review_from, review_text};

fn invalid(message: String) -> StoreError {
    StoreError::InvalidEntityOperation(message)
}

fn invalid_relation(message: String) -> StoreError {
    StoreError::InvalidRelationOperation(message)
}

/// One exact evidence fragment with its provenance: the document and
/// revision it came from, the stored block when known, raw byte offsets
/// into that revision, and the exact decoded text of the span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRecord {
    /// The stored evidence row's identity (a mention, occurrence or
    /// relation-evidence number, by table): what a split selection
    /// names (DEC-029).
    pub id: i64,
    /// The document the evidence is in.
    pub document_id: DocumentId,
    /// The document's last known path.
    pub document_path: VaultPath,
    /// The immutable revision the offsets name.
    pub revision_id: RevisionId,
    /// The stored block containing the fragment, when known.
    pub block_id: Option<BlockId>,
    /// Raw byte offset of the fragment in the revision.
    pub raw_start: u64,
    /// Raw byte offset just past the fragment.
    pub raw_end: u64,
    /// The name as it appears in the source.
    pub surface_form: String,
    /// The exact source fragment supporting the candidate.
    pub evidence_text: String,
    /// What proposed this mention.
    pub source: ProposalSource,
    /// When it was recorded (Unix ms).
    pub created_at_ms: i64,
}

/// One evidence fragment to insert, as extraction proposes it. The
/// caller has already verified the fragment is an exact substring of
/// the named block of the named revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMention {
    /// The document the evidence is in.
    pub document_id: DocumentId,
    /// The revision the offsets name.
    pub revision_id: RevisionId,
    /// The stored block containing the fragment, when known.
    pub block_id: Option<BlockId>,
    /// Raw byte offset of the fragment.
    pub raw_start: u64,
    /// Raw byte offset just past the fragment.
    pub raw_end: u64,
    /// The name as it appears in the source.
    pub surface_form: String,
    /// The exact source fragment.
    pub evidence_text: String,
    /// What proposed this mention.
    pub source: ProposalSource,
}

/// One entity candidate to insert, as extraction proposes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEntityCandidate {
    /// Display name, in source form.
    pub name: String,
    /// Identity key (DEC-016 normalization, ZWNJ/whitespace removed).
    pub normalized_name: String,
    /// Proposed registered kind (`Unknown` for bare wikilinks).
    pub kind: EntityKind,
    /// What proposed it first.
    pub source: ProposalSource,
    /// The model that proposed it, when a model did.
    pub model_name: Option<String>,
    /// The evidence mention that came with the proposal.
    pub mention: NewMention,
}

/// One relation candidate to insert, as extraction proposes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRelationCandidate {
    /// Subject name, in source form.
    pub subject_name: String,
    /// Subject identity key.
    pub subject_normalized: String,
    /// Proposed predicate label (free text, not a registered type).
    pub predicate: String,
    /// Predicate identity key.
    pub predicate_normalized: String,
    /// Object name, in source form.
    pub object_name: String,
    /// Object identity key.
    pub object_normalized: String,
    /// What proposed it first.
    pub source: ProposalSource,
    /// The model that proposed it, when a model did.
    pub model_name: Option<String>,
    /// The evidence fragment, containing both names exactly.
    pub evidence: NewMention,
}

/// What inserting a batch of proposals did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProposalCounts {
    /// Candidates newly created.
    pub new_candidates: usize,
    /// Evidence mentions newly added to known candidates.
    pub mentions_added: usize,
    /// Proposals suppressed by an earlier judgement (a rejected name or
    /// relation, or a name already accepted under another kind).
    pub suppressed: usize,
    /// Proposals whose exact mention was already recorded.
    pub duplicates: usize,
}

/// A stored entity candidate with the context a human needs to judge it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityCandidateRecord {
    /// Its stored identity.
    pub id: EntityCandidateId,
    /// Display name, in source form.
    pub name: String,
    /// Identity key.
    pub normalized_name: String,
    /// Proposed registered kind.
    pub kind: EntityKind,
    /// What proposed it first.
    pub source: ProposalSource,
    /// The model that proposed it, when a model did.
    pub model_name: Option<String>,
    /// Current review state; `Unreviewed` is the pending queue.
    pub review_state: ReviewState,
    /// The entity acceptance created, when accepted.
    pub entity_id: Option<EntityId>,
    /// When it was proposed (Unix ms).
    pub created_at_ms: i64,
    /// Every evidence mention, oldest first.
    pub mentions: Vec<MentionRecord>,
    /// Every judgement on it, oldest first.
    pub judgements: Vec<EntityCandidateJudgement>,
}

/// A stored relation candidate with the context a human needs to judge it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationCandidateRecord {
    /// Its stored identity.
    pub id: RelationCandidateId,
    /// Subject name, in source form.
    pub subject_name: String,
    /// Proposed predicate label.
    pub predicate: String,
    /// Object name, in source form.
    pub object_name: String,
    /// What proposed it first.
    pub source: ProposalSource,
    /// The model that proposed it, when a model did.
    pub model_name: Option<String>,
    /// Current review state; `Unreviewed` is the pending queue.
    pub review_state: ReviewState,
    /// The relation acceptance created, when accepted.
    pub relation_id: Option<RelationId>,
    /// When it was proposed (Unix ms).
    pub created_at_ms: i64,
    /// Every evidence fragment, oldest first.
    pub evidence: Vec<MentionRecord>,
    /// Every judgement on it, oldest first.
    pub judgements: Vec<RelationCandidateJudgement>,
}

/// An accepted entity with its mention count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityRecord {
    /// The entity.
    pub entity: Entity,
    /// Identity key.
    pub normalized_name: String,
    /// Evidence mentions currently owned by it: through its candidate,
    /// minus mentions a split moved away, plus mentions a split moved
    /// onto it (DEC-029).
    pub mention_count: usize,
    /// When it was accepted (Unix ms).
    pub created_at_ms: i64,
}

/// An accepted entity present in one live document's active revision
/// (DEC-027): the search filter and annotation read this, fresh, so a
/// mention naming an older revision neither includes nor annotates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityPresenceRecord {
    /// The entity.
    pub entity_id: EntityId,
    /// Its current label.
    pub label: String,
    /// Its registered kind.
    pub kind: EntityKind,
    /// The document it is mentioned in.
    pub document_id: DocumentId,
    /// Mentions in that document's active revision.
    pub mention_count: usize,
}

/// An accepted relation present in one live document's active
/// revision (DEC-031): the relation-type search filter and annotation
/// read this, fresh, so evidence naming an older revision neither
/// includes nor annotates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationPresenceRecord {
    /// The relation.
    pub relation_id: RelationId,
    /// Subject name, in source form.
    pub subject_name: String,
    /// The predicate the author accepted (the relation type).
    pub predicate: String,
    /// Object name, in source form.
    pub object_name: String,
    /// The document the evidence sits in.
    pub document_id: DocumentId,
    /// Evidence fragments in that document's active revision.
    pub evidence_count: usize,
}

/// An accepted relation with its evidence count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationRecord {
    /// The relation.
    pub relation: Relation,
    /// Evidence fragments currently owned by it: through its
    /// candidate, minus evidence a split moved away, plus evidence a
    /// split moved onto it (DEC-032).
    pub evidence_count: usize,
    /// When it was accepted (Unix ms).
    pub created_at_ms: i64,
}

fn entity_text(id: EntityId) -> String {
    id.as_uuid().to_string()
}

fn entity_from(text: &str) -> Result<EntityId, StoreError> {
    Uuid::parse_str(text)
        .map(EntityId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not an entity id")))
}

fn relation_text(id: RelationId) -> String {
    id.as_uuid().to_string()
}

fn relation_from(text: &str) -> Result<RelationId, StoreError> {
    Uuid::parse_str(text)
        .map(RelationId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a relation id")))
}

fn entity_link_text(id: EntityLinkId) -> String {
    id.as_uuid().to_string()
}

fn entity_link_from(text: &str) -> Result<EntityLinkId, StoreError> {
    Uuid::parse_str(text)
        .map(EntityLinkId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not an entity link id")))
}

fn require_entity(tx: &Transaction<'_>, entity: EntityId) -> Result<(), StoreError> {
    let found: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM entity WHERE entity_id = ?1",
            [entity_text(entity)],
            |row| row.get(0),
        )
        .optional()?;
    match found {
        Some(_) => Ok(()),
        None => Err(StoreError::UnknownEntity(entity)),
    }
}

fn insert_entity_judgement(
    tx: &Transaction<'_>,
    judgement: &EntityJudgement,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO entity_judgement (judgement_id, kind, decided_by, reason, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            judgement_text(judgement.id()),
            judgement.kind().as_str(),
            judgement.decided_by(),
            judgement.reason(),
            judgement.created_at_ms(),
        ],
    )?;
    Ok(())
}

fn insert_entity_link(tx: &Transaction<'_>, link: &EntityLink) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO entity_link
             (link_id, entity_a, entity_b, kind, judgement_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            entity_link_text(link.id()),
            entity_text(link.entity_a()),
            entity_text(link.entity_b()),
            link.kind().as_str(),
            judgement_text(link.judgement_id()),
            link.created_at_ms(),
        ],
    )?;
    Ok(())
}

fn relation_link_text(id: RelationLinkId) -> String {
    id.as_uuid().to_string()
}

fn relation_link_from(text: &str) -> Result<RelationLinkId, StoreError> {
    Uuid::parse_str(text)
        .map(RelationLinkId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a relation link id")))
}

fn require_relation(tx: &Transaction<'_>, relation: RelationId) -> Result<(), StoreError> {
    let found: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM relation WHERE relation_id = ?1",
            [relation_text(relation)],
            |row| row.get(0),
        )
        .optional()?;
    match found {
        Some(_) => Ok(()),
        None => Err(StoreError::UnknownRelation(relation)),
    }
}

fn insert_relation_judgement(
    tx: &Transaction<'_>,
    judgement: &RelationJudgement,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO relation_judgement (judgement_id, kind, decided_by, reason, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            judgement_text(judgement.id()),
            judgement.kind().as_str(),
            judgement.decided_by(),
            judgement.reason(),
            judgement.created_at_ms(),
        ],
    )?;
    Ok(())
}

fn insert_relation_link(tx: &Transaction<'_>, link: &RelationLink) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO relation_link
             (link_id, relation_a, relation_b, kind, judgement_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            relation_link_text(link.id()),
            relation_text(link.relation_a()),
            relation_text(link.relation_b()),
            link.kind().as_str(),
            judgement_text(link.judgement_id()),
            link.created_at_ms(),
        ],
    )?;
    Ok(())
}

fn kind_from(text: &str) -> Result<EntityKind, StoreError> {
    EntityKind::parse(text).ok_or_else(|| corrupt(format!("unregistered entity kind `{text}`")))
}

fn source_from(text: &str) -> Result<ProposalSource, StoreError> {
    ProposalSource::parse(text).ok_or_else(|| corrupt(format!("unknown proposal source `{text}`")))
}

fn decision_from(text: &str) -> Result<CandidateDecision, StoreError> {
    CandidateDecision::parse(text)
        .ok_or_else(|| corrupt(format!("unknown candidate decision `{text}`")))
}

fn to_i64(value: u64, what: &str) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| corrupt(format!("{what} {value} does not fit")))
}

fn insert_mention(
    tx: &Transaction<'_>,
    table: &str,
    candidate_id: i64,
    mention: &NewMention,
    now_ms: i64,
) -> Result<usize, StoreError> {
    // `table` is one of two literals from this module, never user input.
    let sql = format!(
        "INSERT INTO {table}
             (candidate_id, document_id, revision_id, block_id, raw_start, raw_end,
              surface_form, evidence_text, source, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (candidate_id, revision_id, raw_start, raw_end, source) DO NOTHING"
    );
    Ok(tx.execute(
        &sql,
        params![
            candidate_id,
            doc_text(mention.document_id),
            mention.revision_id.as_uuid().to_string(),
            mention.block_id.map(|block| block.as_stored()),
            to_i64(mention.raw_start, "raw start")?,
            to_i64(mention.raw_end, "raw end")?,
            mention.surface_form,
            mention.evidence_text,
            mention.source.as_str(),
            now_ms,
        ],
    )?)
}

impl Store {
    /// Insert proposed entity candidates and their mentions.
    ///
    /// Sameness is the (normalized name, kind) key: a known candidate
    /// gains the mention instead of duplicating. A name a human rejected
    /// under one kind suppresses later proposals of that name and kind
    /// only — another kind queues afresh; a
    /// name already accepted under another kind absorbs the mention
    /// there; an `unknown` proposal is absorbed by a pending
    /// specific-kind candidate for the same name, so a wikilink and a
    /// model character proposal do not queue twice. Rejected candidates
    /// gain no new mentions.
    pub fn insert_entity_proposals(
        &mut self,
        proposals: &[NewEntityCandidate],
        now_ms: i64,
    ) -> Result<ProposalCounts, StoreError> {
        let tx = self.connection.transaction()?;
        let mut counts = ProposalCounts::default();
        for proposal in proposals {
            // Every candidate already known under this name.
            let mut statement = tx.prepare(
                "SELECT candidate_id, kind, review_state FROM entity_candidate
                 WHERE normalized_name = ?1 ORDER BY candidate_id",
            )?;
            let rows = statement.query_map([&proposal.normalized_name], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            let mut known: Vec<(i64, EntityKind, ReviewState)> = Vec::new();
            for row in rows {
                let (id, kind, state) = row?;
                known.push((id, kind_from(&kind)?, review_from(&state)?));
            }
            drop(statement);

            if known.iter().any(|(_, kind, state)| {
                *kind == proposal.kind && *state == ReviewState::Rejected
            }) {
                counts.suppressed += 1;
                continue;
            }
            let exact = known.iter().find(|(_, kind, _)| *kind == proposal.kind);
            let target = match exact {
                Some((id, _, _)) => Some(*id),
                None => {
                    // Accepted under another kind absorbs the mention;
                    // a pending specific kind absorbs an unknown proposal.
                    known
                        .iter()
                        .find(|(_, _, state)| *state == ReviewState::Accepted)
                        .or_else(|| {
                            if proposal.kind == EntityKind::Unknown {
                                known.iter().find(|(_, kind, state)| {
                                    *kind != EntityKind::Unknown
                                        && *state == ReviewState::Unreviewed
                                })
                            } else {
                                None
                            }
                        })
                        .map(|(id, _, _)| *id)
                }
            };
            let candidate_id = match target {
                Some(id) => id,
                None => {
                    tx.execute(
                        "INSERT INTO entity_candidate
                             (name, normalized_name, kind, source, model_name,
                              review_state, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, 'unreviewed', ?6)",
                        params![
                            proposal.name,
                            proposal.normalized_name,
                            proposal.kind.as_str(),
                            proposal.source.as_str(),
                            proposal.model_name,
                            now_ms,
                        ],
                    )?;
                    counts.new_candidates += 1;
                    tx.last_insert_rowid()
                }
            };
            if insert_mention(
                &tx,
                "entity_mention",
                candidate_id,
                &proposal.mention,
                now_ms,
            )? > 0
            {
                counts.mentions_added += 1;
            } else {
                counts.duplicates += 1;
            }
        }
        tx.commit()?;
        Ok(counts)
    }

    /// Insert proposed relation candidates and their evidence. Sameness
    /// is the normalized triple; a rejected triple never resurfaces and
    /// gains no new evidence, an accepted one absorbs new evidence.
    pub fn insert_relation_proposals(
        &mut self,
        proposals: &[NewRelationCandidate],
        now_ms: i64,
    ) -> Result<ProposalCounts, StoreError> {
        let tx = self.connection.transaction()?;
        let mut counts = ProposalCounts::default();
        for proposal in proposals {
            // An accepted relation with this exact triple absorbs the
            // evidence (DEC-023, DEC-032): the candidate that created
            // it may carry a different key — the predicate was edited
            // at accept time — and a same-triple candidate may have
            // been rejected as a duplicate. Rejection stops queueing;
            // it does not starve an accepted record. This is also how
            // extraction proposing either variant of a merged pair
            // absorbs without a duplicate queue entry.
            let accepted_candidate: Option<i64> = tx
                .query_row(
                    "SELECT c.candidate_id FROM relation r
                     JOIN relation_candidate c ON c.relation_id = r.relation_id
                     WHERE r.subject_normalized = ?1
                       AND r.predicate_normalized = ?2
                       AND r.object_normalized = ?3
                     ORDER BY c.candidate_id LIMIT 1",
                    params![
                        proposal.subject_normalized,
                        proposal.predicate_normalized,
                        proposal.object_normalized,
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(candidate_id) = accepted_candidate {
                if insert_mention(
                    &tx,
                    "relation_evidence",
                    candidate_id,
                    &proposal.evidence,
                    now_ms,
                )? > 0
                {
                    counts.mentions_added += 1;
                } else {
                    counts.duplicates += 1;
                }
                continue;
            }
            let known: Option<(i64, String)> = tx
                .query_row(
                    "SELECT candidate_id, review_state FROM relation_candidate
                     WHERE subject_normalized = ?1 AND predicate_normalized = ?2
                       AND object_normalized = ?3",
                    params![
                        proposal.subject_normalized,
                        proposal.predicate_normalized,
                        proposal.object_normalized,
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let candidate_id = match known {
                Some((_, state)) if review_from(&state)? == ReviewState::Rejected => {
                    counts.suppressed += 1;
                    continue;
                }
                Some((id, _)) => id,
                None => {
                    tx.execute(
                        "INSERT INTO relation_candidate
                             (subject_name, subject_normalized, predicate,
                              predicate_normalized, object_name, object_normalized,
                              source, model_name, review_state, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'unreviewed', ?9)",
                        params![
                            proposal.subject_name,
                            proposal.subject_normalized,
                            proposal.predicate,
                            proposal.predicate_normalized,
                            proposal.object_name,
                            proposal.object_normalized,
                            proposal.source.as_str(),
                            proposal.model_name,
                            now_ms,
                        ],
                    )?;
                    counts.new_candidates += 1;
                    tx.last_insert_rowid()
                }
            };
            if insert_mention(
                &tx,
                "relation_evidence",
                candidate_id,
                &proposal.evidence,
                now_ms,
            )? > 0
            {
                counts.mentions_added += 1;
            } else {
                counts.duplicates += 1;
            }
        }
        tx.commit()?;
        Ok(counts)
    }

    pub(crate) fn mentions_of(
        &self,
        table: &str,
        candidate_id: i64,
    ) -> Result<Vec<MentionRecord>, StoreError> {
        // `table` is one of two literals from this module, never user input.
        let sql = format!(
            "SELECT m.rowid, m.document_id, d.current_path, m.revision_id, m.block_id,
                    m.raw_start, m.raw_end, m.surface_form, m.evidence_text,
                    m.source, m.created_at
             FROM {table} m JOIN document d ON d.document_id = m.document_id
             WHERE m.candidate_id = ?1 ORDER BY m.created_at, m.rowid"
        );
        self.mentions_query(&sql, [candidate_id])
    }

    /// Evidence rows for one query whose columns are the mention
    /// columns, oldest first. `sql` is a literal from this crate,
    /// never user input.
    pub(crate) fn mentions_query(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<MentionRecord>, StoreError> {
        let mut statement = self.connection.prepare(sql)?;
        let rows = statement.query_map(params, |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, i64>(10)?,
            ))
        })?;
        let mut mentions = Vec::new();
        for row in rows {
            let (id, document, path, revision, block, start, end, surface, evidence, source, at) =
                row?;
            mentions.push(MentionRecord {
                id,
                document_id: doc_from(&document)?,
                document_path: path_from(&path)?,
                revision_id: rev_from(&revision)?,
                block_id: block.and_then(BlockId::from_stored),
                raw_start: u64::try_from(start)
                    .map_err(|_| corrupt("a mention raw start is negative"))?,
                raw_end: u64::try_from(end)
                    .map_err(|_| corrupt("a mention raw end is negative"))?,
                surface_form: surface,
                evidence_text: evidence,
                source: source_from(&source)?,
                created_at_ms: at,
            });
        }
        Ok(mentions)
    }

    /// Entity candidates with judging context, oldest first; `state`
    /// keeps one review state (`Unreviewed` is the pending queue).
    pub fn entity_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<EntityCandidateRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT candidate_id, name, normalized_name, kind, source, model_name,
                    review_state, entity_id, created_at
             FROM entity_candidate
             WHERE (?1 IS NULL OR review_state = ?1)
             ORDER BY candidate_id",
        )?;
        let rows = statement.query_map(params![state.map(review_text)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, name, normalized, kind, source, model, review, entity, at) = row?;
            let candidate = EntityCandidateId::from_stored(id)
                .ok_or_else(|| corrupt(format!("`{id}` is not an entity candidate id")))?;
            records.push(EntityCandidateRecord {
                id: candidate,
                name,
                normalized_name: normalized,
                kind: kind_from(&kind)?,
                source: source_from(&source)?,
                model_name: model,
                review_state: review_from(&review)?,
                entity_id: entity.as_deref().map(entity_from).transpose()?,
                created_at_ms: at,
                mentions: self.mentions_of("entity_mention", id)?,
                judgements: self.entity_candidate_judgements(candidate)?,
            });
        }
        Ok(records)
    }

    /// Every judgement on one entity candidate, oldest first.
    pub fn entity_candidate_judgements(
        &self,
        candidate: EntityCandidateId,
    ) -> Result<Vec<EntityCandidateJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, decision, kind, entity_id, decided_by,
                    reason, supersedes_judgement_id, created_at
             FROM entity_candidate_judgement
             WHERE candidate_id = ?1 ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([candidate.as_stored()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut judgements = Vec::new();
        for row in rows {
            let (id, decision, kind, entity, decided_by, reason, supersedes, at) = row?;
            judgements.push(
                EntityCandidateJudgement::new(
                    judgement_from(&id)?,
                    candidate,
                    decision_from(&decision)?,
                    kind.as_deref().map(kind_from).transpose()?,
                    entity.as_deref().map(entity_from).transpose()?,
                    decided_by,
                    reason,
                    supersedes.as_deref().map(judgement_from).transpose()?,
                    at,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// Relation candidates with judging context, oldest first.
    pub fn relation_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<RelationCandidateRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT candidate_id, subject_name, predicate, object_name, source,
                    model_name, review_state, relation_id, created_at
             FROM relation_candidate
             WHERE (?1 IS NULL OR review_state = ?1)
             ORDER BY candidate_id",
        )?;
        let rows = statement.query_map(params![state.map(review_text)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, subject, predicate, object, source, model, review, relation, at) = row?;
            let candidate = RelationCandidateId::from_stored(id)
                .ok_or_else(|| corrupt(format!("`{id}` is not a relation candidate id")))?;
            records.push(RelationCandidateRecord {
                id: candidate,
                subject_name: subject,
                predicate,
                object_name: object,
                source: source_from(&source)?,
                model_name: model,
                review_state: review_from(&review)?,
                relation_id: relation.as_deref().map(relation_from).transpose()?,
                created_at_ms: at,
                evidence: self.mentions_of("relation_evidence", id)?,
                judgements: self.relation_candidate_judgements(candidate)?,
            });
        }
        Ok(records)
    }

    /// Every judgement on one relation candidate, oldest first.
    pub fn relation_candidate_judgements(
        &self,
        candidate: RelationCandidateId,
    ) -> Result<Vec<RelationCandidateJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, decision, predicate, relation_id, decided_by,
                    reason, supersedes_judgement_id, created_at
             FROM relation_candidate_judgement
             WHERE candidate_id = ?1 ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([candidate.as_stored()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut judgements = Vec::new();
        for row in rows {
            let (id, decision, predicate, relation, decided_by, reason, supersedes, at) = row?;
            judgements.push(
                RelationCandidateJudgement::new(
                    judgement_from(&id)?,
                    candidate,
                    decision_from(&decision)?,
                    predicate,
                    relation.as_deref().map(relation_from).transpose()?,
                    decided_by,
                    reason,
                    supersedes.as_deref().map(judgement_from).transpose()?,
                    at,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// Accepted entities with mention counts, in label order.
    pub fn entities(&self) -> Result<Vec<EntityRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT e.entity_id, e.canonical_label, e.normalized_name, e.kind,
                    e.created_at,
                    (SELECT COUNT(*) FROM entity_mention m
                     JOIN entity_candidate c ON c.candidate_id = m.candidate_id
                     LEFT JOIN entity_mention_assignment a
                       ON a.mention_id = m.mention_id
                      AND a.superseded_by_judgement IS NULL
                     WHERE COALESCE(a.entity_id, c.entity_id) = e.entity_id)
             FROM entity e ORDER BY e.canonical_label, e.entity_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, label, normalized, kind, at, mentions) = row?;
            records.push(EntityRecord {
                entity: Entity::new(entity_from(&id)?, label, kind_from(&kind)?)
                    .map_err(|e| corrupt(format!("stored entity is invalid: {e}")))?,
                normalized_name: normalized,
                mention_count: usize::try_from(mentions).unwrap_or(0),
                created_at_ms: at,
            });
        }
        Ok(records)
    }

    /// Every accepted entity's presence in live documents' active
    /// revisions (DEC-027), label order. Mentions naming a superseded
    /// revision, or a tombstoned document, are stale evidence and do
    /// not appear.
    pub fn entity_presence(&self) -> Result<Vec<EntityPresenceRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT e.entity_id, e.canonical_label, e.kind, m.document_id, COUNT(*)
             FROM entity_mention m
             JOIN entity_candidate c ON c.candidate_id = m.candidate_id
             LEFT JOIN entity_mention_assignment a
               ON a.mention_id = m.mention_id
              AND a.superseded_by_judgement IS NULL
             JOIN entity e ON e.entity_id = COALESCE(a.entity_id, c.entity_id)
             JOIN document d ON d.document_id = m.document_id
                  AND d.active_revision_id = m.revision_id
                  AND d.state = 'live'
             GROUP BY e.entity_id, m.document_id
             ORDER BY e.canonical_label, e.entity_id, m.document_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, label, kind, document, mentions) = row?;
            records.push(EntityPresenceRecord {
                entity_id: entity_from(&id)?,
                label,
                kind: kind_from(&kind)?,
                document_id: doc_from(&document)?,
                mention_count: usize::try_from(mentions).unwrap_or(0),
            });
        }
        Ok(records)
    }

    /// Every accepted relation's presence in live documents' active
    /// revisions (DEC-031), predicate order. Evidence naming a
    /// superseded revision, or a tombstoned document, is stale and
    /// does not appear.
    pub fn relation_presence(&self) -> Result<Vec<RelationPresenceRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT r.relation_id, r.subject_name, r.predicate, r.object_name,
                    ev.document_id, COUNT(*)
             FROM relation_evidence ev
             JOIN relation_candidate c ON c.candidate_id = ev.candidate_id
             LEFT JOIN relation_evidence_assignment a
               ON a.evidence_id = ev.evidence_id
              AND a.superseded_by_judgement IS NULL
             JOIN relation r ON r.relation_id = COALESCE(a.relation_id, c.relation_id)
             JOIN document d ON d.document_id = ev.document_id
                  AND d.active_revision_id = ev.revision_id
                  AND d.state = 'live'
             GROUP BY r.relation_id, ev.document_id
             ORDER BY r.predicate, r.subject_name, r.object_name, ev.document_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, subject, predicate, object, document, evidence) = row?;
            records.push(RelationPresenceRecord {
                relation_id: relation_from(&id)?,
                subject_name: subject,
                predicate,
                object_name: object,
                document_id: doc_from(&document)?,
                evidence_count: usize::try_from(evidence).unwrap_or(0),
            });
        }
        Ok(records)
    }

    /// Accepted relations with evidence counts, oldest first.
    pub fn relations(&self) -> Result<Vec<RelationRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT r.relation_id, r.subject_name, r.predicate, r.object_name,
                    r.created_at,
                    (SELECT COUNT(*) FROM relation_evidence ev
                     JOIN relation_candidate c ON c.candidate_id = ev.candidate_id
                     LEFT JOIN relation_evidence_assignment a
                       ON a.evidence_id = ev.evidence_id
                      AND a.superseded_by_judgement IS NULL
                     WHERE COALESCE(a.relation_id, c.relation_id) = r.relation_id)
             FROM relation r ORDER BY r.created_at, r.rowid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, subject, predicate, object, at, evidence) = row?;
            records.push(RelationRecord {
                relation: Relation::new(relation_from(&id)?, subject, predicate, object)
                    .map_err(|e| corrupt(format!("stored relation is invalid: {e}")))?,
                evidence_count: usize::try_from(evidence).unwrap_or(0),
                created_at_ms: at,
            });
        }
        Ok(records)
    }

    /// Judge an entity candidate in one transaction. Acceptance creates
    /// the entity (with the kind the author chose, defaulting to the
    /// proposed kind at the caller) and records the judgement naming it;
    /// rejection records the judgement alone. Changing a rejection into
    /// an acceptance supersedes the earlier judgement; an accepted
    /// candidate cannot be judged again, and recording the decision
    /// already in force is refused.
    #[allow(clippy::too_many_arguments)]
    pub fn judge_entity_candidate(
        &mut self,
        judgement_id: JudgementId,
        entity_id: EntityId,
        candidate: EntityCandidateId,
        decision: CandidateDecision,
        kind: Option<EntityKind>,
        decided_by: &str,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<(EntityCandidateJudgement, Option<Entity>), StoreError> {
        let tx = self.connection.transaction()?;
        let row: Option<(String, String, String)> = tx
            .query_row(
                "SELECT name, normalized_name, review_state
                 FROM entity_candidate WHERE candidate_id = ?1",
                [candidate.as_stored()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (name, normalized, current) = match row {
            Some(row) => row,
            None => return Err(StoreError::UnknownEntityCandidate(candidate)),
        };
        let current = review_from(&current)?;
        if current == ReviewState::Accepted {
            return Err(invalid(format!(
                "entity candidate {candidate} is already accepted; its entity exists"
            )));
        }
        if current == decision.review_state() {
            return Err(invalid(format!(
                "entity candidate {candidate} is already {}",
                current.as_str()
            )));
        }
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM entity_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate.as_stored()],
                |row| row.get(0),
            )
            .optional()?;

        let mut entity = None;
        if decision == CandidateDecision::Accept {
            let kind = kind.ok_or_else(|| {
                invalid("accepting an entity candidate requires a kind".to_string())
            })?;
            let created =
                Entity::new(entity_id, name.clone(), kind).map_err(|e| invalid(e.to_string()))?;
            let clash: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM entity WHERE normalized_name = ?1 AND kind = ?2",
                    params![normalized, kind.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            if clash.is_some() {
                return Err(invalid(format!(
                    "an entity named {name} of kind {} already exists",
                    kind.as_str()
                )));
            }
            if kind == EntityKind::Motif {
                let motif_clash: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM motif_candidate c
                         JOIN motif m ON m.motif_id = c.motif_id
                         WHERE c.entity_name_key = ?1",
                        [&normalized],
                        |row| row.get(0),
                    )
                    .optional()?;
                if motif_clash.is_some() {
                    return Err(invalid(format!(
                        "{name} is already accepted as a motif (DEC-024)"
                    )));
                }
            }
            tx.execute(
                "INSERT INTO entity (entity_id, canonical_label, normalized_name, kind, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    entity_text(entity_id),
                    name,
                    normalized,
                    kind.as_str(),
                    now_ms,
                ],
            )?;
            entity = Some(created);
        }

        let judgement = EntityCandidateJudgement::new(
            judgement_id,
            candidate,
            decision,
            kind,
            entity.as_ref().map(|e| e.id()),
            decided_by,
            reason,
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO entity_candidate_judgement
                 (judgement_id, candidate_id, decision, kind, entity_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                judgement_text(judgement.id()),
                candidate.as_stored(),
                decision.as_str(),
                judgement.kind().map(|kind| kind.as_str()),
                judgement.entity_id().map(entity_text),
                judgement.decided_by(),
                judgement.reason(),
                judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        tx.execute(
            "UPDATE entity_candidate SET review_state = ?1, entity_id = ?2
             WHERE candidate_id = ?3",
            params![
                review_text(decision.review_state()),
                entity.as_ref().map(|e| entity_text(e.id())),
                candidate.as_stored(),
            ],
        )?;
        tx.commit()?;
        Ok((judgement, entity))
    }

    /// Judge a relation candidate in one transaction. Acceptance creates
    /// the relation with the predicate label the author accepted
    /// (possibly edited from the proposal; `predicate_normalized` is its
    /// identity key) and records the judgement naming it. The resurface
    /// key stays the proposed triple. Same supersession rules as entity
    /// candidates.
    #[allow(clippy::too_many_arguments)]
    pub fn judge_relation_candidate(
        &mut self,
        judgement_id: JudgementId,
        relation_id: RelationId,
        candidate: RelationCandidateId,
        decision: CandidateDecision,
        predicate: Option<(String, String)>,
        decided_by: &str,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<(RelationCandidateJudgement, Option<Relation>), StoreError> {
        let tx = self.connection.transaction()?;
        let row: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT subject_name, subject_normalized, object_name,
                        object_normalized, review_state
                 FROM relation_candidate WHERE candidate_id = ?1",
                [candidate.as_stored()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let (subject, subject_normalized, object, object_normalized, current) = match row {
            Some(row) => row,
            None => return Err(StoreError::UnknownRelationCandidate(candidate)),
        };
        let current = review_from(&current)?;
        if current == ReviewState::Accepted {
            return Err(invalid(format!(
                "relation candidate {candidate} is already accepted; its relation exists"
            )));
        }
        if current == decision.review_state() {
            return Err(invalid(format!(
                "relation candidate {candidate} is already {}",
                current.as_str()
            )));
        }
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM relation_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate.as_stored()],
                |row| row.get(0),
            )
            .optional()?;

        let mut relation = None;
        let mut accepted_predicate = None;
        if decision == CandidateDecision::Accept {
            let (label, normalized) = predicate.ok_or_else(|| {
                invalid("accepting a relation candidate requires a predicate".to_string())
            })?;
            let created =
                Relation::new(relation_id, subject.clone(), label.clone(), object.clone())
                    .map_err(|e| invalid(e.to_string()))?;
            let clash: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM relation
                     WHERE subject_normalized = ?1 AND predicate_normalized = ?2
                       AND object_normalized = ?3",
                    params![subject_normalized, normalized, object_normalized],
                    |row| row.get(0),
                )
                .optional()?;
            if clash.is_some() {
                return Err(invalid(format!(
                    "the relation {subject} — {label} — {object} already exists"
                )));
            }
            tx.execute(
                "INSERT INTO relation
                     (relation_id, subject_name, subject_normalized, predicate,
                      predicate_normalized, object_name, object_normalized, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    relation_text(relation_id),
                    subject,
                    subject_normalized,
                    label,
                    normalized,
                    object,
                    object_normalized,
                    now_ms,
                ],
            )?;
            accepted_predicate = Some(label);
            relation = Some(created);
        }

        let judgement = RelationCandidateJudgement::new(
            judgement_id,
            candidate,
            decision,
            accepted_predicate,
            relation.as_ref().map(|r| r.id()),
            decided_by,
            reason,
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO relation_candidate_judgement
                 (judgement_id, candidate_id, decision, predicate, relation_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                judgement_text(judgement.id()),
                candidate.as_stored(),
                decision.as_str(),
                judgement.predicate(),
                judgement.relation_id().map(relation_text),
                judgement.decided_by(),
                judgement.reason(),
                judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        tx.execute(
            "UPDATE relation_candidate SET review_state = ?1, relation_id = ?2
             WHERE candidate_id = ?3",
            params![
                review_text(decision.review_state()),
                relation.as_ref().map(|r| relation_text(r.id())),
                candidate.as_stored(),
            ],
        )?;
        tx.commit()?;
        Ok((judgement, relation))
    }
    /// Mentions currently owned by an accepted entity (DEC-029):
    /// proposed under its candidate, minus mentions a split moved
    /// away, plus mentions a split moved onto it. Oldest first.
    pub fn entity_mentions(&self, entity: EntityId) -> Result<Vec<MentionRecord>, StoreError> {
        self.mentions_query(
            "SELECT m.rowid, m.document_id, d.current_path, m.revision_id, m.block_id,
                    m.raw_start, m.raw_end, m.surface_form, m.evidence_text,
                    m.source, m.created_at
             FROM entity_mention m
             JOIN entity_candidate c ON c.candidate_id = m.candidate_id
             JOIN document d ON d.document_id = m.document_id
             LEFT JOIN entity_mention_assignment a
               ON a.mention_id = m.mention_id
              AND a.superseded_by_judgement IS NULL
             WHERE COALESCE(a.entity_id, c.entity_id) = ?1
             ORDER BY m.created_at, m.rowid",
            [entity_text(entity)],
        )
    }

    /// Entity merge/split links; superseded ones only when asked
    /// (history), oldest first.
    pub fn entity_links(&self, include_superseded: bool) -> Result<Vec<EntityLink>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT link_id, entity_a, entity_b, kind, judgement_id,
                    superseded_by_judgement, created_at
             FROM entity_link
             WHERE (?1 OR superseded_by_judgement IS NULL)
             ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([include_superseded], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        let mut links = Vec::new();
        for row in rows {
            let (id, a, b, kind, judgement, superseded, at) = row?;
            links.push(EntityLink::from_stored(
                entity_link_from(&id)?,
                entity_from(&a)?,
                entity_from(&b)?,
                EntityLinkKind::parse(&kind)
                    .ok_or_else(|| corrupt(format!("unknown entity link kind `{kind}`")))?,
                judgement_from(&judgement)?,
                superseded.as_deref().map(judgement_from).transpose()?,
                at,
            ));
        }
        Ok(links)
    }

    /// Every entity merge/unmerge/split judgement, oldest first.
    pub fn entity_judgements(&self) -> Result<Vec<EntityJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, kind, decided_by, reason, created_at
             FROM entity_judgement ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut judgements = Vec::new();
        for row in rows {
            let (id, kind, decided_by, reason, at) = row?;
            judgements.push(
                EntityJudgement::new(
                    judgement_from(&id)?,
                    EntityJudgementKind::parse(&kind).ok_or_else(|| {
                        corrupt(format!("unknown entity judgement kind `{kind}`"))
                    })?,
                    decided_by,
                    reason,
                    at,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// Merge two accepted entities: both ids, labels, kinds and
    /// evidence preserved, one link created (DEC-029, the story
    /// pattern). Kinds need not match — the same person accepted as
    /// character and as person is the motivating case. A pair already
    /// merged (in either order) is refused.
    pub fn merge_entities(
        &mut self,
        link: &EntityLink,
        judgement: &EntityJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        require_entity(&tx, link.entity_a())?;
        require_entity(&tx, link.entity_b())?;
        let already: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM entity_link
                 WHERE kind = 'merge' AND superseded_by_judgement IS NULL
                   AND ((entity_a = ?1 AND entity_b = ?2)
                        OR (entity_a = ?2 AND entity_b = ?1))",
                params![entity_text(link.entity_a()), entity_text(link.entity_b())],
                |row| row.get(0),
            )
            .optional()?;
        if already.is_some() {
            return Err(invalid("these entities are already merged".to_string()));
        }
        insert_entity_judgement(&tx, judgement)?;
        insert_entity_link(&tx, link)?;
        tx.commit()?;
        Ok(())
    }

    /// Unmerge: supersede the merge link by a new judgement. Mentions
    /// and evidence are not touched. A split link cannot be unmerged.
    pub fn unmerge_entity(
        &mut self,
        link: EntityLinkId,
        judgement: &EntityJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        let current: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT kind, superseded_by_judgement FROM entity_link WHERE link_id = ?1",
                [entity_link_text(link)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match current {
            None => return Err(StoreError::UnknownEntityLink(link)),
            Some((kind, _)) if kind != "merge" => {
                return Err(invalid("only a merge link can be unmerged".to_string()));
            }
            Some((_, Some(_))) => {
                return Err(invalid("this link is already superseded".to_string()));
            }
            Some(_) => {}
        }
        insert_entity_judgement(&tx, judgement)?;
        tx.execute(
            "UPDATE entity_link SET superseded_by_judgement = ?2 WHERE link_id = ?1",
            params![entity_link_text(link), judgement_text(judgement.id())],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Split selected mentions of an accepted entity onto a fresh
    /// accepted entity (DEC-029), one transaction, nothing deleted.
    /// The mention rows keep their candidate, span and provenance; an
    /// assignment row per moved mention records the new owner under
    /// the split judgement, superseding any earlier assignment. The
    /// new label gets an accepted candidate (source `split`, or a
    /// pending candidate of that name and kind adopted) with its own
    /// candidate judgement, so extraction later proposing the label
    /// absorbs into the new entity instead of duplicating it. A name
    /// rejected under the split kind is never resurrected, and an
    /// already accepted
    /// label+kind is refused — merging is the way to join those.
    /// Moving no mention, or every mention the entity owns, is
    /// refused: the primary branch keeps at least one.
    #[allow(clippy::too_many_arguments)]
    pub fn split_entity(
        &mut self,
        label: &str,
        normalized_name: &str,
        kind: EntityKind,
        link: &EntityLink,
        judgement: &EntityJudgement,
        candidate_judgement_id: JudgementId,
        moved: &[MentionId],
        now_ms: i64,
    ) -> Result<Entity, StoreError> {
        let source = link.entity_a();
        let branch_id = link.entity_b();
        let mut moved: Vec<MentionId> = moved.to_vec();
        moved.sort();
        moved.dedup();
        if moved.is_empty() {
            return Err(invalid(
                "a split must move at least one mention".to_string(),
            ));
        }
        let branch = Entity::new(branch_id, label, kind).map_err(|e| invalid(e.to_string()))?;
        let tx = self.connection.transaction()?;
        require_entity(&tx, source)?;

        // Every moved mention exists and is currently owned by the
        // source; the source keeps at least one mention.
        for mention in &moved {
            let owner: Option<Option<String>> = tx
                .query_row(
                    "SELECT COALESCE(a.entity_id, c.entity_id)
                     FROM entity_mention m
                     JOIN entity_candidate c ON c.candidate_id = m.candidate_id
                     LEFT JOIN entity_mention_assignment a
                       ON a.mention_id = m.mention_id
                      AND a.superseded_by_judgement IS NULL
                     WHERE m.mention_id = ?1",
                    [mention.as_stored()],
                    |row| row.get(0),
                )
                .optional()?;
            match owner {
                None => return Err(StoreError::UnknownMention(*mention)),
                Some(owner) if owner.as_deref() != Some(entity_text(source).as_str()) => {
                    return Err(invalid(format!(
                        "mention {mention} does not belong to this entity"
                    )));
                }
                Some(_) => {}
            }
        }

        let owned: i64 = tx.query_row(
            "SELECT COUNT(*) FROM entity_mention m
             JOIN entity_candidate c ON c.candidate_id = m.candidate_id
             LEFT JOIN entity_mention_assignment a
               ON a.mention_id = m.mention_id
              AND a.superseded_by_judgement IS NULL
             WHERE COALESCE(a.entity_id, c.entity_id) = ?1",
            [entity_text(source)],
            |row| row.get(0),
        )?;
        if owned <= moved.len() as i64 {
            return Err(invalid(
                "a split must leave at least one mention on the primary branch".to_string(),
            ));
        }

        // The new label must not resurrect a name rejected under
        // this kind, or duplicate an accepted entity.
        let rejected: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM entity_candidate
                 WHERE normalized_name = ?1 AND kind = ?2
                   AND review_state = 'rejected'",
                params![normalized_name, kind.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if rejected.is_some() {
            return Err(invalid(format!(
                "the name {label} was rejected as {} before; a split does not resurrect it",
                kind.as_str()
            )));
        }
        let clash: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM entity WHERE normalized_name = ?1 AND kind = ?2",
                params![normalized_name, kind.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if clash.is_some() {
            return Err(invalid(format!(
                "an entity named {label} of kind {} already exists; merge instead",
                kind.as_str()
            )));
        }
        if kind == EntityKind::Motif {
            let motif_clash: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM motif_candidate c
                     JOIN motif m ON m.motif_id = c.motif_id
                     WHERE c.entity_name_key = ?1",
                    [normalized_name],
                    |row| row.get(0),
                )
                .optional()?;
            if motif_clash.is_some() {
                return Err(invalid(format!(
                    "{label} is already accepted as a motif (DEC-024)"
                )));
            }
        }
        let candidate: Option<(i64, String)> = tx
            .query_row(
                "SELECT candidate_id, review_state FROM entity_candidate
                 WHERE normalized_name = ?1 AND kind = ?2",
                params![normalized_name, kind.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((_, state)) = &candidate {
            if review_from(state)? == ReviewState::Accepted {
                return Err(invalid(format!(
                    "an entity named {label} of kind {} already exists; merge instead",
                    kind.as_str()
                )));
            }
        }

        insert_entity_judgement(&tx, judgement)?;
        tx.execute(
            "INSERT INTO entity (entity_id, canonical_label, normalized_name, kind, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                entity_text(branch_id),
                label,
                normalized_name,
                kind.as_str(),
                now_ms,
            ],
        )?;
        // The accepted candidate extraction will absorb into: adopt a
        // pending one of this name and kind, else create it.
        let candidate_id = match candidate {
            Some((id, _)) => {
                tx.execute(
                    "UPDATE entity_candidate
                     SET review_state = 'accepted', entity_id = ?1
                     WHERE candidate_id = ?2",
                    params![entity_text(branch_id), id],
                )?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO entity_candidate
                         (name, normalized_name, kind, source, model_name,
                          review_state, entity_id, created_at)
                     VALUES (?1, ?2, ?3, 'split', NULL, 'accepted', ?4, ?5)",
                    params![
                        label,
                        normalized_name,
                        kind.as_str(),
                        entity_text(branch_id),
                        now_ms,
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM entity_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate_id],
                |row| row.get(0),
            )
            .optional()?;
        let candidate_judgement = EntityCandidateJudgement::new(
            candidate_judgement_id,
            EntityCandidateId::from_stored(candidate_id)
                .ok_or_else(|| corrupt("a split candidate id is not positive"))?,
            CandidateDecision::Accept,
            Some(kind),
            Some(branch_id),
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO entity_candidate_judgement
                 (judgement_id, candidate_id, decision, kind, entity_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, 'accept', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                judgement_text(candidate_judgement.id()),
                candidate_id,
                kind.as_str(),
                entity_text(branch_id),
                candidate_judgement.decided_by(),
                candidate_judgement.reason(),
                candidate_judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        insert_entity_link(&tx, link)?;
        for mention in &moved {
            tx.execute(
                "UPDATE entity_mention_assignment
                 SET superseded_by_judgement = ?2
                 WHERE mention_id = ?1 AND superseded_by_judgement IS NULL",
                params![mention.as_stored(), judgement_text(judgement.id())],
            )?;
            tx.execute(
                "INSERT INTO entity_mention_assignment
                     (mention_id, entity_id, judgement_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    mention.as_stored(),
                    entity_text(branch_id),
                    judgement_text(judgement.id()),
                    now_ms,
                ],
            )?;
        }
        tx.commit()?;
        Ok(branch)
    }

    /// Evidence currently owned by an accepted relation (DEC-032):
    /// proposed under its candidate, minus evidence a split moved
    /// away, plus evidence a split moved onto it. Oldest first.
    pub fn relation_evidence(
        &self,
        relation: RelationId,
    ) -> Result<Vec<MentionRecord>, StoreError> {
        self.mentions_query(
            "SELECT ev.rowid, ev.document_id, d.current_path, ev.revision_id, ev.block_id,
                    ev.raw_start, ev.raw_end, ev.surface_form, ev.evidence_text,
                    ev.source, ev.created_at
             FROM relation_evidence ev
             JOIN relation_candidate c ON c.candidate_id = ev.candidate_id
             JOIN document d ON d.document_id = ev.document_id
             LEFT JOIN relation_evidence_assignment a
               ON a.evidence_id = ev.evidence_id
              AND a.superseded_by_judgement IS NULL
             WHERE COALESCE(a.relation_id, c.relation_id) = ?1
             ORDER BY ev.created_at, ev.rowid",
            [relation_text(relation)],
        )
    }

    /// Relation merge/split links; superseded ones only when asked
    /// (history), oldest first.
    pub fn relation_links(
        &self,
        include_superseded: bool,
    ) -> Result<Vec<RelationLink>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT link_id, relation_a, relation_b, kind, judgement_id,
                    superseded_by_judgement, created_at
             FROM relation_link
             WHERE (?1 OR superseded_by_judgement IS NULL)
             ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([include_superseded], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        let mut links = Vec::new();
        for row in rows {
            let (id, a, b, kind, judgement, superseded, at) = row?;
            links.push(RelationLink::from_stored(
                relation_link_from(&id)?,
                relation_from(&a)?,
                relation_from(&b)?,
                RelationLinkKind::parse(&kind)
                    .ok_or_else(|| corrupt(format!("unknown relation link kind `{kind}`")))?,
                judgement_from(&judgement)?,
                superseded.as_deref().map(judgement_from).transpose()?,
                at,
            ));
        }
        Ok(links)
    }

    /// Every relation merge/unmerge/split judgement, oldest first.
    pub fn relation_judgements(&self) -> Result<Vec<RelationJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, kind, decided_by, reason, created_at
             FROM relation_judgement ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut judgements = Vec::new();
        for row in rows {
            let (id, kind, decided_by, reason, at) = row?;
            judgements.push(
                RelationJudgement::new(
                    judgement_from(&id)?,
                    RelationJudgementKind::parse(&kind).ok_or_else(|| {
                        corrupt(format!("unknown relation judgement kind `{kind}`"))
                    })?,
                    decided_by,
                    reason,
                    at,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// Merge two accepted relations: both ids, triples and evidence
    /// preserved, one link created (DEC-032, the DEC-029 pattern).
    /// Only accepted relations merge — a pending or rejected
    /// candidate has no relation id to name, so merging onto a
    /// rejected triple is impossible here, not merely refused. A
    /// pair already merged (in either order) is refused.
    pub fn merge_relations(
        &mut self,
        link: &RelationLink,
        judgement: &RelationJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        require_relation(&tx, link.relation_a())?;
        require_relation(&tx, link.relation_b())?;
        let already: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM relation_link
                 WHERE kind = 'merge' AND superseded_by_judgement IS NULL
                   AND ((relation_a = ?1 AND relation_b = ?2)
                        OR (relation_a = ?2 AND relation_b = ?1))",
                params![
                    relation_text(link.relation_a()),
                    relation_text(link.relation_b())
                ],
                |row| row.get(0),
            )
            .optional()?;
        if already.is_some() {
            return Err(invalid_relation(
                "these relations are already merged".to_string(),
            ));
        }
        insert_relation_judgement(&tx, judgement)?;
        insert_relation_link(&tx, link)?;
        tx.commit()?;
        Ok(())
    }

    /// Unmerge: supersede the merge link by a new judgement.
    /// Evidence is not touched. A split link cannot be unmerged.
    pub fn unmerge_relation(
        &mut self,
        link: RelationLinkId,
        judgement: &RelationJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        let current: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT kind, superseded_by_judgement FROM relation_link WHERE link_id = ?1",
                [relation_link_text(link)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match current {
            None => return Err(StoreError::UnknownRelationLink(link)),
            Some((kind, _)) if kind != "merge" => {
                return Err(invalid_relation(
                    "only a merge link can be unmerged".to_string(),
                ));
            }
            Some((_, Some(_))) => {
                return Err(invalid_relation(
                    "this link is already superseded".to_string(),
                ));
            }
            Some(_) => {}
        }
        insert_relation_judgement(&tx, judgement)?;
        tx.execute(
            "UPDATE relation_link SET superseded_by_judgement = ?2 WHERE link_id = ?1",
            params![relation_link_text(link), judgement_text(judgement.id())],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Split selected evidence of an accepted relation onto a fresh
    /// accepted relation with the chosen triple (DEC-032), one
    /// transaction, nothing deleted. The evidence rows keep their
    /// candidate, span and provenance; an assignment row per moved
    /// fragment records the new owner under the split judgement,
    /// superseding any earlier assignment. The new triple gets an
    /// accepted candidate (source `split`, or a pending candidate of
    /// that triple adopted) with its own candidate judgement, so
    /// extraction later proposing the triple absorbs into the new
    /// relation instead of duplicating it. A rejected triple is
    /// never resurrected, and an already accepted triple is refused
    /// — merging is the way to join those. Moving no evidence, or
    /// every fragment the relation owns, is refused: the primary
    /// branch keeps at least one.
    #[allow(clippy::too_many_arguments)]
    pub fn split_relation(
        &mut self,
        subject: &str,
        subject_normalized: &str,
        predicate: &str,
        predicate_normalized: &str,
        object: &str,
        object_normalized: &str,
        link: &RelationLink,
        judgement: &RelationJudgement,
        candidate_judgement_id: JudgementId,
        moved: &[RelationEvidenceId],
        now_ms: i64,
    ) -> Result<Relation, StoreError> {
        let source = link.relation_a();
        let branch_id = link.relation_b();
        let mut moved: Vec<RelationEvidenceId> = moved.to_vec();
        moved.sort();
        moved.dedup();
        if moved.is_empty() {
            return Err(invalid_relation(
                "a split must move at least one evidence fragment".to_string(),
            ));
        }
        let branch = Relation::new(branch_id, subject, predicate, object)
            .map_err(|e| invalid_relation(e.to_string()))?;
        let tx = self.connection.transaction()?;
        require_relation(&tx, source)?;

        // Every moved fragment exists and is currently owned by the
        // source; the source keeps at least one fragment.
        for evidence in &moved {
            let owner: Option<Option<String>> = tx
                .query_row(
                    "SELECT COALESCE(a.relation_id, c.relation_id)
                     FROM relation_evidence ev
                     JOIN relation_candidate c ON c.candidate_id = ev.candidate_id
                     LEFT JOIN relation_evidence_assignment a
                       ON a.evidence_id = ev.evidence_id
                      AND a.superseded_by_judgement IS NULL
                     WHERE ev.evidence_id = ?1",
                    [evidence.as_stored()],
                    |row| row.get(0),
                )
                .optional()?;
            match owner {
                None => return Err(StoreError::UnknownRelationEvidence(*evidence)),
                Some(owner) if owner.as_deref() != Some(relation_text(source).as_str()) => {
                    return Err(invalid_relation(format!(
                        "evidence {evidence} does not belong to this relation"
                    )));
                }
                Some(_) => {}
            }
        }
        let owned: i64 = tx.query_row(
            "SELECT COUNT(*) FROM relation_evidence ev
             JOIN relation_candidate c ON c.candidate_id = ev.candidate_id
             LEFT JOIN relation_evidence_assignment a
               ON a.evidence_id = ev.evidence_id
              AND a.superseded_by_judgement IS NULL
             WHERE COALESCE(a.relation_id, c.relation_id) = ?1",
            [relation_text(source)],
            |row| row.get(0),
        )?;
        if owned <= moved.len() as i64 {
            return Err(invalid_relation(
                "a split must leave at least one evidence fragment on the primary branch"
                    .to_string(),
            ));
        }

        // The new triple must not resurrect a rejected triple or
        // duplicate an accepted relation.
        let candidate: Option<(i64, String)> = tx
            .query_row(
                "SELECT candidate_id, review_state FROM relation_candidate
                 WHERE subject_normalized = ?1 AND predicate_normalized = ?2
                   AND object_normalized = ?3",
                params![subject_normalized, predicate_normalized, object_normalized],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((_, state)) = &candidate {
            match review_from(state)? {
                ReviewState::Rejected => {
                    return Err(invalid_relation(format!(
                        "the relation {subject} — {predicate} — {object} was rejected                          before; a split does not resurrect it"
                    )));
                }
                ReviewState::Accepted => {
                    return Err(invalid_relation(format!(
                        "the relation {subject} — {predicate} — {object} already                          exists; merge instead"
                    )));
                }
                _ => {}
            }
        }
        let clash: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM relation
                 WHERE subject_normalized = ?1 AND predicate_normalized = ?2
                   AND object_normalized = ?3",
                params![subject_normalized, predicate_normalized, object_normalized],
                |row| row.get(0),
            )
            .optional()?;
        if clash.is_some() {
            return Err(invalid_relation(format!(
                "the relation {subject} — {predicate} — {object} already exists;                  merge instead"
            )));
        }

        insert_relation_judgement(&tx, judgement)?;
        tx.execute(
            "INSERT INTO relation
                 (relation_id, subject_name, subject_normalized, predicate,
                  predicate_normalized, object_name, object_normalized, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                relation_text(branch_id),
                subject,
                subject_normalized,
                predicate,
                predicate_normalized,
                object,
                object_normalized,
                now_ms,
            ],
        )?;
        // The accepted candidate extraction will absorb into: adopt a
        // pending one of this triple, else create it.
        let candidate_id = match candidate {
            Some((id, _)) => {
                tx.execute(
                    "UPDATE relation_candidate
                     SET review_state = 'accepted', relation_id = ?1
                     WHERE candidate_id = ?2",
                    params![relation_text(branch_id), id],
                )?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO relation_candidate
                         (subject_name, subject_normalized, predicate,
                          predicate_normalized, object_name, object_normalized,
                          source, model_name, review_state, relation_id, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'split', NULL, 'accepted', ?7, ?8)",
                    params![
                        subject,
                        subject_normalized,
                        predicate,
                        predicate_normalized,
                        object,
                        object_normalized,
                        relation_text(branch_id),
                        now_ms,
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM relation_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate_id],
                |row| row.get(0),
            )
            .optional()?;
        let candidate_judgement = RelationCandidateJudgement::new(
            candidate_judgement_id,
            RelationCandidateId::from_stored(candidate_id)
                .ok_or_else(|| corrupt("a split candidate id is not positive"))?,
            CandidateDecision::Accept,
            Some(predicate.to_string()),
            Some(branch_id),
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid_relation(e.to_string()))?;
        tx.execute(
            "INSERT INTO relation_candidate_judgement
                 (judgement_id, candidate_id, decision, predicate, relation_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, 'accept', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                judgement_text(candidate_judgement.id()),
                candidate_id,
                predicate,
                relation_text(branch_id),
                candidate_judgement.decided_by(),
                candidate_judgement.reason(),
                candidate_judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        insert_relation_link(&tx, link)?;
        for evidence in &moved {
            tx.execute(
                "UPDATE relation_evidence_assignment
                 SET superseded_by_judgement = ?2
                 WHERE evidence_id = ?1 AND superseded_by_judgement IS NULL",
                params![evidence.as_stored(), judgement_text(judgement.id())],
            )?;
            tx.execute(
                "INSERT INTO relation_evidence_assignment
                     (evidence_id, relation_id, judgement_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    evidence.as_stored(),
                    relation_text(branch_id),
                    judgement_text(judgement.id()),
                    now_ms,
                ],
            )?;
        }
        tx.commit()?;
        Ok(branch)
    }
}
