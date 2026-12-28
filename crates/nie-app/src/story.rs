//! Story operations (DEC-006, DEC-018).
//!
//! Every write takes a [`HumanJudgement`] — who decided, and why — and records
//! it with the change. There is deliberately no operation that turns a
//! candidate, a co-occurrence, or a search result into a story or membership
//! without one (ST4, ST5). Records are superseded, never deleted.

use std::collections::{HashMap, HashSet};

use nie_domain::{
    BlockId, DecodedSource, DocumentId, DocumentLifecycle, JudgementKind, MembershipId,
    MembershipRole, MembershipTarget, Story, StoryError, StoryId, StoryJudgement, StoryLink,
    StoryLinkId, StoryLinkKind, StoryMembership,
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

/// One membership with the path of the document it names (for a block
/// membership, the document the block was parsed from).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipDetail {
    /// The membership itself, superseded or not.
    pub membership: StoryMembership,
    /// The document's last known path, when it is still stored.
    pub document_path: Option<String>,
    /// Whether that document is live or tombstoned, when known.
    pub document_state: Option<DocumentLifecycle>,
}

/// One merge or split link with the other story named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryLinkDetail {
    /// The link itself, superseded or not.
    pub link: StoryLink,
    /// The story at the other end.
    pub other_story_id: StoryId,
    /// Its current label.
    pub other_label: String,
}

/// Everything the page shows for one story (DEC-028): current and
/// superseded memberships with document paths, merge/split links, and
/// the judgements that touched its memberships and links, oldest first.
/// (A story's creation judgement names no story in storage, so history
/// starts at its first membership or link decision.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryDetail {
    /// The story itself.
    pub story: Story,
    /// All memberships, current and superseded, in creation order.
    pub memberships: Vec<MembershipDetail>,
    /// All links touching the story, current and superseded.
    pub links: Vec<StoryLinkDetail>,
    /// The judgements behind those memberships and links.
    pub judgements: Vec<StoryJudgement>,
}

/// One live document the author can pick as a member (DEC-028).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentChoice {
    /// Its identity.
    pub document_id: DocumentId,
    /// Its vault-relative path.
    pub path: String,
}

/// One top-level block the author can pick as a member (DEC-030), from
/// the document's stored parse of its active revision. The preview is
/// the block's exact source text, trimmed and capped; the cap is
/// reported, never silent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockChoice {
    /// Its stored identity; a membership binds to this parse's block
    /// and is never silently re-pointed after a re-parse (DEC-018).
    pub block_id: BlockId,
    /// Block type text (`heading`, `paragraph`, ...).
    pub kind: String,
    /// The nearest heading above it, as a label, when there is one.
    pub heading: Option<String>,
    /// Exact source text of the block, trimmed, capped for display.
    pub preview: String,
    /// Whether the preview cap cut the block's text.
    pub preview_truncated: bool,
    /// Raw byte range in the active revision.
    pub raw_start: i64,
    /// Raw byte range end.
    pub raw_end: i64,
}

/// How much of a block's exact text the picker shows (DEC-030).
const BLOCK_PREVIEW_CHARS: usize = 280;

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

    /// Remove a membership by a recorded judgement (DEC-028): superseded
    /// with no replacement, never deleted.
    pub fn remove_membership(
        &mut self,
        membership: MembershipId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let record = self.judgement(JudgementKind::RemoveMembership, judgement, None)?;
        self.store_mut().remove_membership(membership, &record)?;
        Ok(())
    }

    /// Change a membership's role by a recorded judgement (DEC-028): a
    /// fresh membership on the same story and target supersedes the old.
    pub fn change_membership_role(
        &mut self,
        membership: MembershipId,
        role: MembershipRole,
        judgement: &HumanJudgement,
    ) -> Result<StoryMembership, AppError> {
        let original = self
            .store()
            .membership(membership)?
            .ok_or(nie_storage::StoreError::UnknownMembership(membership))?;
        let record = self.judgement(JudgementKind::ChangeMembershipRole, judgement, None)?;
        let replacement = StoryMembership::new(
            self.ids().membership_id(),
            original.story_id(),
            original.target(),
            role,
            record.id(),
            self.now_ms(),
        );
        self.store_mut()
            .change_membership_role(membership, &replacement, &record)?;
        Ok(replacement)
    }

    /// One story in full (DEC-028), or `None` when it does not exist.
    pub fn story_detail(&self, story: StoryId) -> Result<Option<StoryDetail>, AppError> {
        let Some(story) = self.store().story(story)? else {
            return Ok(None);
        };
        // Document paths and states across every vault: stories are not
        // vault-scoped (DEC-022).
        let mut documents: HashMap<DocumentId, (String, DocumentLifecycle)> = HashMap::new();
        for root in self.store().roots()? {
            for document in self.store().documents(root.source_root_id)? {
                documents.insert(
                    document.document_id,
                    (document.path.as_str().to_string(), document.lifecycle),
                );
            }
        }
        let mut judgement_ids: HashSet<nie_domain::JudgementId> = HashSet::new();
        let mut memberships = Vec::new();
        for membership in self.store().memberships_of(story.id(), true)? {
            judgement_ids.insert(membership.judgement_id());
            if let Some(superseding) = membership.superseded_by_judgement() {
                judgement_ids.insert(superseding);
            }
            let document_id = match membership.target() {
                MembershipTarget::Document(document) => Some(document),
                MembershipTarget::Block(block) => self
                    .store()
                    .block_document(block)?
                    .map(|found| found.document_id),
            };
            let (document_path, document_state) =
                match document_id.and_then(|id| documents.get(&id)) {
                    Some((path, state)) => (Some(path.clone()), Some(*state)),
                    None => (None, None),
                };
            memberships.push(MembershipDetail {
                membership,
                document_path,
                document_state,
            });
        }
        let labels: HashMap<StoryId, String> = self
            .store()
            .stories()?
            .into_iter()
            .map(|other| (other.id(), other.label().to_string()))
            .collect();
        let mut links = Vec::new();
        for link in self.store().story_links(true)? {
            let other = if link.story_a() == story.id() {
                link.story_b()
            } else if link.story_b() == story.id() {
                link.story_a()
            } else {
                continue;
            };
            judgement_ids.insert(link.judgement_id());
            if let Some(superseding) = link.superseded_by_judgement() {
                judgement_ids.insert(superseding);
            }
            links.push(StoryLinkDetail {
                other_label: labels.get(&other).cloned().unwrap_or_default(),
                other_story_id: other,
                link,
            });
        }
        let judgements = self
            .store()
            .story_judgements()?
            .into_iter()
            .filter(|judgement| judgement_ids.contains(&judgement.id()))
            .collect();
        Ok(Some(StoryDetail {
            story,
            memberships,
            links,
            judgements,
        }))
    }

    /// Live documents the author can pick as members (DEC-028), every
    /// vault, path order, capped; the flag says the cap hid some.
    pub fn document_choices(&self, cap: usize) -> Result<(Vec<DocumentChoice>, bool), AppError> {
        let mut choices = Vec::new();
        for root in self.store().roots()? {
            for document in self.store().documents(root.source_root_id)? {
                if document.lifecycle == DocumentLifecycle::Live {
                    choices.push(DocumentChoice {
                        document_id: document.document_id,
                        path: document.path.as_str().to_string(),
                    });
                }
            }
        }
        choices.sort_by(|a, b| a.path.cmp(&b.path));
        let truncated = choices.len() > cap;
        choices.truncate(cap);
        Ok((choices, truncated))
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

    /// Top-level blocks of a document the author can pick as members
    /// (DEC-030), in document order, capped; the flag says the cap hid
    /// some. `None` when the document is unknown — never an empty list
    /// pretending the note has no blocks. Blank runs and the BOM
    /// preamble are not offered: they carry no text to belong. Inline
    /// children (wikilinks, tags) are not offered either; their parent
    /// block is the member. The blocks come from the latest stored
    /// parse of the active revision, so a membership made from this
    /// list binds to exactly the block shown (DEC-018).
    pub fn document_block_choices(
        &self,
        document: DocumentId,
        cap: usize,
    ) -> Result<Option<(Vec<BlockChoice>, bool)>, AppError> {
        let mut found = None;
        for root in self.store().roots()? {
            for stored in self.store().documents(root.source_root_id)? {
                if stored.document_id == document {
                    found = Some(stored);
                }
            }
        }
        let Some(stored) = found else {
            return Ok(None);
        };
        let blocks: Vec<StoredBlock> = self
            .store()
            .blocks_of_document(document)?
            .into_iter()
            .filter(|block| {
                block.parent_block_id.is_none()
                    && block.block_type != "blank"
                    && block.block_type != "preamble"
            })
            .collect();
        // Exact previews from the stored bytes; a revision whose bytes
        // are not kept (undecodable, too large) has no blocks to offer.
        let source = self
            .store()
            .raw_bytes(stored.active_revision)
            .ok()
            .and_then(|raw| DecodedSource::decode(raw).ok());
        let text_of = |block: &StoredBlock| -> String {
            let Some(source) = &source else {
                return String::new();
            };
            let span = source.raw_span(block.raw_start.max(0) as u64, block.raw_end.max(0) as u64);
            match span.and_then(|span| source.text_of_raw(span).map(str::to_string)) {
                Ok(text) => text.trim().to_string(),
                Err(_) => String::new(),
            }
        };
        let mut choices = Vec::new();
        let mut heading: Option<String> = None;
        for block in &blocks {
            let text = text_of(block);
            if block.block_type == "heading" {
                // The heading's own context is the heading above it;
                // later blocks carry this one as their label.
                choices.push((block, text.clone(), heading.clone()));
                let label = text.trim_start_matches('#').trim().to_string();
                if !label.is_empty() {
                    heading = Some(label);
                }
            } else {
                choices.push((block, text, heading.clone()));
            }
        }
        let truncated = choices.len() > cap;
        let choices = choices
            .into_iter()
            .take(cap)
            .map(|(block, text, heading)| {
                let preview_truncated = text.chars().count() > BLOCK_PREVIEW_CHARS;
                let preview: String = text.chars().take(BLOCK_PREVIEW_CHARS).collect();
                BlockChoice {
                    block_id: block.block_id,
                    kind: block.block_type.clone(),
                    heading,
                    preview: preview.trim_end().to_string(),
                    preview_truncated,
                    raw_start: block.raw_start,
                    raw_end: block.raw_end,
                }
            })
            .collect();
        Ok(Some((choices, truncated)))
    }
}
