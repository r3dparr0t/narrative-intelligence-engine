//! Story-membership candidate persistence (DEC-022).
//!
//! Deterministic signals propose that a live document belongs to an
//! existing story; the proposal is a candidate record, never a membership
//! (ST4, ST5). Accepting runs through the story judgement gate in the
//! same transaction that records the candidate judgement, so a membership
//! created from a candidate carries its `story_judgement` like every
//! other membership. The resurface key is the (story, document) pair:
//! re-proposing a judged pair changes nothing, whatever signal fires
//! later. Judgements are append-only; this module contains no DELETE.

use nie_domain::{
    DocumentId, DocumentLifecycle, JudgementId, JudgementKind, MembershipCandidateDecision,
    MembershipCandidateId, MembershipCandidateJudgement, MembershipCandidateSignal, MembershipId,
    MembershipRole, MembershipTarget, ReviewState, SourceRootId, StoryId, StoryJudgement,
    StoryMembership, VaultPath,
};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::error::StoreError;
use crate::store::{corrupt, doc_from, doc_text, path_from, Store};
use crate::story::{
    insert_judgement, insert_membership, invalid, judgement_from, judgement_text, membership_from,
    membership_text, review_from, review_text, story_from, story_text,
};

/// A stored membership candidate with the context a human needs to judge
/// it: the story, the document, the signals that proposed it, its current
/// review state and its judgement history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipCandidateRecord {
    /// Its stored identity.
    pub id: MembershipCandidateId,
    /// The story it may belong to.
    pub story_id: StoryId,
    /// The story's current label.
    pub story_label: String,
    /// The document that may be a member.
    pub document_id: DocumentId,
    /// The vault the document belongs to.
    pub source_root_id: SourceRootId,
    /// The document's last known path.
    pub document_path: VaultPath,
    /// Live or tombstoned (candidates are proposed for live documents;
    /// one may since have been tombstoned).
    pub document_lifecycle: DocumentLifecycle,
    /// Every signal that fired when it was proposed.
    pub signals: Vec<MembershipCandidateSignal>,
    /// The generator rule that proposed it.
    pub rule: String,
    /// Current review state; `Unreviewed` is the pending queue.
    pub review_state: ReviewState,
    /// When it was proposed (Unix ms).
    pub created_at_ms: i64,
    /// Every judgement on it, oldest first.
    pub judgements: Vec<MembershipCandidateJudgement>,
}

/// One candidate to insert, as generation proposes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMembershipCandidate {
    /// The story it may belong to.
    pub story_id: StoryId,
    /// The document that may be a member.
    pub document_id: DocumentId,
    /// The signals that fired.
    pub signals: Vec<MembershipCandidateSignal>,
    /// The generator rule name.
    pub rule: String,
}

fn signals_json(signals: &[MembershipCandidateSignal]) -> String {
    let values: Vec<Value> = signals
        .iter()
        .map(|signal| match signal {
            MembershipCandidateSignal::MemberSimilarity {
                score_permille,
                member,
            } => json!({
                "kind": signal.as_str(),
                "score_permille": score_permille,
                "member_document_id": member.as_uuid().to_string(),
            }),
            other => json!({ "kind": other.as_str() }),
        })
        .collect();
    Value::Array(values).to_string()
}

fn signals_from(text: &str) -> Result<Vec<MembershipCandidateSignal>, StoreError> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| corrupt("stored candidate signals are not JSON"))?;
    let items = value
        .as_array()
        .ok_or_else(|| corrupt("stored candidate signals are not a list"))?;
    let mut signals = Vec::new();
    for item in items {
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| corrupt("a stored candidate signal has no kind"))?;
        signals.push(match kind {
            "heading_title" => MembershipCandidateSignal::HeadingTitle,
            "file_name" => MembershipCandidateSignal::FileName,
            "frontmatter" => MembershipCandidateSignal::Frontmatter,
            "wikilink" => MembershipCandidateSignal::Wikilink,
            "member_similarity" => {
                let score = item
                    .get("score_permille")
                    .and_then(Value::as_u64)
                    .and_then(|score| u16::try_from(score).ok())
                    .filter(|score| *score <= 1000)
                    .ok_or_else(|| corrupt("a similarity signal has no valid score"))?;
                let member = item
                    .get("member_document_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| corrupt("a similarity signal names no member"))?;
                MembershipCandidateSignal::MemberSimilarity {
                    score_permille: score,
                    member: doc_from(member)?,
                }
            }
            other => return Err(corrupt(format!("unknown candidate signal `{other}`"))),
        });
    }
    Ok(signals)
}

fn root_from(text: &str) -> Result<SourceRootId, StoreError> {
    Uuid::parse_str(text)
        .map(SourceRootId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a source root id")))
}

impl Store {
    /// Insert proposed candidates, ignoring pairs already known: the
    /// (story, document) pair is the resurface key, so a pending,
    /// accepted or rejected candidate is never duplicated or resurrected
    /// by a later generation, whatever signal fires then. Returns how
    /// many were newly inserted.
    pub fn insert_membership_candidates(
        &mut self,
        candidates: &[NewMembershipCandidate],
        now_ms: i64,
    ) -> Result<usize, StoreError> {
        let tx = self.connection.transaction()?;
        let mut inserted = 0;
        for candidate in candidates {
            inserted += tx.execute(
                "INSERT INTO story_membership_candidate
                     (story_id, document_id, signals_json, rule, review_state, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'unreviewed', ?5)
                 ON CONFLICT (story_id, document_id) DO NOTHING",
                params![
                    story_text(candidate.story_id),
                    doc_text(candidate.document_id),
                    signals_json(&candidate.signals),
                    candidate.rule,
                    now_ms,
                ],
            )?;
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// Membership candidates with judging context, oldest first; `state`
    /// keeps one review state (`Unreviewed` is the pending queue).
    pub fn membership_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<MembershipCandidateRecord>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT c.candidate_id, c.story_id, s.canonical_label, c.document_id,
                    d.source_root_id, d.current_path, d.state, c.signals_json,
                    c.rule, c.review_state, c.created_at
             FROM story_membership_candidate c
             JOIN story s ON s.story_id = c.story_id
             JOIN document d ON d.document_id = c.document_id
             WHERE (?1 IS NULL OR c.review_state = ?1)
             ORDER BY c.candidate_id",
        )?;
        let rows = statement.query_map(params![state.map(review_text)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, i64>(10)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (
                id,
                story_id,
                story_label,
                document_id,
                root,
                path,
                lifecycle,
                signals,
                rule,
                review,
                created_at_ms,
            ) = row?;
            let id = MembershipCandidateId::from_stored(id)
                .ok_or_else(|| corrupt(format!("`{id}` is not a candidate id")))?;
            records.push(MembershipCandidateRecord {
                id,
                story_id: story_from(&story_id)?,
                story_label,
                document_id: doc_from(&document_id)?,
                source_root_id: root_from(&root)?,
                document_path: path_from(&path)?,
                document_lifecycle: match lifecycle.as_str() {
                    "live" => DocumentLifecycle::Live,
                    "tombstoned" => DocumentLifecycle::Tombstoned,
                    other => return Err(corrupt(format!("unknown document state `{other}`"))),
                },
                signals: signals_from(&signals)?,
                rule,
                review_state: review_from(&review)?,
                created_at_ms,
                judgements: self.membership_candidate_judgements(id)?,
            });
        }
        Ok(records)
    }

    /// Every judgement on one candidate, oldest first.
    pub fn membership_candidate_judgements(
        &self,
        candidate: MembershipCandidateId,
    ) -> Result<Vec<MembershipCandidateJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, decision, role, membership_id, decided_by,
                    reason, supersedes_judgement_id, created_at
             FROM story_membership_candidate_judgement
             WHERE candidate_id = ?1 ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([candidate.as_stored()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut judgements = Vec::new();
        for row in rows {
            let (id, decision, role, membership, decided_by, reason, supersedes, at) = row?;
            let decision = MembershipCandidateDecision::parse(&decision)
                .ok_or_else(|| corrupt(format!("unknown candidate decision `{decision}`")))?;
            let role = role
                .as_deref()
                .map(|role| {
                    MembershipRole::parse(role)
                        .ok_or_else(|| corrupt(format!("unregistered membership role `{role}`")))
                })
                .transpose()?;
            judgements.push(
                MembershipCandidateJudgement::new(
                    judgement_from(&id)?,
                    candidate,
                    decision,
                    role,
                    membership.as_deref().map(membership_from).transpose()?,
                    decided_by,
                    reason,
                    supersedes.as_deref().map(judgement_from).transpose()?,
                    at,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// Judge a candidate in one transaction. Acceptance creates the
    /// membership through the story judgement gate (a `story_judgement`
    /// of kind `accept_candidate` naming the candidate's signals) and
    /// records the candidate judgement with the chosen role; rejection
    /// records the judgement alone. Changing a rejection into an
    /// acceptance supersedes the earlier judgement; an accepted
    /// candidate cannot be judged again — the membership exists, and
    /// removing it is a different judgement. Recording the decision
    /// already in force is refused.
    #[allow(clippy::too_many_arguments)]
    pub fn judge_membership_candidate(
        &mut self,
        judgement_id: JudgementId,
        story_judgement_id: JudgementId,
        membership_id: MembershipId,
        candidate: MembershipCandidateId,
        decision: MembershipCandidateDecision,
        role: Option<MembershipRole>,
        decided_by: &str,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<(MembershipCandidateJudgement, Option<StoryMembership>), StoreError> {
        let tx = self.connection.transaction()?;
        let row: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT story_id, document_id, signals_json, review_state
                 FROM story_membership_candidate WHERE candidate_id = ?1",
                [candidate.as_stored()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let (story_id, document_id, signals, current) = match row {
            Some(row) => row,
            None => return Err(StoreError::UnknownMembershipCandidate(candidate)),
        };
        let current = review_from(&current)?;
        if current == ReviewState::Accepted {
            return Err(invalid(format!(
                "candidate {candidate} is already accepted; its membership exists"
            )));
        }
        if current == decision.review_state() {
            return Err(invalid(format!(
                "candidate {candidate} is already {}",
                current.as_str()
            )));
        }
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM story_membership_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate.as_stored()],
                |row| row.get(0),
            )
            .optional()?;

        let mut membership = None;
        if decision == MembershipCandidateDecision::Accept {
            let role = role.ok_or_else(|| {
                invalid("accepting a membership candidate requires a role".to_string())
            })?;
            let story_judgement = StoryJudgement::new(
                story_judgement_id,
                JudgementKind::AcceptCandidate,
                decided_by,
                reason.clone(),
                Some(format!("membership candidate {candidate}: {signals}")),
                now_ms,
            )
            .map_err(|e| invalid(e.to_string()))?;
            insert_judgement(&tx, &story_judgement)?;
            let created = StoryMembership::new(
                membership_id,
                story_from(&story_id)?,
                MembershipTarget::Document(doc_from(&document_id)?),
                role,
                story_judgement_id,
                now_ms,
            );
            insert_membership(&tx, &created)?;
            membership = Some(created);
        }

        let judgement = MembershipCandidateJudgement::new(
            judgement_id,
            candidate,
            decision,
            role,
            membership.as_ref().map(|m| m.id()),
            decided_by,
            reason,
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO story_membership_candidate_judgement
                 (judgement_id, candidate_id, decision, role, membership_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                judgement_text(judgement.id()),
                candidate.as_stored(),
                decision.as_str(),
                judgement.role().map(|role| role.as_str()),
                judgement.membership_id().map(membership_text),
                judgement.decided_by(),
                judgement.reason(),
                judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        tx.execute(
            "UPDATE story_membership_candidate SET review_state = ?1 WHERE candidate_id = ?2",
            params![review_text(decision.review_state()), candidate.as_stored()],
        )?;
        tx.commit()?;
        Ok((judgement, membership))
    }

    /// (Story, document) pairs that must not be proposed: current members
    /// (document or block membership), pairs whose membership was
    /// superseded, and pairs already candidates in any state. Generation
    /// excludes the first two itself; the candidate table's unique pair
    /// absorbs the third. This returns the membership pairs, resolved to
    /// documents.
    pub fn membership_pairs(&self) -> Result<Vec<(StoryId, DocumentId, bool)>, StoreError> {
        // (story, document, current) — current=false means superseded only.
        let mut statement = self.connection.prepare(
            "SELECT m.story_id,
                    COALESCE(m.document_id, d.document_id),
                    MAX(m.superseded_by_judgement IS NULL
                        AND m.superseded_by IS NULL)
             FROM story_membership m
             LEFT JOIN parsed_block b ON b.block_id = m.block_id
             LEFT JOIN revision_parse p ON p.parse_id = b.parse_id
             LEFT JOIN revision r ON r.revision_id = p.revision_id
             LEFT JOIN document d ON d.document_id = r.document_id
             GROUP BY m.story_id, COALESCE(m.document_id, d.document_id)",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut pairs = Vec::new();
        for row in rows {
            let (story, document, current) = row?;
            if let Some(document) = document {
                pairs.push((story_from(&story)?, doc_from(&document)?, current != 0));
            }
        }
        Ok(pairs)
    }
}

impl Store {
    /// Resolve a pair's candidate when a membership for it was created
    /// outside the candidate queue (a direct human add): the same human
    /// decision accepts the candidate, recorded with the membership it
    /// in fact created, superseding any earlier rejection. No candidate,
    /// or an already accepted one, is a no-op. This keeps the pending
    /// queue honest: a member is never still proposed.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_membership_candidate_for_membership(
        &mut self,
        judgement_id: JudgementId,
        story: StoryId,
        document: DocumentId,
        role: MembershipRole,
        membership: MembershipId,
        decided_by: &str,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        let row: Option<(i64, String)> = tx
            .query_row(
                "SELECT candidate_id, review_state FROM story_membership_candidate
                 WHERE story_id = ?1 AND document_id = ?2",
                params![story_text(story), doc_text(document)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((candidate, state)) = row else {
            return Ok(());
        };
        if review_from(&state)? == ReviewState::Accepted {
            return Ok(());
        }
        let supersedes: Option<String> = tx
            .query_row(
                "SELECT judgement_id FROM story_membership_candidate_judgement
                 WHERE candidate_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [candidate],
                |row| row.get(0),
            )
            .optional()?;
        let candidate_id = MembershipCandidateId::from_stored(candidate)
            .ok_or_else(|| corrupt(format!("`{candidate}` is not a candidate id")))?;
        let judgement = MembershipCandidateJudgement::new(
            judgement_id,
            candidate_id,
            MembershipCandidateDecision::Accept,
            Some(role),
            Some(membership),
            decided_by,
            reason,
            supersedes.as_deref().map(judgement_from).transpose()?,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.execute(
            "INSERT INTO story_membership_candidate_judgement
                 (judgement_id, candidate_id, decision, role, membership_id,
                  decided_by, reason, supersedes_judgement_id, created_at)
             VALUES (?1, ?2, 'accept', ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                judgement_text(judgement.id()),
                candidate,
                role.as_str(),
                membership_text(membership),
                judgement.decided_by(),
                judgement.reason(),
                judgement.supersedes().map(judgement_text),
                now_ms,
            ],
        )?;
        tx.execute(
            "UPDATE story_membership_candidate SET review_state = 'accepted'
             WHERE candidate_id = ?1",
            [candidate],
        )?;
        tx.commit()?;
        Ok(())
    }
}
