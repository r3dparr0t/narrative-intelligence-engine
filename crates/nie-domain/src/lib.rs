//! # nie-domain
//!
//! The domain core of the Narrative Intelligence Engine.
//!
//! This crate owns the *source integrity* vocabulary defined in `SOURCE_CONTRACT.md`:
//!
//! * [`RawSource`] / [`DecodedSource`]: exact file bytes and their UTF-8 interpretation;
//! * [`Span`] in three coordinate spaces ([`RawSpan`], [`DecodedSpan`], [`DerivedSpan`]),
//!   which never convert implicitly;
//! * [`OffsetMap`]: the explicit, fallible mapping from a derived view back to the source,
//!   bound to the source it was built against;
//! * [`EvidenceFragments`]: the exact raw fragments that support a claim, plus a display hull;
//! * [`ContentHash`], [`DocumentId`], [`RevisionId`].
//!
//! It performs no I/O and depends on no other NIE crate (contract C1, C3).
//! Every constructor that can violate an invariant validates it; invalid values cannot be built.

#![forbid(unsafe_code)]

mod block;
mod continuity;
mod entity;
mod evidence;
mod hash;
mod ids;
mod motif;
mod offset_map;
mod source;
mod span;
mod status;
mod story;
mod vault_path;

pub use block::{
    Block, BlockKind, BlockTree, BlockTreeError, Diagnostic, DiagnosticKind, FrontmatterField,
    FrontmatterValue, ParsedDocument, UnparsedReason, WikiTarget,
};
pub use continuity::{
    ContinuityBasis, ContinuityDecision, ContinuityError, ContinuityHypothesis,
    ContinuityJudgement, ContinuityKind, ContinuityRank, ReviewState,
};
pub use entity::{
    CandidateDecision, Entity, EntityCandidateJudgement, EntityError, EntityJudgement,
    EntityJudgementKind, EntityKind, EntityLink, EntityLinkKind, ProposalSource, Relation,
    RelationCandidateJudgement, RelationJudgement, RelationJudgementKind, RelationLink,
    RelationLinkKind,
};
pub use evidence::{EvidenceError, EvidenceFragments};
pub use hash::{ContentHash, ContentHasher, HashAlgo};
pub use ids::{
    BlockId, DocumentId, EntityCandidateId, EntityId, EntityLinkId, HypothesisId, JudgementId,
    MembershipCandidateId, MembershipId, MentionId, MotifCandidateId, MotifId, MotifLinkId,
    OccurrenceId, RelationCandidateId, RelationEvidenceId, RelationId, RelationLinkId, RevisionId,
    SourceRootId, StoryId, StoryLinkId,
};
pub use motif::{
    Motif, MotifCandidateJudgement, MotifJudgement, MotifJudgementKind, MotifLink, MotifLinkKind,
};
pub use offset_map::{Fidelity, MappedSource, OffsetMap, OffsetMapError, SegmentSpec};
pub use source::{DecodeError, DecodeFailure, DecodedSource, RawSource};
pub use span::{Decoded, DecodedSpan, Derived, DerivedSpan, Raw, RawSpan, Space, Span, SpanError};
pub use status::{DocumentLifecycle, RevisionStatus};
pub use story::{
    JudgementKind, MembershipCandidateDecision, MembershipCandidateJudgement,
    MembershipCandidateSignal, MembershipRole, MembershipTarget, Story, StoryError, StoryJudgement,
    StoryLink, StoryLinkKind, StoryMembership,
};
pub use vault_path::{VaultPath, VaultPathError};
