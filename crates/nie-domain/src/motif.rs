//! Motif candidates (DEC-024, DATA_MODEL §6).
//!
//! A motif is recurrence: a phrase, image or pattern that comes back
//! across documents. Recurrence statistics, a frontmatter key, or a
//! model only ever *propose* one, carrying exact occurrence evidence,
//! and a recorded human judgement accepts. Whether a repeated phrase
//! is a motif or merely the author's craft habit is the author's call,
//! never the statistic's. Nothing here is ever deleted; a rejected
//! label stays rejected and does not resurface.

use crate::{CandidateDecision, EntityError, JudgementId, MotifCandidateId, MotifId};

/// An accepted motif: created only by a recorded human judgement on a
/// candidate. The label is the name the author accepted, possibly
/// edited from the proposed surface form; the identity does not move
/// with the label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Motif {
    id: MotifId,
    label: String,
}

impl Motif {
    /// A motif as accepted. The label must be readable.
    pub fn new(id: MotifId, label: impl Into<String>) -> Result<Self, EntityError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(EntityError::EmptyName);
        }
        Ok(Self { id, label })
    }

    /// The stable identity.
    pub fn id(&self) -> MotifId {
        self.id
    }
    /// The accepted label.
    pub fn label(&self) -> &str {
        &self.label
    }
}

/// One recorded human decision about a motif candidate: who, when, why,
/// the label accepted (possibly edited), the motif it created, and the
/// judgement it superseded when the decision changed (DEC-019 pattern).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifCandidateJudgement {
    id: JudgementId,
    candidate_id: MotifCandidateId,
    decision: CandidateDecision,
    label: Option<String>,
    motif_id: Option<MotifId>,
    decided_by: String,
    reason: Option<String>,
    supersedes: Option<JudgementId>,
    created_at_ms: i64,
}

impl MotifCandidateJudgement {
    /// Record a decision. The human must be named.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: JudgementId,
        candidate_id: MotifCandidateId,
        decision: CandidateDecision,
        label: Option<String>,
        motif_id: Option<MotifId>,
        decided_by: impl Into<String>,
        reason: Option<String>,
        supersedes: Option<JudgementId>,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(EntityError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            candidate_id,
            decision,
            label,
            motif_id,
            decided_by,
            reason,
            supersedes,
            created_at_ms: now_ms,
        })
    }

    /// The judgement's identity.
    pub fn id(&self) -> JudgementId {
        self.id
    }
    /// The candidate it decided.
    pub fn candidate_id(&self) -> MotifCandidateId {
        self.candidate_id
    }
    /// Accept or reject.
    pub fn decision(&self) -> CandidateDecision {
        self.decision
    }
    /// The label accepted, when accepted.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }
    /// The motif acceptance created.
    pub fn motif_id(&self) -> Option<MotifId> {
        self.motif_id
    }
    /// Who decided.
    pub fn decided_by(&self) -> &str {
        &self.decided_by
    }
    /// Why, when the human said.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    /// The judgement this one superseded, when the decision changed.
    pub fn supersedes(&self) -> Option<JudgementId> {
        self.supersedes
    }
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}
