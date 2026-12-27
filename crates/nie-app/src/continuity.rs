//! Human judgement on continuity hypotheses (DEC-001, DEC-019).
//!
//! Identity matching proposes; only a recorded human judgement decides.
//! Accepting links the two document ids without merging them, rejecting is
//! remembered so the hypothesis does not resurface (I8, I10). Changing a
//! decision records a new judgement superseding the old; nothing is edited
//! or deleted.

use nie_domain::{
    ContinuityDecision, ContinuityJudgement, DocumentId, HypothesisId, ReviewState, SourceRootId,
};
use nie_storage::HypothesisRecord;

use crate::app::{App, AppError};
use crate::story::HumanJudgement;

impl App {
    /// Hypotheses of one vault with judging context, oldest first.
    /// `state` keeps one review state; `Unreviewed` is the pending queue.
    pub fn hypotheses(
        &self,
        vault: SourceRootId,
        state: Option<ReviewState>,
    ) -> Result<Vec<HypothesisRecord>, AppError> {
        Ok(self.store().hypothesis_records(Some(vault), state)?)
    }

    /// Accept a hypothesis by a recorded judgement: the two document ids are
    /// linked, never merged (I8, I10).
    pub fn accept_hypothesis(
        &mut self,
        hypothesis: HypothesisId,
        judgement: &HumanJudgement,
    ) -> Result<ContinuityJudgement, AppError> {
        self.judge(hypothesis, ContinuityDecision::Accept, judgement)
    }

    /// Reject a hypothesis by a recorded judgement: it does not resurface
    /// on later scans (I8, I10).
    pub fn reject_hypothesis(
        &mut self,
        hypothesis: HypothesisId,
        judgement: &HumanJudgement,
    ) -> Result<ContinuityJudgement, AppError> {
        self.judge(hypothesis, ContinuityDecision::Reject, judgement)
    }

    fn judge(
        &mut self,
        hypothesis: HypothesisId,
        decision: ContinuityDecision,
        judgement: &HumanJudgement,
    ) -> Result<ContinuityJudgement, AppError> {
        let id = self.ids().judgement_id();
        let now_ms = self.now_ms();
        Ok(self.store_mut().judge_hypothesis(
            id,
            hypothesis,
            decision,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?)
    }

    /// Every judgement on one hypothesis, oldest first.
    pub fn continuity_judgements(
        &self,
        hypothesis: HypothesisId,
    ) -> Result<Vec<ContinuityJudgement>, AppError> {
        Ok(self.store().continuity_judgements(hypothesis)?)
    }

    /// Accepted continuity links touching a document: its judged neighbours.
    pub fn continuity_links(
        &self,
        document: DocumentId,
    ) -> Result<Vec<HypothesisRecord>, AppError> {
        Ok(self.store().continuity_links(document)?)
    }
}
