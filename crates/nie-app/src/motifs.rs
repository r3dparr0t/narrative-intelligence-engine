//! Motif candidate review (DEC-024): the pending queue extraction
//! proposed, and the recorded human judgement that accepts or rejects
//! one. Extraction itself lives with entity extraction
//! ([`crate::entities`]): recurrence, frontmatter motif keys and the
//! model propose in the same author-triggered run.

use nie_domain::{CandidateDecision, Motif, MotifCandidateId, ReviewState};
use nie_storage::{MotifCandidateRecord, MotifRecord};

use crate::app::{App, AppError};
use crate::story::HumanJudgement;

impl App {
    /// Motif candidates with judging context, most distinctive first;
    /// `state` keeps one review state (`Unreviewed` is the pending
    /// queue).
    pub fn motif_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<MotifCandidateRecord>, AppError> {
        Ok(self.store().motif_candidates(state)?)
    }

    /// Accepted motifs with occurrence counts.
    pub fn motifs(&self) -> Result<Vec<MotifRecord>, AppError> {
        Ok(self.store().motifs()?)
    }

    /// Accept a motif candidate with a recorded judgement. `label`
    /// replaces the proposed label when the author edits it; `None`
    /// accepts the proposed label as-is. The resurface key does not
    /// move with the edit.
    pub fn accept_motif_candidate(
        &mut self,
        candidate: MotifCandidateId,
        label: Option<String>,
        judgement: &HumanJudgement,
    ) -> Result<Motif, AppError> {
        let label = match label {
            Some(label) => {
                let label = label.trim().to_string();
                if label.is_empty() {
                    return Err(nie_domain::EntityError::EmptyName.into());
                }
                Some(label)
            }
            None => None,
        };
        let judgement_id = self.ids().judgement_id();
        let motif_id = self.ids().motif_id();
        let now_ms = self.now_ms();
        let (_, motif) = self.store_mut().judge_motif_candidate(
            judgement_id,
            motif_id,
            candidate,
            CandidateDecision::Accept,
            label,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(motif.expect("acceptance creates the motif"))
    }

    /// Reject a motif candidate with a recorded judgement: the label
    /// does not resurface as a motif. The rejection is scoped to
    /// motifs; an entity of the same name is a separate judgement.
    pub fn reject_motif_candidate(
        &mut self,
        candidate: MotifCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let judgement_id = self.ids().judgement_id();
        let motif_id = self.ids().motif_id();
        let now_ms = self.now_ms();
        self.store_mut().judge_motif_candidate(
            judgement_id,
            motif_id,
            candidate,
            CandidateDecision::Reject,
            None,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(())
    }
}
