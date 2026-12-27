//! Continuity judgement persistence (DEC-001, DEC-019).
//!
//! A hypothesis is proposed by identity matching and decided only by a
//! recorded human judgement: accepting links the two document ids without
//! merging them, rejecting is remembered so the hypothesis does not
//! resurface (I8, I10). Judgements are append-only — changing a decision
//! inserts a new judgement superseding the old, in the same transaction that
//! updates the hypothesis's current review state. This module contains no
//! DELETE.

use nie_domain::{
    ContinuityDecision, ContinuityHypothesis, ContinuityJudgement, DocumentId, DocumentLifecycle,
    HypothesisId, JudgementId, ReviewState, SourceRootId, VaultPath,
};
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use crate::error::StoreError;
use crate::store::{
    basis_from, corrupt, doc_from, doc_text, kind_from, path_from, rank_from, review_from,
    review_text, Store,
};

/// One end of a hypothesis, with enough context to judge it: where the
/// document sits (or sat), and whether it is live or tombstoned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HypothesisDocument {
    /// The document's identity.
    pub document_id: DocumentId,
    /// The vault it belongs to.
    pub source_root_id: SourceRootId,
    /// Its last known path.
    pub path: VaultPath,
    /// Live or tombstoned.
    pub lifecycle: DocumentLifecycle,
}

/// A stored continuity hypothesis with the context a human needs to judge
/// it: both documents, the kind, basis, rank and rule that proposed it, its
/// current review state, and its judgement history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HypothesisRecord {
    /// Its stored identity.
    pub id: HypothesisId,
    /// The scan that proposed it.
    pub scan_id: i64,
    /// When it was proposed (Unix ms).
    pub created_at_ms: i64,
    /// The hypothesis itself, with its current review state.
    pub hypothesis: ContinuityHypothesis,
    /// The earlier document.
    pub from: HypothesisDocument,
    /// The later document.
    pub to: HypothesisDocument,
    /// Every judgement on it, oldest first. The last one is the current
    /// decision; earlier ones are superseded history.
    pub judgements: Vec<ContinuityJudgement>,
}

fn judgement_from(text: &str) -> Result<JudgementId, StoreError> {
    Uuid::parse_str(text)
        .map(JudgementId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a judgement id")))
}

fn root_from(text: &str) -> Result<SourceRootId, StoreError> {
    Uuid::parse_str(text)
        .map(SourceRootId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a source root id")))
}

fn lifecycle_from(text: &str) -> Result<DocumentLifecycle, StoreError> {
    match text {
        "live" => Ok(DocumentLifecycle::Live),
        "tombstoned" => Ok(DocumentLifecycle::Tombstoned),
        other => Err(corrupt(format!("unknown document state `{other}`"))),
    }
}

impl Store {
    /// Hypotheses with judging context, oldest first. `root` keeps one
    /// vault's hypotheses; `state` keeps one review state (`Unreviewed` is
    /// the pending queue).
    pub fn hypothesis_records(
        &self,
        root: Option<SourceRootId>,
        state: Option<ReviewState>,
    ) -> Result<Vec<HypothesisRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT h.hypothesis_id, h.scan_id, h.created_at, h.kind, h.basis_json,
                    h.rank, h.review_state, h.rule,
                    f.document_id, f.source_root_id, f.current_path, f.state,
                    t.document_id, t.source_root_id, t.current_path, t.state
             FROM continuity_hypothesis h
             JOIN document f ON f.document_id = h.from_document_id
             JOIN document t ON t.document_id = h.to_document_id
             WHERE (?1 IS NULL OR f.source_root_id = ?1)
               AND (?2 IS NULL OR h.review_state = ?2)
             ORDER BY h.hypothesis_id",
        )?;
        let rows = statement.query_map(
            params![
                root.map(|id| id.as_uuid().to_string()),
                state.map(review_text)
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, String>(12)?,
                    row.get::<_, String>(13)?,
                    row.get::<_, String>(14)?,
                    row.get::<_, String>(15)?,
                ))
            },
        )?;
        let mut records = Vec::new();
        for row in rows {
            let (
                id,
                scan_id,
                created_at_ms,
                kind,
                basis,
                rank,
                review,
                rule,
                from_id,
                from_root,
                from_path,
                from_state,
                to_id,
                to_root,
                to_path,
                to_state,
            ) = row?;
            let id = HypothesisId::from_stored(id)
                .ok_or_else(|| corrupt(format!("`{id}` is not a hypothesis id")))?;
            let from = HypothesisDocument {
                document_id: doc_from(&from_id)?,
                source_root_id: root_from(&from_root)?,
                path: path_from(&from_path)?,
                lifecycle: lifecycle_from(&from_state)?,
            };
            let to = HypothesisDocument {
                document_id: doc_from(&to_id)?,
                source_root_id: root_from(&to_root)?,
                path: path_from(&to_path)?,
                lifecycle: lifecycle_from(&to_state)?,
            };
            let hypothesis = ContinuityHypothesis::new(
                from.document_id,
                to.document_id,
                kind_from(&kind)?,
                basis_from(&basis)?,
                rank_from(&rank)?,
                rule,
            )
            .map_err(|e| corrupt(format!("stored hypothesis is invalid: {e}")))?
            .with_review_state(review_from(&review)?);
            records.push(HypothesisRecord {
                id,
                scan_id,
                created_at_ms,
                hypothesis,
                from,
                to,
                judgements: self.continuity_judgements(id)?,
            });
        }
        Ok(records)
    }

    /// Every judgement on one hypothesis, oldest first.
    pub fn continuity_judgements(
        &self,
        hypothesis: HypothesisId,
    ) -> Result<Vec<ContinuityJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, decision, decided_by, reason,
                    supersedes_judgement_id, created_at
             FROM continuity_judgement
             WHERE hypothesis_id = ?1 ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([hypothesis.as_stored()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut judgements = Vec::new();
        for row in rows {
            let (id, decision, decided_by, reason, supersedes, created_at_ms) = row?;
            let decision = ContinuityDecision::parse(&decision)
                .ok_or_else(|| corrupt(format!("unknown continuity decision `{decision}`")))?;
            judgements.push(
                ContinuityJudgement::new(
                    judgement_from(&id)?,
                    hypothesis,
                    decision,
                    decided_by,
                    reason,
                    supersedes.as_deref().map(judgement_from).transpose()?,
                    created_at_ms,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// Record a human judgement on a hypothesis and move it to the decided
    /// review state, in one transaction. The judgement's `supersedes` is
    /// computed here from the stored history, so a changed decision always
    /// names the judgement it replaced; recording the decision the
    /// hypothesis is already in is refused. Returns the stored judgement.
    pub fn judge_hypothesis(
        &mut self,
        judgement_id: JudgementId,
        hypothesis: HypothesisId,
        decision: ContinuityDecision,
        decided_by: &str,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<ContinuityJudgement, StoreError> {
        let tx = self.connection.transaction()?;
        let current: Option<String> = tx
            .query_row(
                "SELECT review_state FROM continuity_hypothesis WHERE hypothesis_id = ?1",
                [hypothesis.as_stored()],
                |row| row.get(0),
            )
            .optional()?;
        let current = match current {
            Some(text) => review_from(&text)?,
            None => return Err(StoreError::UnknownHypothesis(hypothesis)),
        };
        if current == decision.review_state() {
            return Err(StoreError::InvalidContinuityOperation(format!(
                "hypothesis {hypothesis} is already {}",
                current.as_str()
            )));
        }
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM continuity_judgement
                 WHERE hypothesis_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [hypothesis.as_stored()],
                |row| row.get(0),
            )
            .optional()?;
        let judgement = ContinuityJudgement::new(
            judgement_id,
            hypothesis,
            decision,
            decided_by,
            reason,
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| StoreError::InvalidContinuityOperation(e.to_string()))?;
        tx.execute(
            "INSERT INTO continuity_judgement
                 (judgement_id, hypothesis_id, decision, decided_by, reason,
                  supersedes_judgement_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                judgement.id().as_uuid().to_string(),
                hypothesis.as_stored(),
                decision.as_str(),
                judgement.decided_by(),
                judgement.reason(),
                judgement.supersedes().map(|id| id.as_uuid().to_string()),
                now_ms,
            ],
        )?;
        tx.execute(
            "UPDATE continuity_hypothesis SET review_state = ?1 WHERE hypothesis_id = ?2",
            params![review_text(decision.review_state()), hypothesis.as_stored()],
        )?;
        tx.commit()?;
        Ok(judgement)
    }

    /// Accepted continuity links touching a document, oldest first: the
    /// neighbours a human judgement linked it to. The ids stay distinct —
    /// a link is a record, never a merge (I8, I10).
    pub fn continuity_links(
        &self,
        document: DocumentId,
    ) -> Result<Vec<HypothesisRecord>, StoreError> {
        Ok(self
            .hypothesis_records(None, Some(ReviewState::Accepted))?
            .into_iter()
            .filter(|record| {
                record.hypothesis.from() == document || record.hypothesis.to() == document
            })
            .collect())
    }

    /// Whether a document id is known at all (for naming unknown documents
    /// in link queries).
    pub fn document_exists(&self, document: DocumentId) -> Result<bool, StoreError> {
        let found: Option<i64> = self
            .connection
            .query_row(
                "SELECT 1 FROM document WHERE document_id = ?1",
                [doc_text(document)],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }
}
