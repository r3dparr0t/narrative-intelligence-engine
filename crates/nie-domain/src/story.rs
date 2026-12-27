//! Story identity, membership, links and judgement (DEC-006).
//!
//! A story is a first-class identity, not a folder or a file. Content attaches
//! through memberships; one document or block may belong to several stories at
//! once, in different registered roles. Only a recorded human judgement creates
//! a story, a membership, a merge or a split: candidates (hypotheses from any
//! discovery pipeline) never write these records directly. Merge links two
//! identities without destroying either; split keeps the original identity on
//! the primary branch. Nothing here is ever deleted — records are superseded.

use crate::{BlockId, DocumentId, JudgementId, MembershipId, ReviewState, StoryId, StoryLinkId};

/// Why a story record could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoryError {
    /// A story needs a label a human can read.
    #[error("a story label must not be empty")]
    EmptyLabel,
    /// A judgement needs a named human; an anonymous decision is not a judgement.
    #[error("a judgement must name who decided")]
    AnonymousJudgement,
    /// A link needs two different stories.
    #[error("a story link needs two different stories")]
    SameStory,
}

/// The registered membership roles (DEC-006 §2). The set may grow by decision;
/// it is never free text (ST2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MembershipRole {
    /// Main narrative of the story this membership belongs to.
    Primary,
    /// Narrative frame that contains another story.
    Frame,
    /// A story told inside the frame of another.
    Embedded,
    /// A narrative running alongside, not subordinate to, another.
    Parallel,
    /// A quotation or excerpt of another story, present for reference.
    Excerpt,
}

impl MembershipRole {
    /// Every registered role, in registry order.
    pub const ALL: [MembershipRole; 5] = [
        MembershipRole::Primary,
        MembershipRole::Frame,
        MembershipRole::Embedded,
        MembershipRole::Parallel,
        MembershipRole::Excerpt,
    ];

    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            MembershipRole::Primary => "primary",
            MembershipRole::Frame => "frame",
            MembershipRole::Embedded => "embedded",
            MembershipRole::Parallel => "parallel",
            MembershipRole::Excerpt => "excerpt",
        }
    }

    /// Inverse of [`MembershipRole::as_str`]; anything unregistered is refused.
    pub fn parse(text: &str) -> Option<Self> {
        MembershipRole::ALL
            .into_iter()
            .find(|role| role.as_str() == text)
    }
}

/// What a membership attaches to a story: a whole document, or one parsed block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MembershipTarget {
    /// The whole document is a member.
    Document(DocumentId),
    /// One parsed block is a member.
    Block(BlockId),
}

/// A story: pure identity plus a mutable label. It does not own content;
/// content attaches through [`StoryMembership`] (DEC-006 §1, §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Story {
    id: StoryId,
    label: String,
    description: Option<String>,
    review_state: ReviewState,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Story {
    /// A story created by a human judgement, so it starts `Accepted`.
    pub fn new(
        id: StoryId,
        label: impl Into<String>,
        description: Option<String>,
        now_ms: i64,
    ) -> Result<Self, StoryError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(StoryError::EmptyLabel);
        }
        Ok(Self {
            id,
            label,
            description,
            review_state: ReviewState::Accepted,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        })
    }

    /// Rebuild a stored story.
    pub fn from_stored(
        id: StoryId,
        label: String,
        description: Option<String>,
        review_state: ReviewState,
        created_at_ms: i64,
        updated_at_ms: i64,
    ) -> Self {
        Self {
            id,
            label,
            description,
            review_state,
            created_at_ms,
            updated_at_ms,
        }
    }

    /// Change the display label. Identity does not move (ST1).
    pub fn rename(&mut self, label: impl Into<String>, now_ms: i64) -> Result<(), StoryError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(StoryError::EmptyLabel);
        }
        self.label = label;
        self.updated_at_ms = now_ms;
        Ok(())
    }

    /// The stable identity.
    pub fn id(&self) -> StoryId {
        self.id
    }
    /// The mutable display label.
    pub fn label(&self) -> &str {
        &self.label
    }
    /// Optional description.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
    /// Review state.
    pub fn review_state(&self) -> ReviewState {
        self.review_state
    }
    /// When the story was created (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
    /// When the story last changed (Unix ms).
    pub fn updated_at_ms(&self) -> i64 {
        self.updated_at_ms
    }
}

/// What kind of story decision a judgement records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JudgementKind {
    /// A story was created.
    CreateStory,
    /// A story's label was changed.
    RenameStory,
    /// A membership was added directly by a human.
    AddMembership,
    /// A candidate was accepted, creating its story and membership.
    AcceptCandidate,
    /// Two stories were merged (linked).
    Merge,
    /// A merge link was superseded.
    Unmerge,
    /// One story was split into two.
    Split,
    /// A document-level membership was refined into block-level ones.
    RefineMembership,
}

impl JudgementKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            JudgementKind::CreateStory => "create_story",
            JudgementKind::RenameStory => "rename_story",
            JudgementKind::AddMembership => "add_membership",
            JudgementKind::AcceptCandidate => "accept_candidate",
            JudgementKind::Merge => "merge",
            JudgementKind::Unmerge => "unmerge",
            JudgementKind::Split => "split",
            JudgementKind::RefineMembership => "refine_membership",
        }
    }

    /// Inverse of [`JudgementKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "create_story" => JudgementKind::CreateStory,
            "rename_story" => JudgementKind::RenameStory,
            "add_membership" => JudgementKind::AddMembership,
            "accept_candidate" => JudgementKind::AcceptCandidate,
            "merge" => JudgementKind::Merge,
            "unmerge" => JudgementKind::Unmerge,
            "split" => JudgementKind::Split,
            "refine_membership" => JudgementKind::RefineMembership,
            _ => return None,
        })
    }
}

/// A recorded human decision about stories (DEC-006 §4): who decided, when,
/// why, and — when a candidate was accepted — which candidate. This is the
/// minimal judgement record the candidate gate needs; the full hypothesis
/// judgement system (continuity, boundaries) is a later step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryJudgement {
    id: JudgementId,
    kind: JudgementKind,
    decided_by: String,
    reason: Option<String>,
    candidate_ref: Option<String>,
    created_at_ms: i64,
}

impl StoryJudgement {
    /// Record a decision. The human must be named.
    pub fn new(
        id: JudgementId,
        kind: JudgementKind,
        decided_by: impl Into<String>,
        reason: Option<String>,
        candidate_ref: Option<String>,
        now_ms: i64,
    ) -> Result<Self, StoryError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(StoryError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            kind,
            decided_by,
            reason,
            candidate_ref,
            created_at_ms: now_ms,
        })
    }

    /// The judgement's identity.
    pub fn id(&self) -> JudgementId {
        self.id
    }
    /// What was decided.
    pub fn kind(&self) -> JudgementKind {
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
    /// The candidate this judgement accepted, when there was one.
    pub fn candidate_ref(&self) -> Option<&str> {
        self.candidate_ref.as_deref()
    }
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}

/// One document or block belonging to one story in one role, created by one
/// judgement. Superseded memberships stay queryable; they are never deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryMembership {
    id: MembershipId,
    story_id: StoryId,
    target: MembershipTarget,
    role: MembershipRole,
    judgement_id: JudgementId,
    superseded_by: Option<MembershipId>,
    superseded_by_judgement: Option<JudgementId>,
    created_at_ms: i64,
}

impl StoryMembership {
    /// A current membership created by `judgement_id`.
    pub fn new(
        id: MembershipId,
        story_id: StoryId,
        target: MembershipTarget,
        role: MembershipRole,
        judgement_id: JudgementId,
        now_ms: i64,
    ) -> Self {
        Self {
            id,
            story_id,
            target,
            role,
            judgement_id,
            superseded_by: None,
            superseded_by_judgement: None,
            created_at_ms: now_ms,
        }
    }

    /// Rebuild a stored membership, supersession included.
    #[allow(clippy::too_many_arguments)]
    pub fn from_stored(
        id: MembershipId,
        story_id: StoryId,
        target: MembershipTarget,
        role: MembershipRole,
        judgement_id: JudgementId,
        superseded_by: Option<MembershipId>,
        superseded_by_judgement: Option<JudgementId>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id,
            story_id,
            target,
            role,
            judgement_id,
            superseded_by,
            superseded_by_judgement,
            created_at_ms,
        }
    }

    /// The membership's identity.
    pub fn id(&self) -> MembershipId {
        self.id
    }
    /// The story it belongs to.
    pub fn story_id(&self) -> StoryId {
        self.story_id
    }
    /// The document or block that is a member.
    pub fn target(&self) -> MembershipTarget {
        self.target
    }
    /// Its registered role.
    pub fn role(&self) -> MembershipRole {
        self.role
    }
    /// The judgement that created it.
    pub fn judgement_id(&self) -> JudgementId {
        self.judgement_id
    }
    /// The membership that replaced it, when one did (split, refinement).
    pub fn superseded_by(&self) -> Option<MembershipId> {
        self.superseded_by
    }
    /// The judgement that superseded it, when it was superseded.
    pub fn superseded_by_judgement(&self) -> Option<JudgementId> {
        self.superseded_by_judgement
    }
    /// Whether a later judgement superseded this membership.
    pub fn is_superseded(&self) -> bool {
        self.superseded_by_judgement.is_some() || self.superseded_by.is_some()
    }
    /// When it was created (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}

/// How two stories are linked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoryLinkKind {
    /// The two stories are one narrative (DEC-006 §5). Both ids survive.
    Merge,
    /// `story_b` split off `story_a`, which kept the original identity (§6).
    Split,
}

impl StoryLinkKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            StoryLinkKind::Merge => "merge",
            StoryLinkKind::Split => "split",
        }
    }

    /// Inverse of [`StoryLinkKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "merge" => Some(StoryLinkKind::Merge),
            "split" => Some(StoryLinkKind::Split),
            _ => None,
        }
    }
}

/// A merge or split link between two stories, created by one judgement.
/// Unmerging supersedes the link; it never rewrites memberships or evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryLink {
    id: StoryLinkId,
    story_a: StoryId,
    story_b: StoryId,
    kind: StoryLinkKind,
    judgement_id: JudgementId,
    superseded_by_judgement: Option<JudgementId>,
    created_at_ms: i64,
}

impl StoryLink {
    /// A current link created by `judgement_id`.
    pub fn new(
        id: StoryLinkId,
        story_a: StoryId,
        story_b: StoryId,
        kind: StoryLinkKind,
        judgement_id: JudgementId,
        now_ms: i64,
    ) -> Result<Self, StoryError> {
        if story_a == story_b {
            return Err(StoryError::SameStory);
        }
        Ok(Self {
            id,
            story_a,
            story_b,
            kind,
            judgement_id,
            superseded_by_judgement: None,
            created_at_ms: now_ms,
        })
    }

    /// Rebuild a stored link.
    pub fn from_stored(
        id: StoryLinkId,
        story_a: StoryId,
        story_b: StoryId,
        kind: StoryLinkKind,
        judgement_id: JudgementId,
        superseded_by_judgement: Option<JudgementId>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id,
            story_a,
            story_b,
            kind,
            judgement_id,
            superseded_by_judgement,
            created_at_ms,
        }
    }

    /// The link's identity.
    pub fn id(&self) -> StoryLinkId {
        self.id
    }
    /// First story (for a split: the branch that kept the original identity).
    pub fn story_a(&self) -> StoryId {
        self.story_a
    }
    /// Second story (for a split: the fresh identity).
    pub fn story_b(&self) -> StoryId {
        self.story_b
    }
    /// Merge or split.
    pub fn kind(&self) -> StoryLinkKind {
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
