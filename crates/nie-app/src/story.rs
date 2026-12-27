//! Story operations (DEC-006, DEC-018).
//!
//! Every write takes a [`HumanJudgement`] — who decided, and why — and records
//! it with the change. There is deliberately no operation that turns a
//! candidate, a co-occurrence, or a search result into a story or membership
//! without one (ST4, ST5). Records are superseded, never deleted.

use nie_domain::{
    BlockId, DocumentId, JudgementKind, MembershipId, MembershipRole, MembershipTarget, Story,
    StoryError, StoryId, StoryJudgement, StoryLink, StoryLinkId, StoryLinkKind, StoryMembership,
};
use nie_storage::StoredBlock;

use crate::app::{App, AppError};

/// Who decided, and why. The minimal human judgement the gate requires:
/// a named human, an optional reason. Anonymous decisions are refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanJudgement {
    decided_by: String,
    reason: Option<String>,
}

impl HumanJudgement {
    /// A judgement by a named human, with an optional reason.
    pub fn new(decided_by: impl Into<String>, reason: Option<String>) -> Result<Self, StoryError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(StoryError::AnonymousJudgement);
        }
        Ok(Self { decided_by, reason })
    }

    /// Who decided.
    pub fn decided_by(&self) -> &str {
        &self.decided_by
    }

    /// Why, when the human said.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}

/// A hypothesis that a document or block belongs to a story with this label.
/// A candidate writes nothing; only [`App::accept_candidate`] with a recorded
/// judgement turns it into a story and a membership (ST5). Candidate
/// generation itself is a later step; this type is the gate's input shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryCandidate {
    label: String,
    target: MembershipTarget,
    role: MembershipRole,
    basis: String,
}

impl StoryCandidate {
    /// A candidate with its proposed label, target, role and basis.
    pub fn new(
        label: impl Into<String>,
        target: MembershipTarget,
        role: MembershipRole,
        basis: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            target,
            role,
            basis: basis.into(),
        }
    }

    /// The proposed story label.
    pub fn label(&self) -> &str {
        &self.label
    }
    /// The proposed member.
    pub fn target(&self) -> MembershipTarget {
        self.target
    }
    /// The proposed role.
    pub fn role(&self) -> MembershipRole {
        self.role
    }
    /// What suggested this candidate.
    pub fn basis(&self) -> &str {
        &self.basis
    }
}

/// A story with its current memberships and the stories it is merged with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryView {
    /// The story itself.
    pub story: Story,
    /// Current (not superseded) memberships.
    pub memberships: Vec<StoryMembership>,
    /// Stories joined to this one by a current merge link.
    pub merged_with: Vec<StoryId>,
}

impl App {
    fn judgement(
        &mut self,
        kind: JudgementKind,
        judgement: &HumanJudgement,
        candidate_ref: Option<String>,
    ) -> Result<StoryJudgement, AppError> {
        let id = self.ids().judgement_id();
        Ok(StoryJudgement::new(
            id,
            kind,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            candidate_ref,
            self.now_ms(),
        )?)
    }

    /// Create a story by a recorded judgement.
    pub fn create_story(
        &mut self,
        label: &str,
        description: Option<String>,
        judgement: &HumanJudgement,
    ) -> Result<Story, AppError> {
        let record = self.judgement(JudgementKind::CreateStory, judgement, None)?;
        let story = Story::new(self.ids().story_id(), label, description, self.now_ms())?;
        self.store_mut().create_story(&story, &record)?;
        // A new story can already have candidates among existing
        // documents, by label signals alone (DEC-022).
        self.generate_membership_candidates_best_effort();
        Ok(story)
    }

    /// Rename a story; the identity does not move (ST1).
    pub fn rename_story(
        &mut self,
        story: StoryId,
        label: &str,
        judgement: &HumanJudgement,
    ) -> Result<Story, AppError> {
        // Validate the label before recording anything.
        let mut renamed = self
            .store()
            .story(story)?
            .ok_or(nie_storage::StoreError::UnknownStory(story))?;
        renamed.rename(label, self.now_ms())?;
        let record = self.judgement(JudgementKind::RenameStory, judgement, None)?;
        self.store_mut()
            .rename_story(story, renamed.label(), &record, renamed.updated_at_ms())?;
        // The label is a signal; a rename may match documents the old
        // label did not (DEC-022).
        self.generate_membership_candidates_best_effort();
        Ok(renamed)
    }

    /// Add a membership by a recorded judgement (ST2, ST3).
    pub fn add_membership(
        &mut self,
        story: StoryId,
        target: MembershipTarget,
        role: MembershipRole,
        judgement: &HumanJudgement,
    ) -> Result<StoryMembership, AppError> {
        let record = self.judgement(JudgementKind::AddMembership, judgement, None)?;
        let membership = StoryMembership::new(
            self.ids().membership_id(),
            story,
            target,
            role,
            record.id(),
            self.now_ms(),
        );
        self.store_mut().add_membership(&membership, &record)?;
        // The same decision resolves any pending candidate for the pair:
        // a member is never still proposed (DEC-022).
        if let MembershipTarget::Document(document) = target {
            let judgement_id = self.ids().judgement_id();
            let now_ms = self.now_ms();
            self.store_mut()
                .resolve_membership_candidate_for_membership(
                    judgement_id,
                    story,
                    document,
                    role,
                    membership.id(),
                    judgement.decided_by(),
                    judgement.reason().map(str::to_string),
                    now_ms,
                )?;
        }
        // A new member is a new similarity and reference signal for
        // other documents (DEC-022).
        self.generate_membership_candidates_best_effort();
        Ok(membership)
    }

    /// Accept a candidate with a recorded judgement: creates its story and
    /// first membership. The only candidate path (ST5).
    pub fn accept_candidate(
        &mut self,
        candidate: &StoryCandidate,
        judgement: &HumanJudgement,
    ) -> Result<(Story, StoryMembership), AppError> {
        let record = self.judgement(
            JudgementKind::AcceptCandidate,
            judgement,
            Some(candidate.basis().to_string()),
        )?;
        let story = Story::new(
            self.ids().story_id(),
            candidate.label(),
            None,
            self.now_ms(),
        )?;
        let membership = StoryMembership::new(
            self.ids().membership_id(),
            story.id(),
            candidate.target(),
            candidate.role(),
            record.id(),
            self.now_ms(),
        );
        self.store_mut()
            .create_story_with_membership(&story, &membership, &record)?;
        Ok((story, membership))
    }

    /// Merge two stories by a recorded judgement: both ids preserved, one
    /// link created, memberships unrewritten (ST6).
    pub fn merge_stories(
        &mut self,
        a: StoryId,
        b: StoryId,
        judgement: &HumanJudgement,
    ) -> Result<StoryLink, AppError> {
        let record = self.judgement(JudgementKind::Merge, judgement, None)?;
        let link = StoryLink::new(
            self.ids().story_link_id(),
            a,
            b,
            StoryLinkKind::Merge,
            record.id(),
            self.now_ms(),
        )?;
        self.store_mut().merge_stories(&link, &record)?;
        Ok(link)
    }

    /// Unmerge by a recorded judgement: the link is superseded, evidence and
    /// memberships untouched (ST7).
    pub fn unmerge(
        &mut self,
        link: StoryLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let record = self.judgement(JudgementKind::Unmerge, judgement, None)?;
        self.store_mut().unmerge(link, &record)?;
        Ok(())
    }

    /// Split a story by a recorded judgement: the original id stays on the
    /// primary branch, the moved memberships are superseded and re-created on
    /// the fresh branch (ST8, ST9).
    pub fn split_story(
        &mut self,
        story: StoryId,
        new_label: &str,
        moved: &[MembershipId],
        judgement: &HumanJudgement,
    ) -> Result<(Story, StoryLink), AppError> {
        let record = self.judgement(JudgementKind::Split, judgement, None)?;
        let branch = Story::new(self.ids().story_id(), new_label, None, self.now_ms())?;
        let link = StoryLink::new(
            self.ids().story_link_id(),
            story,
            branch.id(),
            StoryLinkKind::Split,
            record.id(),
            self.now_ms(),
        )?;
        let mut replacements = Vec::new();
        for old_id in moved {
            let old = self
                .store()
                .membership(*old_id)?
                .ok_or(nie_storage::StoreError::UnknownMembership(*old_id))?;
            replacements.push((
                *old_id,
                StoryMembership::new(
                    self.ids().membership_id(),
                    branch.id(),
                    old.target(),
                    old.role(),
                    record.id(),
                    self.now_ms(),
                ),
            ));
        }
        self.store_mut()
            .split_story(&branch, &link, &replacements, &record)?;
        Ok((branch, link))
    }

    /// Refine a document-level membership into block-level ones by a recorded
    /// judgement (ST11). The original is superseded, not deleted.
    pub fn refine_membership(
        &mut self,
        membership: MembershipId,
        blocks: &[(BlockId, MembershipRole)],
        judgement: &HumanJudgement,
    ) -> Result<Vec<StoryMembership>, AppError> {
        let original = self
            .store()
            .membership(membership)?
            .ok_or(nie_storage::StoreError::UnknownMembership(membership))?;
        let record = self.judgement(JudgementKind::RefineMembership, judgement, None)?;
        let replacements: Vec<StoryMembership> = blocks
            .iter()
            .map(|(block, role)| {
                StoryMembership::new(
                    self.ids().membership_id(),
                    original.story_id(),
                    MembershipTarget::Block(*block),
                    *role,
                    record.id(),
                    self.now_ms(),
                )
            })
            .collect();
        self.store_mut()
            .refine_membership(membership, &replacements, &record)?;
        Ok(replacements)
    }

    /// Every story with its current memberships and merge partners.
    pub fn stories(&self) -> Result<Vec<StoryView>, AppError> {
        let links = self.store().story_links(false)?;
        let mut views = Vec::new();
        for story in self.store().stories()? {
            let merged_with = links
                .iter()
                .filter(|link| link.kind() == StoryLinkKind::Merge)
                .filter_map(|link| {
                    if link.story_a() == story.id() {
                        Some(link.story_b())
                    } else if link.story_b() == story.id() {
                        Some(link.story_a())
                    } else {
                        None
                    }
                })
                .collect();
            views.push(StoryView {
                memberships: self.store().memberships_of(story.id(), false)?,
                story,
                merged_with,
            });
        }
        Ok(views)
    }

    /// A story's memberships; superseded ones only when asked (history).
    pub fn memberships_of(
        &self,
        story: StoryId,
        include_superseded: bool,
    ) -> Result<Vec<StoryMembership>, AppError> {
        Ok(self.store().memberships_of(story, include_superseded)?)
    }

    /// Current memberships naming a document. Empty means unreviewed or
    /// undecided — never evidence of absence (ST10).
    pub fn memberships_for_document(
        &self,
        document: DocumentId,
    ) -> Result<Vec<StoryMembership>, AppError> {
        Ok(self.store().memberships_for_document(document)?)
    }

    /// Story links; superseded ones only when asked (history).
    pub fn story_links(&self, include_superseded: bool) -> Result<Vec<StoryLink>, AppError> {
        Ok(self.store().story_links(include_superseded)?)
    }

    /// The parsed blocks of a document's active revision, for block-level
    /// membership targets.
    pub fn document_blocks(&self, document: DocumentId) -> Result<Vec<StoredBlock>, AppError> {
        Ok(self.store().blocks_of_document(document)?)
    }
}
