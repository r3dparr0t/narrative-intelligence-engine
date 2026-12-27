use crate::{DocumentId, HypothesisId, JudgementId, RevisionId};

/// What kind of continuity is hypothesized between an earlier and a later document
/// (DEC-001, DEC-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContinuityKind {
    /// Reserved for a human-asserted rename. Automatic identity matching never produces it:
    /// a unique-hash rename within one scan continues the same `DocumentId` instead.
    Rename,
    /// A document appeared that may be the returning tombstoned one.
    Revival,
    /// A path of a tombstoned document was reused, possibly by an unrelated note.
    PathReuse,
    /// A path and content changed together. Needs a configured similarity measure.
    MoveAndEdit,
}

/// One signal supporting a hypothesis. A hypothesis carries a *set* of them (DEC-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContinuityBasis {
    /// The new document sits at the earlier document's path.
    PathMatch,
    /// The new document's bytes equal this revision of the earlier document.
    HashMatchRevision(RevisionId),
    /// A configured similarity measure found the contents alike. The score
    /// is in permille (0..=1000; 0 means unrecorded, from before scores
    /// were kept), so the human judging the hypothesis sees how alike
    /// (DEC-020).
    PartialContentSimilarity(u16),
}

/// Triage rank. Not a truth value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContinuityRank {
    /// Weak signal, shown last.
    Low,
    /// Moderate signal.
    Medium,
    /// Strong signal.
    High,
}

/// Review lifecycle of a hypothesis (DATA_MODEL §4, the continuity subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewState {
    /// Not looked at yet.
    Unreviewed,
    /// A human accepted it; the two ids are linked, never merged.
    Accepted,
    /// A human rejected it; it must not resurface.
    Rejected,
    /// Parked for more evidence.
    NeedsMoreEvidence,
}

impl ReviewState {
    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewState::Unreviewed => "unreviewed",
            ReviewState::Accepted => "accepted",
            ReviewState::Rejected => "rejected",
            ReviewState::NeedsMoreEvidence => "needs_more_evidence",
        }
    }

    /// Inverse of [`ReviewState::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "unreviewed" => ReviewState::Unreviewed,
            "accepted" => ReviewState::Accepted,
            "rejected" => ReviewState::Rejected,
            "needs_more_evidence" => ReviewState::NeedsMoreEvidence,
            _ => return None,
        })
    }
}

impl ContinuityKind {
    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            ContinuityKind::Rename => "rename",
            ContinuityKind::Revival => "revival",
            ContinuityKind::PathReuse => "path_reuse",
            ContinuityKind::MoveAndEdit => "move_and_edit",
        }
    }

    /// Inverse of [`ContinuityKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "rename" => ContinuityKind::Rename,
            "revival" => ContinuityKind::Revival,
            "path_reuse" => ContinuityKind::PathReuse,
            "move_and_edit" => ContinuityKind::MoveAndEdit,
            _ => return None,
        })
    }
}

impl ContinuityRank {
    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            ContinuityRank::Low => "low",
            ContinuityRank::Medium => "medium",
            ContinuityRank::High => "high",
        }
    }

    /// Inverse of [`ContinuityRank::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "low" => ContinuityRank::Low,
            "medium" => ContinuityRank::Medium,
            "high" => ContinuityRank::High,
            _ => return None,
        })
    }
}

/// A human's decision on a continuity hypothesis (DEC-019). Accepting links
/// the two document ids without merging them; rejecting is remembered so the
/// hypothesis does not resurface (I8, I10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContinuityDecision {
    /// The later document continues the earlier one; the ids are linked.
    Accept,
    /// The later document does not continue the earlier one.
    Reject,
}

impl ContinuityDecision {
    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            ContinuityDecision::Accept => "accept",
            ContinuityDecision::Reject => "reject",
        }
    }

    /// Inverse of [`ContinuityDecision::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "accept" => ContinuityDecision::Accept,
            "reject" => ContinuityDecision::Reject,
            _ => return None,
        })
    }

    /// The review state this decision leaves the hypothesis in.
    pub fn review_state(self) -> ReviewState {
        match self {
            ContinuityDecision::Accept => ReviewState::Accepted,
            ContinuityDecision::Reject => ReviewState::Rejected,
        }
    }
}

/// One recorded human judgement on a continuity hypothesis: who decided,
/// when, why, and which earlier judgement it superseded when the human
/// changed their mind. Judgements are never edited or deleted; a changed
/// decision is a new judgement superseding the old (DEC-019). It sits beside
/// the story judgement record (DEC-018) with the same shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuityJudgement {
    id: JudgementId,
    hypothesis_id: HypothesisId,
    decision: ContinuityDecision,
    decided_by: String,
    reason: Option<String>,
    supersedes: Option<JudgementId>,
    created_at_ms: i64,
}

impl ContinuityJudgement {
    /// Record a decision. The human must be named; an anonymous decision is
    /// not a judgement.
    pub fn new(
        id: JudgementId,
        hypothesis_id: HypothesisId,
        decision: ContinuityDecision,
        decided_by: impl Into<String>,
        reason: Option<String>,
        supersedes: Option<JudgementId>,
        now_ms: i64,
    ) -> Result<Self, ContinuityError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(ContinuityError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            hypothesis_id,
            decision,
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
    /// The hypothesis it decided.
    pub fn hypothesis_id(&self) -> HypothesisId {
        self.hypothesis_id
    }
    /// Accept or reject.
    pub fn decision(&self) -> ContinuityDecision {
        self.decision
    }
    /// Who decided.
    pub fn decided_by(&self) -> &str {
        &self.decided_by
    }
    /// Why, when the human said.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    /// The earlier judgement this one superseded, when the decision changed.
    pub fn supersedes(&self) -> Option<JudgementId> {
        self.supersedes
    }
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}

/// A candidate link between an earlier and a later document. It never changes identity;
/// only a recorded human judgement links two `DocumentId`s (DEC-001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuityHypothesis {
    from: DocumentId,
    to: DocumentId,
    kind: ContinuityKind,
    basis: Vec<ContinuityBasis>,
    rank: ContinuityRank,
    review_state: ReviewState,
    rule: String,
}

/// Why a hypothesis could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContinuityError {
    /// A document cannot be continuous with itself.
    #[error("a hypothesis needs two different documents")]
    SameDocument,
    /// A hypothesis without a basis explains nothing.
    #[error("a hypothesis needs at least one basis signal")]
    EmptyBasis,
    /// The basis set does not fit the kind (see DEC-001 generation table).
    #[error("basis does not fit kind {0:?}")]
    BasisKindMismatch(ContinuityKind),
    /// A judgement needs a named human; an anonymous decision is not a judgement.
    #[error("a judgement must name who decided")]
    AnonymousJudgement,
    /// A similarity score outside 0..=1000 permille.
    #[error("similarity score {0} permille is outside 0..=1000")]
    SimilarityOutOfRange(u16),
}

impl ContinuityHypothesis {
    /// Build an `Unreviewed` hypothesis, validating the shape DEC-001 prescribes:
    /// `Revival` rests on a path match and/or a revision hash match; `PathReuse` on a path match
    /// alone; `MoveAndEdit` on content similarity; `Rename` on a revision hash match.
    pub fn new(
        from: DocumentId,
        to: DocumentId,
        kind: ContinuityKind,
        basis: Vec<ContinuityBasis>,
        rank: ContinuityRank,
        rule: impl Into<String>,
    ) -> Result<Self, ContinuityError> {
        if from == to {
            return Err(ContinuityError::SameDocument);
        }
        if basis.is_empty() {
            return Err(ContinuityError::EmptyBasis);
        }
        let has_path = basis.contains(&ContinuityBasis::PathMatch);
        let has_hash = basis
            .iter()
            .any(|b| matches!(b, ContinuityBasis::HashMatchRevision(_)));
        for signal in &basis {
            if let ContinuityBasis::PartialContentSimilarity(score) = signal {
                if *score > 1000 {
                    return Err(ContinuityError::SimilarityOutOfRange(*score));
                }
            }
        }
        let has_similarity = basis
            .iter()
            .any(|b| matches!(b, ContinuityBasis::PartialContentSimilarity(_)));
        let fits = match kind {
            ContinuityKind::Revival => (has_path || has_hash) && !has_similarity,
            ContinuityKind::PathReuse => has_path && !has_hash && !has_similarity,
            ContinuityKind::MoveAndEdit => has_similarity && !has_path,
            ContinuityKind::Rename => has_hash && !has_similarity,
        };
        if !fits {
            return Err(ContinuityError::BasisKindMismatch(kind));
        }
        Ok(Self {
            from,
            to,
            kind,
            basis,
            rank,
            review_state: ReviewState::Unreviewed,
            rule: rule.into(),
        })
    }

    /// The earlier document.
    pub fn from(&self) -> DocumentId {
        self.from
    }
    /// The later document.
    pub fn to(&self) -> DocumentId {
        self.to
    }
    /// The kind of continuity hypothesized.
    pub fn kind(&self) -> ContinuityKind {
        self.kind
    }
    /// The supporting signals.
    pub fn basis(&self) -> &[ContinuityBasis] {
        &self.basis
    }
    /// Triage rank.
    pub fn rank(&self) -> ContinuityRank {
        self.rank
    }
    /// Review state (always `Unreviewed` when freshly built).
    pub fn review_state(&self) -> ReviewState {
        self.review_state
    }
    /// Identifier of the matching rule that proposed it (provenance).
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// The same hypothesis in another review state. Used when reloading persisted
    /// hypotheses; a human judgement record accompanies any real change (DEC-001).
    pub fn with_review_state(mut self, review_state: ReviewState) -> Self {
        self.review_state = review_state;
        self
    }
}
