//! Wiring story-membership candidate generation (DEC-022): after an
//! ingest commits, and when a story is created, renamed or gains a
//! member, live documents are compared with existing stories on
//! deterministic signals — heading or file name matching the label,
//! frontmatter or wikilink references, similarity to a current member.
//! Proposals enter the pending queue; only a recorded human judgement
//! accepts one, through the story judgement gate (ST4, ST5). Generation
//! is derived work after the fact: its failure never un-commits an
//! ingest or a story write, it is reported as an issue instead.
//!
//! Cost is bounded like continuity candidates (DEC-020): label and
//! reference signals are name-key lookups, similarity is scored only
//! for document/member pairs sharing a token form within the size ratio
//! the threshold allows. Reading every live document's text is the same
//! order of work as building the search index.

use std::collections::{HashMap, HashSet};

use nie_analysis::{
    propose_membership_candidates, MembershipDocument, MembershipStory, MEMBERSHIP_CANDIDATE_RULE,
};
use nie_domain::{
    BlockKind, DecodedSource, DocumentId, DocumentLifecycle, MembershipCandidateDecision,
    MembershipCandidateId, MembershipRole, ReviewState, StoryId, StoryMembership,
};
use nie_storage::{MembershipCandidateRecord, NewMembershipCandidate, StoredDocument};

use crate::app::{App, AppError};
use crate::story::HumanJudgement;

/// One live document as candidate generation sees it, from the stored
/// parse of its active revision. A missing parse means no heading,
/// frontmatter or wikilink signals, never a failed generation.
fn membership_document(app: &App, document: &StoredDocument) -> Option<MembershipDocument> {
    let raw = app.store().raw_bytes(document.active_revision).ok()?;
    let source = DecodedSource::decode(raw).ok()?;
    let mut heading_title = None;
    let mut frontmatter_values = Vec::new();
    let mut wikilink_targets = Vec::new();
    if let Ok(Some(parsed)) = app
        .store()
        .load_parse(document.active_revision, app.parser_version())
    {
        for block in parsed.tree().blocks() {
            match block.kind() {
                BlockKind::Heading { title, .. } if heading_title.is_none() => {
                    heading_title = source
                        .text_of_raw(*title)
                        .ok()
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty());
                }
                BlockKind::Frontmatter { fields } => {
                    for field in fields {
                        frontmatter_values
                            .extend(field.values.iter().map(|value| value.text.clone()));
                    }
                }
                BlockKind::Wikilink(target) | BlockKind::Embed(target) => {
                    wikilink_targets.push(target.target.clone());
                }
                _ => {}
            }
            // Wikilinks and embeds are inline children of text blocks.
            for child in block.children() {
                if let BlockKind::Wikilink(target) | BlockKind::Embed(target) = child.kind() {
                    wikilink_targets.push(target.target.clone());
                }
            }
        }
    }
    let name = document.path.file_name();
    Some(MembershipDocument {
        document_id: document.document_id,
        file_stem: name.strip_suffix(".md").unwrap_or(name).to_string(),
        heading_title,
        frontmatter_values,
        wikilink_targets,
        text: source.text().to_string(),
    })
}

impl App {
    /// Generate membership candidates for every story against every live
    /// document, inserting only pairs not already known. Already-member
    /// pairs and pairs whose membership was superseded are excluded
    /// before proposing; judged pairs are absorbed by the candidate
    /// table's unique pair, so a rejection never resurfaces. Returns how
    /// many candidates were newly proposed.
    pub fn generate_membership_candidates(&mut self) -> Result<usize, AppError> {
        let stories = self.store().stories()?;
        if stories.is_empty() {
            return Ok(0);
        }
        // Every live document, every vault: stories are not vault-scoped.
        let mut documents = Vec::new();
        let mut by_id: HashMap<DocumentId, MembershipDocument> = HashMap::new();
        for root in self.store().roots()? {
            for document in self.store().documents(root.source_root_id)? {
                if document.lifecycle != DocumentLifecycle::Live {
                    continue;
                }
                if let Some(candidate) = membership_document(self, &document) {
                    by_id.insert(candidate.document_id, candidate.clone());
                    documents.push(candidate);
                }
            }
        }
        if documents.is_empty() {
            return Ok(0);
        }

        // Pairs that must not be proposed: current members and pairs a
        // human already superseded (a split or refinement is a decision,
        // not an invitation to re-propose).
        let excluded: HashSet<(StoryId, DocumentId)> = self
            .store()
            .membership_pairs()?
            .into_iter()
            .map(|(story, document, _current)| (story, document))
            .collect();
        let current_members: HashMap<StoryId, Vec<DocumentId>> = {
            let mut map: HashMap<StoryId, Vec<DocumentId>> = HashMap::new();
            for (story, document, current) in self.store().membership_pairs()? {
                if current {
                    map.entry(story).or_default().push(document);
                }
            }
            map
        };

        let membership_stories: Vec<MembershipStory> = stories
            .iter()
            .map(|story| MembershipStory {
                story_id: story.id(),
                label: story.label().to_string(),
                members: current_members
                    .get(&story.id())
                    .map(|ids| ids.iter().filter_map(|id| by_id.get(id).cloned()).collect())
                    .unwrap_or_default(),
            })
            .collect();

        let proposals: Vec<NewMembershipCandidate> =
            propose_membership_candidates(&documents, &membership_stories)
                .into_iter()
                .filter(|proposal| !excluded.contains(&(proposal.story_id, proposal.document_id)))
                .map(|proposal| NewMembershipCandidate {
                    story_id: proposal.story_id,
                    document_id: proposal.document_id,
                    signals: proposal.signals,
                    rule: MEMBERSHIP_CANDIDATE_RULE.to_string(),
                })
                .collect();
        let now_ms = self.now_ms();
        Ok(self
            .store_mut()
            .insert_membership_candidates(&proposals, now_ms)?)
    }

    /// Generate candidates, reporting failure as text instead of failing
    /// the operation that triggered generation: the ingest or story
    /// write already committed, and candidates are derived work.
    pub(crate) fn generate_membership_candidates_best_effort(&mut self) -> Option<String> {
        match self.generate_membership_candidates() {
            Ok(_) => None,
            Err(error) => Some(format!("membership candidate generation failed: {error}")),
        }
    }

    /// Membership candidates with judging context; `state` keeps one
    /// review state (`Unreviewed` is the pending queue).
    pub fn membership_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<MembershipCandidateRecord>, AppError> {
        Ok(self.store().membership_candidates(state)?)
    }

    /// Accept a candidate with a recorded judgement and the role the
    /// author chose: the membership is created through the story
    /// judgement gate (ST5). Nothing is accepted without this call.
    pub fn accept_membership_candidate(
        &mut self,
        candidate: MembershipCandidateId,
        role: MembershipRole,
        judgement: &HumanJudgement,
    ) -> Result<StoryMembership, AppError> {
        let judgement_id = self.ids().judgement_id();
        let story_judgement_id = self.ids().judgement_id();
        let membership_id = self.ids().membership_id();
        let now_ms = self.now_ms();
        let (_, membership) = self.store_mut().judge_membership_candidate(
            judgement_id,
            story_judgement_id,
            membership_id,
            candidate,
            MembershipCandidateDecision::Accept,
            Some(role),
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        // A new member is a new similarity reference for other documents.
        self.generate_membership_candidates_best_effort();
        Ok(membership.expect("acceptance creates the membership"))
    }

    /// Reject a candidate with a recorded judgement: the pair does not
    /// resurface on later generation, whatever signal fires then.
    pub fn reject_membership_candidate(
        &mut self,
        candidate: MembershipCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let judgement_id = self.ids().judgement_id();
        let story_judgement_id = self.ids().judgement_id();
        let membership_id = self.ids().membership_id();
        let now_ms = self.now_ms();
        self.store_mut().judge_membership_candidate(
            judgement_id,
            story_judgement_id,
            membership_id,
            candidate,
            MembershipCandidateDecision::Reject,
            None,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(())
    }
}
