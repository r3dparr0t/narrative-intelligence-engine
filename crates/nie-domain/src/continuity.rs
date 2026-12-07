use crate::{DocumentId, RevisionId};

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
    /// A configured similarity measure found the contents alike.
    PartialContentSimilarity,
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
        let has_similarity = basis.contains(&ContinuityBasis::PartialContentSimilarity);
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
