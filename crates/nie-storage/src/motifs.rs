//! Motif candidate persistence (DEC-024).
//!
//! Recurrence statistics, a frontmatter motif key, or a model propose
//! motif candidates with exact occurrence evidence; the proposal is a
//! candidate record, never a motif. Accepting creates the motif and
//! the candidate judgement in one transaction, so a motif created from
//! a candidate always carries its named human decision. The resurface
//! key is the normalized label: a rejected label never resurfaces and
//! gains no occurrences, an accepted motif absorbs new occurrences
//! without re-judgement, and signals merging on one label record both
//! bases. Motif rejection is scoped to motifs — it neither suppresses
//! an entity of the same name nor is suppressed by one — but an
//! accepted entity of kind `motif` and an accepted motif of the same
//! name cannot both be created. Judgements are append-only; this
//! module contains no DELETE.

use nie_domain::{
    CandidateDecision, DocumentId, JudgementId, Motif, MotifCandidateId, MotifCandidateJudgement,
    MotifId, MotifJudgement, MotifJudgementKind, MotifLink, MotifLinkId, MotifLinkKind,
    OccurrenceId, ReviewState,
};
use rusqlite::{params, OptionalExtension, Transaction};
use uuid::Uuid;

use crate::entities::{MentionRecord, NewMention, ProposalCounts};
use crate::error::StoreError;
use crate::store::{corrupt, doc_from, Store};
use crate::story::{judgement_from, judgement_text, review_from, review_text};

fn invalid(message: String) -> StoreError {
    StoreError::InvalidMotifOperation(message)
}

/// Stored occurrences per candidate at most, however many runs propose
/// it; the recorded total keeps counting.
pub const MAX_STORED_OCCURRENCES: usize = 20;

/// The recurrence part of a motif candidate's basis: how widely the
/// phrase recurs and how distinctive the scan ranked it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecurrenceBasis {
    /// Documents the phrase recurs in.
    pub document_count: usize,
    /// Occurrences found in total.
    pub occurrence_total: usize,
    /// Distinctiveness ranking score, thousandths.
    pub score_milli: i64,
}

/// What proposed a motif candidate, merged as signals accumulate on
/// one label: recurrence statistics, a model, a frontmatter key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MotifBasis {
    /// Recurrence statistics, when the phrase scan proposed it.
    pub recurrence: Option<RecurrenceBasis>,
    /// The model that proposed it, when a model did.
    pub model_name: Option<String>,
    /// A frontmatter motif key named it.
    pub frontmatter: bool,
}

impl MotifBasis {
    fn to_json(&self) -> String {
        let recurrence = self.recurrence.map(|basis| {
            serde_json::json!({
                "document_count": basis.document_count,
                "occurrence_total": basis.occurrence_total,
                "score_milli": basis.score_milli,
            })
        });
        serde_json::json!({
            "recurrence": recurrence,
            "model_name": self.model_name,
            "frontmatter": self.frontmatter,
        })
        .to_string()
    }

    fn from_json(text: &str) -> Result<Self, StoreError> {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| corrupt(format!("a motif basis is not JSON: {e}")))?;
        let recurrence = match value.get("recurrence") {
            None | Some(serde_json::Value::Null) => None,
            Some(recurrence) => Some(RecurrenceBasis {
                document_count: recurrence
                    .get("document_count")
                    .and_then(serde_json::Value::as_u64)
                    .map_or(0, |n| n as usize),
                occurrence_total: recurrence
                    .get("occurrence_total")
                    .and_then(serde_json::Value::as_u64)
                    .map_or(0, |n| n as usize),
                score_milli: recurrence
                    .get("score_milli")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0),
            }),
        };
        Ok(Self {
            recurrence,
            model_name: value
                .get("model_name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            frontmatter: value
                .get("frontmatter")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Merge a later signal into the recorded basis. Recurrence
    /// statistics are the latest scan's; a model name and the
    /// frontmatter flag, once recorded, stay recorded.
    fn merge(&mut self, other: &MotifBasis) {
        if other.recurrence.is_some() {
            self.recurrence = other.recurrence;
        }
        if other.model_name.is_some() {
            self.model_name = other.model_name.clone();
        }
        self.frontmatter |= other.frontmatter;
    }
}

/// One motif candidate to insert, as extraction proposes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMotifCandidate {
    /// Display label, in source form (or the model's label).
    pub label: String,
    /// Identity key (token keys joined; ZWNJ/spacing/script variants
    /// of a phrase are one label).
    pub normalized_label: String,
    /// The label in the entity identity key space, for the accepted
    /// entity-of-kind-motif guard.
    pub entity_name_key: String,
    /// What proposed it.
    pub basis: MotifBasis,
    /// Documents it is known to occur in.
    pub document_count: usize,
    /// Occurrences known in total (stored ones may be capped).
    pub occurrence_total: usize,
    /// Exact occurrence evidence to store (capped on insert).
    pub occurrences: Vec<NewMention>,
}

/// A stored motif candidate with the context a human needs to judge it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifCandidateRecord {
    /// Its stored identity.
    pub id: MotifCandidateId,
    /// Display label.
    pub label: String,
    /// Identity key.
    pub normalized_label: String,
    /// What proposed it, merged.
    pub basis: MotifBasis,
    /// Documents it is known to occur in.
    pub document_count: usize,
    /// Occurrences known in total.
    pub occurrence_total: usize,
    /// Current review state; `Unreviewed` is the pending queue.
    pub review_state: ReviewState,
    /// The motif acceptance created, when accepted.
    pub motif_id: Option<MotifId>,
    /// When it was proposed (Unix ms).
    pub created_at_ms: i64,
    /// Stored exact occurrences, oldest first.
    pub occurrences: Vec<MentionRecord>,
    /// Every judgement on it, oldest first.
    pub judgements: Vec<MotifCandidateJudgement>,
}

/// An accepted motif with its occurrence count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifRecord {
    /// The motif.
    pub motif: Motif,
    /// Identity key.
    pub normalized_label: String,
    /// Stored occurrences currently owned by it: through its
    /// candidate, minus occurrences a split moved away, plus
    /// occurrences a split moved onto it (DEC-029).
    pub occurrence_count: usize,
    /// Occurrences known in total.
    pub occurrence_total: usize,
    /// Documents it is known to occur in.
    pub document_count: usize,
    /// When it was accepted (Unix ms).
    pub created_at_ms: i64,
}

/// An accepted motif occurring in one live document's active revision
/// (DEC-027), the motif twin of `EntityPresenceRecord`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifPresenceRecord {
    /// The motif.
    pub motif_id: MotifId,
    /// Its current label.
    pub label: String,
    /// The document it occurs in.
    pub document_id: DocumentId,
    /// Stored occurrences in that document's active revision.
    pub occurrence_count: usize,
}

fn motif_text(id: MotifId) -> String {
    id.as_uuid().to_string()
}

fn motif_from(text: &str) -> Result<MotifId, StoreError> {
    Uuid::parse_str(text)
        .map(MotifId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a motif id")))
}

fn motif_link_text(id: MotifLinkId) -> String {
    id.as_uuid().to_string()
}

fn motif_link_from(text: &str) -> Result<MotifLinkId, StoreError> {
    Uuid::parse_str(text)
        .map(MotifLinkId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a motif link id")))
}

fn require_motif(tx: &Transaction<'_>, motif: MotifId) -> Result<(), StoreError> {
    let found: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM motif WHERE motif_id = ?1",
            [motif_text(motif)],
            |row| row.get(0),
        )
        .optional()?;
    match found {
        Some(_) => Ok(()),
        None => Err(StoreError::UnknownMotif(motif)),
    }
}

fn insert_motif_judgement(
    tx: &Transaction<'_>,
    judgement: &MotifJudgement,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO motif_judgement (judgement_id, kind, decided_by, reason, created_at)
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

fn insert_motif_link(tx: &Transaction<'_>, link: &MotifLink) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO motif_link
             (link_id, motif_a, motif_b, kind, judgement_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            motif_link_text(link.id()),
            motif_text(link.motif_a()),
            motif_text(link.motif_b()),
            link.kind().as_str(),
            judgement_text(link.judgement_id()),
            link.created_at_ms(),
        ],
    )?;
    Ok(())
}

fn decision_from(text: &str) -> Result<CandidateDecision, StoreError> {
    CandidateDecision::parse(text)
        .ok_or_else(|| corrupt(format!("unknown candidate decision `{text}`")))
}

impl Store {
    /// Insert proposed motif candidates and their occurrences.
    ///
    /// Sameness is the normalized label: a known candidate merges the
    /// basis, keeps the largest known counts, and gains occurrences
    /// (stored ones capped at [`MAX_STORED_OCCURRENCES`]) instead of
    /// duplicating. A rejected label suppresses the proposal and gains
    /// nothing; an accepted motif absorbs occurrences without
    /// re-judgement. A name already accepted as an entity of kind
    /// `motif` suppresses the proposal: the author already has it.
    pub fn insert_motif_proposals(
        &mut self,
        proposals: &[NewMotifCandidate],
        now_ms: i64,
    ) -> Result<ProposalCounts, StoreError> {
        let tx = self.connection.transaction()?;
        let mut counts = ProposalCounts::default();
        for proposal in proposals {
            let known: Option<(i64, String, String, i64, i64)> = tx
                .query_row(
                    "SELECT candidate_id, review_state, basis_json,
                            document_count, occurrence_total
                     FROM motif_candidate WHERE normalized_label = ?1",
                    [&proposal.normalized_label],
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
            let candidate_id = match known {
                Some((_, state, _, _, _)) if review_from(&state)? == ReviewState::Rejected => {
                    counts.suppressed += 1;
                    continue;
                }
                Some((id, _, basis_json, documents, total)) => {
                    let mut basis = MotifBasis::from_json(&basis_json)?;
                    basis.merge(&proposal.basis);
                    tx.execute(
                        "UPDATE motif_candidate
                         SET basis_json = ?1, document_count = ?2,
                             occurrence_total = ?3
                         WHERE candidate_id = ?4",
                        params![
                            basis.to_json(),
                            (documents.max(proposal.document_count as i64)),
                            (total.max(proposal.occurrence_total as i64)),
                            id,
                        ],
                    )?;
                    id
                }
                None => {
                    let entity_motif: Option<i64> = tx
                        .query_row(
                            "SELECT 1 FROM entity
                             WHERE normalized_name = ?1 AND kind = 'motif'",
                            [&proposal.entity_name_key],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if entity_motif.is_some() {
                        counts.suppressed += 1;
                        continue;
                    }
                    tx.execute(
                        "INSERT INTO motif_candidate
                             (label, normalized_label, entity_name_key, basis_json,
                              document_count, occurrence_total, review_state, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'unreviewed', ?7)",
                        params![
                            proposal.label,
                            proposal.normalized_label,
                            proposal.entity_name_key,
                            proposal.basis.to_json(),
                            proposal.document_count as i64,
                            proposal.occurrence_total as i64,
                            now_ms,
                        ],
                    )?;
                    counts.new_candidates += 1;
                    tx.last_insert_rowid()
                }
            };
            let stored: i64 = tx.query_row(
                "SELECT COUNT(*) FROM motif_occurrence WHERE candidate_id = ?1",
                [candidate_id],
                |row| row.get(0),
            )?;
            let mut room = MAX_STORED_OCCURRENCES.saturating_sub(stored as usize);
            for occurrence in &proposal.occurrences {
                if room == 0 {
                    break;
                }
                let inserted = tx.execute(
                    "INSERT INTO motif_occurrence
                         (candidate_id, document_id, revision_id, block_id,
                          raw_start, raw_end, surface_form, evidence_text,
                          source, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT (candidate_id, revision_id, raw_start, raw_end, source)
                     DO NOTHING",
                    params![
                        candidate_id,
                        occurrence.document_id.as_uuid().to_string(),
                        occurrence.revision_id.as_uuid().to_string(),
                        occurrence.block_id.map(|block| block.as_stored()),
                        i64::try_from(occurrence.raw_start)
                            .map_err(|_| corrupt("a raw start does not fit"))?,
                        i64::try_from(occurrence.raw_end)
                            .map_err(|_| corrupt("a raw end does not fit"))?,
                        occurrence.surface_form,
                        occurrence.evidence_text,
                        occurrence.source.as_str(),
                        now_ms,
                    ],
                )?;
                if inserted > 0 {
                    counts.mentions_added += 1;
                    room -= 1;
                } else {
                    counts.duplicates += 1;
                }
            }
        }
        tx.commit()?;
        Ok(counts)
    }

    /// Motif candidates with judging context, most distinctive first
    /// (recurrence score, then document count, then oldest); `state`
    /// keeps one review state (`Unreviewed` is the pending queue).
    pub fn motif_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<MotifCandidateRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT candidate_id, label, normalized_label, basis_json,
                    document_count, occurrence_total, review_state, motif_id,
                    created_at
             FROM motif_candidate
             WHERE (?1 IS NULL OR review_state = ?1)
             ORDER BY candidate_id",
        )?;
        let rows = statement.query_map(params![state.map(review_text)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, label, normalized, basis, documents, total, review, motif, at) = row?;
            let candidate = MotifCandidateId::from_stored(id)
                .ok_or_else(|| corrupt(format!("`{id}` is not a motif candidate id")))?;
            records.push(MotifCandidateRecord {
                id: candidate,
                label,
                normalized_label: normalized,
                basis: MotifBasis::from_json(&basis)?,
                document_count: usize::try_from(documents).unwrap_or(0),
                occurrence_total: usize::try_from(total).unwrap_or(0),
                review_state: review_from(&review)?,
                motif_id: motif.as_deref().map(motif_from).transpose()?,
                created_at_ms: at,
                occurrences: self.mentions_of("motif_occurrence", id)?,
                judgements: self.motif_candidate_judgements(candidate)?,
            });
        }
        records.sort_by(|a, b| {
            let score = |record: &MotifCandidateRecord| {
                record.basis.recurrence.map_or(0, |basis| basis.score_milli)
            };
            (score(b), b.document_count, b.occurrence_total)
                .cmp(&(score(a), a.document_count, a.occurrence_total))
                .then_with(|| a.id.as_stored().cmp(&b.id.as_stored()))
        });
        Ok(records)
    }

    /// Every judgement on one motif candidate, oldest first.
    pub fn motif_candidate_judgements(
        &self,
        candidate: MotifCandidateId,
    ) -> Result<Vec<MotifCandidateJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, decision, label, motif_id, decided_by,
                    reason, supersedes_judgement_id, created_at
             FROM motif_candidate_judgement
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
            let (id, decision, label, motif, decided_by, reason, supersedes, at) = row?;
            judgements.push(
                MotifCandidateJudgement::new(
                    judgement_from(&id)?,
                    candidate,
                    decision_from(&decision)?,
                    label,
                    motif.as_deref().map(motif_from).transpose()?,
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

    /// Accepted motifs with occurrence counts, in label order.
    pub fn motifs(&self) -> Result<Vec<MotifRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT m.motif_id, m.canonical_label, m.normalized_label, m.created_at,
                    c.document_count, c.occurrence_total,
                    (SELECT COUNT(*) FROM motif_occurrence o
                     JOIN motif_candidate oc ON oc.candidate_id = o.candidate_id
                     LEFT JOIN motif_occurrence_assignment a
                       ON a.occurrence_id = o.occurrence_id
                      AND a.superseded_by_judgement IS NULL
                     WHERE COALESCE(a.motif_id, oc.motif_id) = m.motif_id)
             FROM motif m
             JOIN motif_candidate c ON c.motif_id = m.motif_id
             ORDER BY m.canonical_label, m.motif_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, label, normalized, at, documents, total, stored) = row?;
            records.push(MotifRecord {
                motif: Motif::new(motif_from(&id)?, label)
                    .map_err(|e| corrupt(format!("stored motif is invalid: {e}")))?,
                normalized_label: normalized,
                occurrence_count: usize::try_from(stored).unwrap_or(0),
                occurrence_total: usize::try_from(total).unwrap_or(0),
                document_count: usize::try_from(documents).unwrap_or(0),
                created_at_ms: at,
            });
        }
        Ok(records)
    }

    /// Every accepted motif's presence in live documents' active
    /// revisions (DEC-027), label order. Occurrences naming a
    /// superseded revision, or a tombstoned document, are stale
    /// evidence and do not appear. Stored occurrences are capped
    /// (DEC-024), so a document whose occurrences were all beyond the
    /// cap does not appear either — a known limit, in DEC-027.
    pub fn motif_presence(&self) -> Result<Vec<MotifPresenceRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT m.motif_id, m.canonical_label, o.document_id, COUNT(*)
             FROM motif_occurrence o
             JOIN motif_candidate c ON c.candidate_id = o.candidate_id
             LEFT JOIN motif_occurrence_assignment a
               ON a.occurrence_id = o.occurrence_id
              AND a.superseded_by_judgement IS NULL
             JOIN motif m ON m.motif_id = COALESCE(a.motif_id, c.motif_id)
             JOIN document d ON d.document_id = o.document_id
                  AND d.active_revision_id = o.revision_id
                  AND d.state = 'live'
             GROUP BY m.motif_id, o.document_id
             ORDER BY m.canonical_label, m.motif_id, o.document_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, label, document, occurrences) = row?;
            records.push(MotifPresenceRecord {
                motif_id: motif_from(&id)?,
                label,
                document_id: doc_from(&document)?,
                occurrence_count: usize::try_from(occurrences).unwrap_or(0),
            });
        }
        Ok(records)
    }

    /// Judge a motif candidate in one transaction. Acceptance creates
    /// the motif with the label the author accepted (possibly edited
    /// from the proposal; the resurface key stays the proposed label's
    /// key) and records the judgement naming it. Changing a rejection
    /// into an acceptance supersedes the earlier judgement; an accepted
    /// candidate cannot be judged again, and recording the decision
    /// already in force is refused.
    #[allow(clippy::too_many_arguments)]
    pub fn judge_motif_candidate(
        &mut self,
        judgement_id: JudgementId,
        motif_id: MotifId,
        candidate: MotifCandidateId,
        decision: CandidateDecision,
        label: Option<String>,
        decided_by: &str,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<(MotifCandidateJudgement, Option<Motif>), StoreError> {
        let tx = self.connection.transaction()?;
        let row: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT label, normalized_label, entity_name_key, review_state
                 FROM motif_candidate WHERE candidate_id = ?1",
                [candidate.as_stored()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let (proposed_label, normalized, entity_name_key, current) = match row {
            Some(row) => row,
            None => return Err(StoreError::UnknownMotifCandidate(candidate)),
        };
        let current = review_from(&current)?;
        if current == ReviewState::Accepted {
            return Err(invalid(format!(
                "motif candidate {candidate} is already accepted; its motif exists"
            )));
        }
        if current == decision.review_state() {
            return Err(invalid(format!(
                "motif candidate {candidate} is already {}",
                current.as_str()
            )));
        }
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM motif_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate.as_stored()],
                |row| row.get(0),
            )
            .optional()?;

        let mut motif = None;
        let mut accepted_label = None;
        if decision == CandidateDecision::Accept {
            let label = label.unwrap_or_else(|| proposed_label.clone());
            let created =
                Motif::new(motif_id, label.clone()).map_err(|e| invalid(e.to_string()))?;
            let clash: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM motif WHERE normalized_label = ?1",
                    [&normalized],
                    |row| row.get(0),
                )
                .optional()?;
            if clash.is_some() {
                return Err(invalid(format!("a motif named {label} already exists")));
            }
            let entity_motif: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM entity
                     WHERE normalized_name = ?1 AND kind = 'motif'",
                    [&entity_name_key],
                    |row| row.get(0),
                )
                .optional()?;
            if entity_motif.is_some() {
                return Err(invalid(format!(
                    "{label} is already accepted as an entity of kind motif"
                )));
            }
            tx.execute(
                "INSERT INTO motif (motif_id, canonical_label, normalized_label, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![motif_text(motif_id), label, normalized, now_ms],
            )?;
            accepted_label = Some(label);
            motif = Some(created);
        }

        let judgement = MotifCandidateJudgement::new(
            judgement_id,
            candidate,
            decision,
            accepted_label,
            motif.as_ref().map(|m| m.id()),
            decided_by,
            reason,
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO motif_candidate_judgement
                 (judgement_id, candidate_id, decision, label, motif_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                judgement_text(judgement.id()),
                candidate.as_stored(),
                decision.as_str(),
                judgement.label(),
                judgement.motif_id().map(motif_text),
                judgement.decided_by(),
                judgement.reason(),
                judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        tx.execute(
            "UPDATE motif_candidate SET review_state = ?1, motif_id = ?2
             WHERE candidate_id = ?3",
            params![
                review_text(decision.review_state()),
                motif.as_ref().map(|m| motif_text(m.id())),
                candidate.as_stored(),
            ],
        )?;
        tx.commit()?;
        Ok((judgement, motif))
    }
    /// Occurrences currently owned by an accepted motif (DEC-029):
    /// proposed under its candidate, minus occurrences a split moved
    /// away, plus occurrences a split moved onto it. Oldest first.
    pub fn motif_occurrences(&self, motif: MotifId) -> Result<Vec<MentionRecord>, StoreError> {
        self.mentions_query(
            "SELECT o.rowid, o.document_id, d.current_path, o.revision_id, o.block_id,
                    o.raw_start, o.raw_end, o.surface_form, o.evidence_text,
                    o.source, o.created_at
             FROM motif_occurrence o
             JOIN motif_candidate c ON c.candidate_id = o.candidate_id
             JOIN document d ON d.document_id = o.document_id
             LEFT JOIN motif_occurrence_assignment a
               ON a.occurrence_id = o.occurrence_id
              AND a.superseded_by_judgement IS NULL
             WHERE COALESCE(a.motif_id, c.motif_id) = ?1
             ORDER BY o.created_at, o.rowid",
            [motif_text(motif)],
        )
    }

    /// Motif merge/split links; superseded ones only when asked
    /// (history), oldest first.
    pub fn motif_links(&self, include_superseded: bool) -> Result<Vec<MotifLink>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT link_id, motif_a, motif_b, kind, judgement_id,
                    superseded_by_judgement, created_at
             FROM motif_link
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
            links.push(MotifLink::from_stored(
                motif_link_from(&id)?,
                motif_from(&a)?,
                motif_from(&b)?,
                MotifLinkKind::parse(&kind)
                    .ok_or_else(|| corrupt(format!("unknown motif link kind `{kind}`")))?,
                judgement_from(&judgement)?,
                superseded.as_deref().map(judgement_from).transpose()?,
                at,
            ));
        }
        Ok(links)
    }

    /// Every motif merge/unmerge/split judgement, oldest first.
    pub fn motif_judgements(&self) -> Result<Vec<MotifJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, kind, decided_by, reason, created_at
             FROM motif_judgement ORDER BY created_at, rowid",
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
                MotifJudgement::new(
                    judgement_from(&id)?,
                    MotifJudgementKind::parse(&kind)
                        .ok_or_else(|| corrupt(format!("unknown motif judgement kind `{kind}`")))?,
                    decided_by,
                    reason,
                    at,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// Merge two accepted motifs: both ids, labels and evidence
    /// preserved, one link created (DEC-029, the story pattern). A
    /// pair already merged (in either order) is refused.
    pub fn merge_motifs(
        &mut self,
        link: &MotifLink,
        judgement: &MotifJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        require_motif(&tx, link.motif_a())?;
        require_motif(&tx, link.motif_b())?;
        let already: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM motif_link
                 WHERE kind = 'merge' AND superseded_by_judgement IS NULL
                   AND ((motif_a = ?1 AND motif_b = ?2)
                        OR (motif_a = ?2 AND motif_b = ?1))",
                params![motif_text(link.motif_a()), motif_text(link.motif_b())],
                |row| row.get(0),
            )
            .optional()?;
        if already.is_some() {
            return Err(invalid("these motifs are already merged".to_string()));
        }
        insert_motif_judgement(&tx, judgement)?;
        insert_motif_link(&tx, link)?;
        tx.commit()?;
        Ok(())
    }

    /// Unmerge: supersede the merge link by a new judgement.
    /// Occurrences and evidence are not touched. A split link cannot
    /// be unmerged.
    pub fn unmerge_motif(
        &mut self,
        link: MotifLinkId,
        judgement: &MotifJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        let current: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT kind, superseded_by_judgement FROM motif_link WHERE link_id = ?1",
                [motif_link_text(link)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match current {
            None => return Err(StoreError::UnknownMotifLink(link)),
            Some((kind, _)) if kind != "merge" => {
                return Err(invalid("only a merge link can be unmerged".to_string()));
            }
            Some((_, Some(_))) => {
                return Err(invalid("this link is already superseded".to_string()));
            }
            Some(_) => {}
        }
        insert_motif_judgement(&tx, judgement)?;
        tx.execute(
            "UPDATE motif_link SET superseded_by_judgement = ?2 WHERE link_id = ?1",
            params![motif_link_text(link), judgement_text(judgement.id())],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Split selected occurrences of an accepted motif onto a fresh
    /// accepted motif (DEC-029), one transaction, nothing deleted:
    /// the motif twin of `split_entity`. Occurrence rows keep their
    /// candidate, span and provenance; an assignment row per moved
    /// occurrence records the new owner under the split judgement.
    /// The new label gets an accepted candidate (or a pending one of
    /// that label adopted) with its own candidate judgement, so
    /// extraction later proposing the label absorbs into the new
    /// motif instead of duplicating it. A rejected label is never
    /// resurrected, and an already accepted label is refused —
    /// merging is the way to join those. Moving no occurrence, or
    /// every occurrence the motif owns, is refused.
    #[allow(clippy::too_many_arguments)]
    pub fn split_motif(
        &mut self,
        label: &str,
        normalized_label: &str,
        entity_name_key: &str,
        link: &MotifLink,
        judgement: &MotifJudgement,
        candidate_judgement_id: JudgementId,
        moved: &[OccurrenceId],
        now_ms: i64,
    ) -> Result<Motif, StoreError> {
        let source = link.motif_a();
        let branch_id = link.motif_b();
        let mut moved: Vec<OccurrenceId> = moved.to_vec();
        moved.sort();
        moved.dedup();
        if moved.is_empty() {
            return Err(invalid(
                "a split must move at least one occurrence".to_string(),
            ));
        }
        let branch = Motif::new(branch_id, label).map_err(|e| invalid(e.to_string()))?;
        let tx = self.connection.transaction()?;
        require_motif(&tx, source)?;

        let mut documents = std::collections::BTreeSet::new();
        for occurrence in &moved {
            let owner: Option<(Option<String>, String)> = tx
                .query_row(
                    "SELECT COALESCE(a.motif_id, c.motif_id), o.document_id
                     FROM motif_occurrence o
                     JOIN motif_candidate c ON c.candidate_id = o.candidate_id
                     LEFT JOIN motif_occurrence_assignment a
                       ON a.occurrence_id = o.occurrence_id
                      AND a.superseded_by_judgement IS NULL
                     WHERE o.occurrence_id = ?1",
                    [occurrence.as_stored()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match owner {
                None => return Err(StoreError::UnknownOccurrence(*occurrence)),
                Some((owner, _)) if owner.as_deref() != Some(motif_text(source).as_str()) => {
                    return Err(invalid(format!(
                        "occurrence {occurrence} does not belong to this motif"
                    )));
                }
                Some((_, document)) => {
                    documents.insert(document);
                }
            }
        }

        let owned: i64 = tx.query_row(
            "SELECT COUNT(*) FROM motif_occurrence o
             JOIN motif_candidate c ON c.candidate_id = o.candidate_id
             LEFT JOIN motif_occurrence_assignment a
               ON a.occurrence_id = o.occurrence_id
              AND a.superseded_by_judgement IS NULL
             WHERE COALESCE(a.motif_id, c.motif_id) = ?1",
            [motif_text(source)],
            |row| row.get(0),
        )?;
        if owned <= moved.len() as i64 {
            return Err(invalid(
                "a split must leave at least one occurrence on the primary branch".to_string(),
            ));
        }

        let candidate: Option<(i64, String)> = tx
            .query_row(
                "SELECT candidate_id, review_state FROM motif_candidate
                 WHERE normalized_label = ?1",
                [normalized_label],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((_, state)) = &candidate {
            match review_from(state)? {
                ReviewState::Rejected => {
                    return Err(invalid(format!(
                        "the label {label} was rejected before; a split does not resurrect it"
                    )));
                }
                ReviewState::Accepted => {
                    return Err(invalid(format!(
                        "a motif named {label} already exists; merge instead"
                    )));
                }
                _ => {}
            }
        }
        let clash: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM motif WHERE normalized_label = ?1",
                [normalized_label],
                |row| row.get(0),
            )
            .optional()?;
        if clash.is_some() {
            return Err(invalid(format!(
                "a motif named {label} already exists; merge instead"
            )));
        }
        let entity_motif: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM entity WHERE normalized_name = ?1 AND kind = 'motif'",
                [entity_name_key],
                |row| row.get(0),
            )
            .optional()?;
        if entity_motif.is_some() {
            return Err(invalid(format!(
                "{label} is already accepted as an entity of kind motif"
            )));
        }

        insert_motif_judgement(&tx, judgement)?;
        tx.execute(
            "INSERT INTO motif (motif_id, canonical_label, normalized_label, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![motif_text(branch_id), label, normalized_label, now_ms],
        )?;
        let candidate_id = match candidate {
            Some((id, _)) => {
                tx.execute(
                    "UPDATE motif_candidate
                     SET review_state = 'accepted', motif_id = ?1
                     WHERE candidate_id = ?2",
                    params![motif_text(branch_id), id],
                )?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO motif_candidate
                         (label, normalized_label, entity_name_key, basis_json,
                          document_count, occurrence_total, review_state, motif_id,
                          created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'accepted', ?7, ?8)",
                    params![
                        label,
                        normalized_label,
                        entity_name_key,
                        MotifBasis::default().to_json(),
                        documents.len() as i64,
                        moved.len() as i64,
                        motif_text(branch_id),
                        now_ms,
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM motif_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate_id],
                |row| row.get(0),
            )
            .optional()?;
        let candidate_judgement = MotifCandidateJudgement::new(
            candidate_judgement_id,
            MotifCandidateId::from_stored(candidate_id)
                .ok_or_else(|| corrupt("a split candidate id is not positive"))?,
            CandidateDecision::Accept,
            Some(label.to_string()),
            Some(branch_id),
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO motif_candidate_judgement
                 (judgement_id, candidate_id, decision, label, motif_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, 'accept', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                judgement_text(candidate_judgement.id()),
                candidate_id,
                label,
                motif_text(branch_id),
                candidate_judgement.decided_by(),
                candidate_judgement.reason(),
                candidate_judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        insert_motif_link(&tx, link)?;
        for occurrence in &moved {
            tx.execute(
                "UPDATE motif_occurrence_assignment
                 SET superseded_by_judgement = ?2
                 WHERE occurrence_id = ?1 AND superseded_by_judgement IS NULL",
                params![occurrence.as_stored(), judgement_text(judgement.id())],
            )?;
            tx.execute(
                "INSERT INTO motif_occurrence_assignment
                     (occurrence_id, motif_id, judgement_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    occurrence.as_stored(),
                    motif_text(branch_id),
                    judgement_text(judgement.id()),
                    now_ms,
                ],
            )?;
        }
        tx.commit()?;
        Ok(branch)
    }
}
