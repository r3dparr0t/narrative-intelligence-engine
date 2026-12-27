//! Motif candidate review (DEC-024): the pending queue extraction
//! proposed, and the recorded human judgement that accepts or rejects
//! one. Extraction itself lives with entity extraction
//! ([`crate::entities`]): recurrence, frontmatter motif keys and the
//! model propose in the same author-triggered run.

use nie_analysis::{motif_label_key, name_key};
use nie_domain::{
    CandidateDecision, Motif, MotifCandidateId, MotifId, MotifJudgement, MotifJudgementKind,
    MotifLink, MotifLinkId, MotifLinkKind, OccurrenceId, ReviewState,
};
use nie_storage::{MentionRecord, MotifCandidateRecord, MotifRecord};

use crate::app::{App, AppError};
use crate::story::HumanJudgement;

/// One motif merge or split link with the other motif named
/// (DEC-029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifLinkDetail {
    /// The link itself, superseded or not.
    pub link: MotifLink,
    /// The motif at the other end.
    pub other_motif_id: MotifId,
    /// Its current label.
    pub other_label: String,
}

/// Everything the page shows for one accepted motif (DEC-029): the
/// occurrences it currently owns, its merge/split links, and the
/// merge/unmerge/split judgements that touched those links, oldest
/// first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifDetail {
    /// The motif itself.
    pub motif: Motif,
    /// Stored occurrences it currently owns.
    pub occurrence_count: usize,
    /// Occurrences known in total (through its candidate; a split
    /// branch starts from the occurrences moved onto it).
    pub occurrence_total: usize,
    /// Documents it is known to occur in.
    pub document_count: usize,
    /// The occurrences it owns, with exact evidence, oldest first.
    pub occurrences: Vec<MentionRecord>,
    /// All links touching the motif, current and superseded.
    pub links: Vec<MotifLinkDetail>,
    /// The judgements behind those links and their unmerges.
    pub judgements: Vec<MotifJudgement>,
}

impl App {
    /// Motif candidates with judging context, most distinctive first;
    /// `state` keeps one review state (`Unreviewed` is the pending
    /// queue).
    pub fn motif_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<MotifCandidateRecord>, AppError> {
        Ok(self.store().motif_candidates(state)?)
    }

    /// Accepted motifs with occurrence counts.
    pub fn motifs(&self) -> Result<Vec<MotifRecord>, AppError> {
        Ok(self.store().motifs()?)
    }

    /// Accept a motif candidate with a recorded judgement. `label`
    /// replaces the proposed label when the author edits it; `None`
    /// accepts the proposed label as-is. The resurface key does not
    /// move with the edit.
    pub fn accept_motif_candidate(
        &mut self,
        candidate: MotifCandidateId,
        label: Option<String>,
        judgement: &HumanJudgement,
    ) -> Result<Motif, AppError> {
        let label = match label {
            Some(label) => {
                let label = label.trim().to_string();
                if label.is_empty() {
                    return Err(nie_domain::EntityError::EmptyName.into());
                }
                Some(label)
            }
            None => None,
        };
        let judgement_id = self.ids().judgement_id();
        let motif_id = self.ids().motif_id();
        let now_ms = self.now_ms();
        let (_, motif) = self.store_mut().judge_motif_candidate(
            judgement_id,
            motif_id,
            candidate,
            CandidateDecision::Accept,
            label,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(motif.expect("acceptance creates the motif"))
    }

    /// Reject a motif candidate with a recorded judgement: the label
    /// does not resurface as a motif. The rejection is scoped to
    /// motifs; an entity of the same name is a separate judgement.
    pub fn reject_motif_candidate(
        &mut self,
        candidate: MotifCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let judgement_id = self.ids().judgement_id();
        let motif_id = self.ids().motif_id();
        let now_ms = self.now_ms();
        self.store_mut().judge_motif_candidate(
            judgement_id,
            motif_id,
            candidate,
            CandidateDecision::Reject,
            None,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(())
    }
    /// Motif merge/split links; superseded ones only when asked.
    pub fn motif_links(&self, include_superseded: bool) -> Result<Vec<MotifLink>, AppError> {
        Ok(self.store().motif_links(include_superseded)?)
    }

    /// One accepted motif in full (DEC-029), or `None` when it does
    /// not exist.
    pub fn motif_detail(&self, motif: MotifId) -> Result<Option<MotifDetail>, AppError> {
        let records = self.store().motifs()?;
        let Some(record) = records.iter().find(|record| record.motif.id() == motif) else {
            return Ok(None);
        };
        let labels: std::collections::HashMap<MotifId, String> = records
            .iter()
            .map(|record| (record.motif.id(), record.motif.label().to_string()))
            .collect();
        let mut judgement_ids = std::collections::HashSet::new();
        let mut links = Vec::new();
        for link in self.store().motif_links(true)? {
            let other = if link.motif_a() == motif {
                link.motif_b()
            } else if link.motif_b() == motif {
                link.motif_a()
            } else {
                continue;
            };
            judgement_ids.insert(link.judgement_id());
            if let Some(superseding) = link.superseded_by_judgement() {
                judgement_ids.insert(superseding);
            }
            links.push(MotifLinkDetail {
                other_label: labels.get(&other).cloned().unwrap_or_default(),
                other_motif_id: other,
                link,
            });
        }
        let judgements = self
            .store()
            .motif_judgements()?
            .into_iter()
            .filter(|judgement| judgement_ids.contains(&judgement.id()))
            .collect();
        Ok(Some(MotifDetail {
            motif: record.motif.clone(),
            occurrence_count: record.occurrence_count,
            occurrence_total: record.occurrence_total,
            document_count: record.document_count,
            occurrences: self.store().motif_occurrences(motif)?,
            links,
            judgements,
        }))
    }

    /// Merge two accepted motifs by a recorded judgement (DEC-029):
    /// both records keep their labels and evidence; search filtering
    /// reads through the merged group.
    pub fn merge_motifs(
        &mut self,
        a: MotifId,
        b: MotifId,
        judgement: &HumanJudgement,
    ) -> Result<MotifLink, AppError> {
        let now_ms = self.now_ms();
        let record = MotifJudgement::new(
            self.ids().judgement_id(),
            MotifJudgementKind::Merge,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        let link = MotifLink::new(
            self.ids().motif_link_id(),
            a,
            b,
            MotifLinkKind::Merge,
            record.id(),
            now_ms,
        )?;
        self.store_mut().merge_motifs(&link, &record)?;
        Ok(link)
    }

    /// Unmerge by a recorded judgement: the link is superseded,
    /// evidence untouched (DEC-029).
    pub fn unmerge_motif(
        &mut self,
        link: MotifLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let record = MotifJudgement::new(
            self.ids().judgement_id(),
            MotifJudgementKind::Unmerge,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            self.now_ms(),
        )?;
        self.store_mut().unmerge_motif(link, &record)?;
        Ok(())
    }

    /// Split selected occurrences of an accepted motif onto a fresh
    /// accepted motif with the chosen label, by a recorded judgement
    /// (DEC-029). The occurrences keep their exact evidence and
    /// provenance; the reassignment is recorded, never a silent
    /// rewrite, and nothing is deleted.
    pub fn split_motif(
        &mut self,
        motif: MotifId,
        label: &str,
        moved: &[OccurrenceId],
        judgement: &HumanJudgement,
    ) -> Result<(Motif, MotifLink), AppError> {
        let label = label.trim();
        if label.is_empty() {
            return Err(nie_domain::EntityError::EmptyName.into());
        }
        let normalized = motif_label_key(label);
        if normalized.is_empty() {
            return Err(nie_domain::EntityError::EmptyName.into());
        }
        let now_ms = self.now_ms();
        let record = MotifJudgement::new(
            self.ids().judgement_id(),
            MotifJudgementKind::Split,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        let link = MotifLink::new(
            self.ids().motif_link_id(),
            motif,
            self.ids().motif_id(),
            MotifLinkKind::Split,
            record.id(),
            now_ms,
        )?;
        let candidate_judgement_id = self.ids().judgement_id();
        let branch = self.store_mut().split_motif(
            label,
            &normalized,
            &name_key(label),
            &link,
            &record,
            candidate_judgement_id,
            moved,
            now_ms,
        )?;
        Ok((branch, link))
    }
}
