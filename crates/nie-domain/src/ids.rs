use std::fmt;
use uuid::Uuid;

macro_rules! id_type {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(Uuid);

        impl $name {
            /// Wrap an existing UUID. Generation belongs to the layer that owns randomness
            /// (ingest or storage), not to the domain.
            pub fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// The underlying UUID.
            pub fn as_uuid(&self) -> Uuid {
                self.0
            }

            /// Parse the text form (the UUID), as the API receives it.
            pub fn parse(text: &str) -> Option<Self> {
                Uuid::parse_str(text).ok().map(Self)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

id_type!(
    /// Logical identity of a source file across its life (contract §5).
    /// Never changes once assigned; a path is not an identity.
    DocumentId
);
id_type!(
    /// Identity of one distinct byte content observed for a document. Immutable.
    RevisionId
);
id_type!(
    /// Identity of a configured source root (a vault folder). Paths are stored relative to
    /// it, so moving the folder on disk does not change any document's identity.
    SourceRootId
);
id_type!(
    /// Stable identity of a story (DEC-006). Assigned at creation, never changes;
    /// the label is a mutable display handle, not the identity.
    StoryId
);
id_type!(
    /// Identity of one story membership record. Superseded memberships keep theirs.
    MembershipId
);
id_type!(
    /// Identity of one story link (merge or split). Superseded links keep theirs.
    StoryLinkId
);
id_type!(
    /// Identity of one recorded human judgement about stories (DEC-006 §4).
    JudgementId
);
id_type!(
    /// Stable identity of an accepted entity (DEC-023). Assigned when a human
    /// accepts a candidate; the label is a display handle, not the identity.
    EntityId
);
id_type!(
    /// Stable identity of an accepted relation (DEC-023).
    RelationId
);
id_type!(
    /// Identity of one entity merge/split link (DEC-029). Superseded links keep theirs.
    EntityLinkId
);
id_type!(
    /// Identity of one motif merge/split link (DEC-029). Superseded links keep theirs.
    MotifLinkId
);
id_type!(
    /// Identity of one relation merge/split link (DEC-032). Superseded links keep theirs.
    RelationLinkId
);

/// Identity of one stored parsed block. Blocks are identified by the parse that
/// produced them: re-parsing a revision creates new blocks with new ids, and a
/// membership pointing at an old block keeps pointing at that exact parse's block
/// (evidence is never silently re-pointed). Storage owns the numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(i64);

impl BlockId {
    /// Wrap a stored block number; block numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored block number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identity of one stored continuity hypothesis. Storage owns the numbering,
/// like [`BlockId`]: a hypothesis is proposed by a scan commit, not minted by
/// the domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HypothesisId(i64);

impl HypothesisId {
    /// Wrap a stored hypothesis number; hypothesis numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored hypothesis number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for HypothesisId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identity of one stored story-membership candidate. Storage owns the
/// numbering, like [`HypothesisId`]: a candidate is proposed by generation,
/// not minted by the domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MembershipCandidateId(i64);

impl MembershipCandidateId {
    /// Wrap a stored candidate number; candidate numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored candidate number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for MembershipCandidateId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identity of one stored entity candidate. Storage owns the numbering,
/// like [`MembershipCandidateId`]: a candidate is proposed by extraction,
/// not minted by the domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityCandidateId(i64);

impl EntityCandidateId {
    /// Wrap a stored candidate number; candidate numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored candidate number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for EntityCandidateId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identity of one stored relation candidate. Storage owns the numbering,
/// like [`EntityCandidateId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelationCandidateId(i64);

impl RelationCandidateId {
    /// Wrap a stored candidate number; candidate numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored candidate number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for RelationCandidateId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

id_type!(
    /// Stable identity of an accepted motif (DEC-024). Assigned when a human
    /// accepts a candidate; the label is a display handle, not the identity.
    MotifId
);

/// Identity of one stored motif candidate. Storage owns the numbering,
/// like [`EntityCandidateId`]: a candidate is proposed by extraction,
/// not minted by the domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MotifCandidateId(i64);

impl MotifCandidateId {
    /// Wrap a stored candidate number; candidate numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored candidate number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for MotifCandidateId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identity of one stored entity mention (DEC-029): the evidence row a
/// split selection names. Storage owns the numbering, like
/// [`EntityCandidateId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MentionId(i64);

impl MentionId {
    /// Wrap a stored mention number; mention numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored mention number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for MentionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identity of one stored motif occurrence (DEC-029): the evidence row
/// a split selection names. Storage owns the numbering, like
/// [`MotifCandidateId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OccurrenceId(i64);

impl OccurrenceId {
    /// Wrap a stored occurrence number; occurrence numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored occurrence number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for OccurrenceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Identity of one stored relation-evidence row (DEC-032): the evidence
/// row a split selection names. Storage owns the numbering, like
/// [`MentionId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelationEvidenceId(i64);

impl RelationEvidenceId {
    /// Wrap a stored evidence number; evidence numbers start at 1.
    pub fn from_stored(number: i64) -> Option<Self> {
        (number >= 1).then_some(Self(number))
    }

    /// The stored evidence number.
    pub fn as_stored(self) -> i64 {
        self.0
    }
}

impl fmt::Display for RelationEvidenceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
