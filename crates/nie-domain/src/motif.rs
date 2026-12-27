//! Motif candidates (DEC-024, DATA_MODEL §6).
//!
//! A motif is recurrence: a phrase, image or pattern that comes back
//! across documents. Recurrence statistics, a frontmatter key, or a
//! model only ever *propose* one, carrying exact occurrence evidence,
//! and a recorded human judgement accepts. Whether a repeated phrase
//! is a motif or merely the author's craft habit is the author's call,
//! never the statistic's. Nothing here is ever deleted; a rejected
//! label stays rejected and does not resurface.

use crate::{CandidateDecision, EntityError, JudgementId, MotifCandidateId, MotifId, MotifLinkId};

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

/// What kind of motif link joins two accepted motifs (DEC-029), the
/// motif twin of `EntityLinkKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotifLinkKind {
    /// The two motifs are one pattern under two labels. Both ids,
    /// labels and evidence survive; reading (search filtering,
    /// DEC-027) treats the merged group as one.
    Merge,
    /// `motif_b` split off `motif_a`, which kept the original
    /// identity; selected occurrences moved to the fresh record.
    Split,
}

impl MotifLinkKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            MotifLinkKind::Merge => "merge",
            MotifLinkKind::Split => "split",
        }
    }

    /// Inverse of [`MotifLinkKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "merge" => Some(MotifLinkKind::Merge),
            "split" => Some(MotifLinkKind::Split),
            _ => None,
        }
    }
}

/// A merge or split link between two accepted motifs, created by one
/// judgement. Unmerging supersedes the link; it never rewrites
/// occurrences or evidence (DEC-029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifLink {
    id: MotifLinkId,
    motif_a: MotifId,
    motif_b: MotifId,
    kind: MotifLinkKind,
    judgement_id: JudgementId,
    superseded_by_judgement: Option<JudgementId>,
    created_at_ms: i64,
}

impl MotifLink {
    /// A current link created by `judgement_id`.
    pub fn new(
        id: MotifLinkId,
        motif_a: MotifId,
        motif_b: MotifId,
        kind: MotifLinkKind,
        judgement_id: JudgementId,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        if motif_a == motif_b {
            return Err(EntityError::SameRecord);
        }
        Ok(Self {
            id,
            motif_a,
            motif_b,
            kind,
            judgement_id,
            superseded_by_judgement: None,
            created_at_ms: now_ms,
        })
    }

    /// Rebuild a stored link.
    pub fn from_stored(
        id: MotifLinkId,
        motif_a: MotifId,
        motif_b: MotifId,
        kind: MotifLinkKind,
        judgement_id: JudgementId,
        superseded_by_judgement: Option<JudgementId>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id,
            motif_a,
            motif_b,
            kind,
            judgement_id,
            superseded_by_judgement,
            created_at_ms,
        }
    }

    /// The link's identity.
    pub fn id(&self) -> MotifLinkId {
        self.id
    }
    /// First motif (for a split: the branch that kept the original identity).
    pub fn motif_a(&self) -> MotifId {
        self.motif_a
    }
    /// Second motif (for a split: the fresh identity).
    pub fn motif_b(&self) -> MotifId {
        self.motif_b
    }
    /// Merge or split.
    pub fn kind(&self) -> MotifLinkKind {
        self.kind
    }
    /// The judgement that created it.
    pub fn judgement_id(&self) -> JudgementId {
        self.judgement_id
    }
    /// The judgement that superseded it (an unmerge), when there is one.
    pub fn superseded_by_judgement(&self) -> Option<JudgementId> {
        self.superseded_by_judgement
    }
    /// Whether a later judgement superseded this link.
    pub fn is_superseded(&self) -> bool {
        self.superseded_by_judgement.is_some()
    }
    /// When it was created (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}

/// What kind of motif decision a merge/split judgement records
/// (DEC-029).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotifJudgementKind {
    /// Two motifs were merged (linked).
    Merge,
    /// A merge link was superseded.
    Unmerge,
    /// Selected occurrences moved onto a fresh motif.
    Split,
}

impl MotifJudgementKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            MotifJudgementKind::Merge => "merge",
            MotifJudgementKind::Unmerge => "unmerge",
            MotifJudgementKind::Split => "split",
        }
    }

    /// Inverse of [`MotifJudgementKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "merge" => Some(MotifJudgementKind::Merge),
            "unmerge" => Some(MotifJudgementKind::Unmerge),
            "split" => Some(MotifJudgementKind::Split),
            _ => None,
        }
    }
}

/// One recorded human merge/unmerge/split decision about accepted
/// motifs (DEC-029): who decided, when, and why. Beside
/// [`MotifCandidateJudgement`] in shape; candidate acceptance stays
/// that record's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifJudgement {
    id: JudgementId,
    kind: MotifJudgementKind,
    decided_by: String,
    reason: Option<String>,
    created_at_ms: i64,
}

impl MotifJudgement {
    /// Record a decision. The human must be named.
    pub fn new(
        id: JudgementId,
        kind: MotifJudgementKind,
        decided_by: impl Into<String>,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(EntityError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            kind,
            decided_by,
            reason,
            created_at_ms: now_ms,
        })
    }

    /// The judgement's identity.
    pub fn id(&self) -> JudgementId {
        self.id
    }
    /// What was decided.
    pub fn kind(&self) -> MotifJudgementKind {
        self.kind
    }
    /// Who decided.
    pub fn decided_by(&self) -> &str {
        &self.decided_by
    }
    /// Why, when the human said.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}
