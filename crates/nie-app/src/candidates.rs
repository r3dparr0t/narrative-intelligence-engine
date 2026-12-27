//! Wiring candidate generation to ingest (DEC-020): after identity
//! matching, each newly created document is compared with the documents
//! it could continue — those already tombstoned, and those observed
//! absent in this scan. A document still present is never a predecessor:
//! continuity between two live documents is not a claim identity makes
//! (SOURCE_CONTRACT §5.3). Candidates enter the same pending queue as
//! every other hypothesis; only a human judgement decides (I8, I10).

use std::collections::HashSet;

use nie_analysis::{propose_move_and_edit, CandidateText};
use nie_domain::{
    ContinuityHypothesis, DecodedSource, DocumentId, DocumentLifecycle, RevisionStatus,
    SourceRootId,
};
use nie_ingest::{FileContent, NewDocument, Tombstone};

use crate::app::{App, AppError};

/// `move_and_edit` hypotheses for this scan's new documents.
///
/// `already_proposed` holds the (from, to) pairs identity matching has
/// already hypothesized (revival, path reuse): the same pair is not
/// proposed twice under two kinds. A predecessor whose active revision
/// has no decoded text (undecodable, binary, oversized) cannot be
/// compared and is skipped, as is a new document without decoded text.
pub(crate) fn move_and_edit_hypotheses(
    app: &App,
    vault: SourceRootId,
    created: &[NewDocument],
    disappeared: &[Tombstone],
    already_proposed: &[ContinuityHypothesis],
) -> Result<Vec<ContinuityHypothesis>, AppError> {
    if created.is_empty() {
        return Ok(Vec::new());
    }
    let disappeared: HashSet<DocumentId> = disappeared.iter().map(|t| t.document_id).collect();

    let mut predecessors = Vec::new();
    for document in app.store().documents(vault)? {
        let eligible = document.lifecycle == DocumentLifecycle::Tombstoned
            || disappeared.contains(&document.document_id);
        if !eligible {
            continue;
        }
        let status = document
            .revisions
            .iter()
            .find(|revision| revision.revision_id == document.active_revision)
            .map(|revision| revision.status);
        if status != Some(RevisionStatus::Decoded) {
            continue;
        }
        let raw = app.store().raw_bytes(document.active_revision)?;
        let Ok(source) = DecodedSource::decode(raw) else {
            continue; // stored as decoded but no longer decodes: skip, never guess
        };
        predecessors.push(CandidateText {
            document_id: document.document_id,
            text: source.text().to_string(),
        });
    }
    if predecessors.is_empty() {
        return Ok(Vec::new());
    }

    let new_documents: Vec<CandidateText> = created
        .iter()
        .filter_map(|new| match &new.content {
            FileContent::Read(raw) => {
                DecodedSource::decode(raw.clone())
                    .ok()
                    .map(|source| CandidateText {
                        document_id: new.document_id,
                        text: source.text().to_string(),
                    })
            }
            FileContent::Oversized { .. } => None,
        })
        .collect();

    let proposed_pairs: HashSet<(DocumentId, DocumentId)> = already_proposed
        .iter()
        .map(|h| (h.from(), h.to()))
        .collect();
    let mut hypotheses = Vec::new();
    for candidate in propose_move_and_edit(&new_documents, &predecessors) {
        if proposed_pairs.contains(&(candidate.from, candidate.to)) {
            continue;
        }
        // A candidate that cannot become a hypothesis is a bug in the
        // generator; surface it like an identity-matching bug.
        hypotheses.push(
            candidate
                .hypothesis()
                .map_err(|e| AppError::Identity(nie_ingest::IdentityError::InvalidHypothesis(e)))?,
        );
    }
    Ok(hypotheses)
}
