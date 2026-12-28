//! Story persistence (DEC-006, DEC-018).
//!
//! Every write here carries the human judgement that decided it, inserted in the
//! same transaction: a story, membership or link without a judgement row cannot
//! exist (the foreign keys say so, not just the API). Rows are superseded, never
//! deleted — this module contains no DELETE.

use nie_domain::{
    BlockId, DocumentId, JudgementId, JudgementKind, MembershipId, MembershipRole,
    MembershipTarget, ReviewState, RevisionId, Story, StoryId, StoryJudgement, StoryLink,
    StoryLinkId, StoryLinkKind, StoryMembership,
};
use rusqlite::{params, OptionalExtension, Transaction};
use uuid::Uuid;

use crate::error::StoreError;
use crate::store::Store;

/// Where a stored block lives: its document, the revision its parse belongs
/// to, and its raw byte range in that revision (DEC-021, story-filtered
/// search resolves block memberships through this).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDocument {
    /// The document the block's revision belongs to.
    pub document_id: DocumentId,
    /// The revision the block was parsed from (may no longer be active).
    pub revision_id: RevisionId,
    /// Raw byte range in that revision.
    pub raw_start: i64,
    /// Raw byte range end.
    pub raw_end: i64,
}

/// One parsed block of a document's active revision, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBlock {
    /// Its stored identity (the parse that produced it owns the numbering).
    pub block_id: BlockId,
    /// Parent block, for inline children.
    pub parent_block_id: Option<BlockId>,
    /// Position among its siblings.
    pub ordinal: i64,
    /// Block type text (`heading`, `paragraph`, ...).
    pub block_type: String,
    /// Raw byte range in the revision.
    pub raw_start: i64,
    /// Raw byte range end.
    pub raw_end: i64,
}

pub(crate) fn corrupt(message: impl Into<String>) -> StoreError {
    StoreError::CorruptRow(message.into())
}

pub(crate) fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::InvalidStoryOperation(message.into())
}

pub(crate) fn story_text(id: StoryId) -> String {
    id.as_uuid().to_string()
}

pub(crate) fn story_from(text: &str) -> Result<StoryId, StoreError> {
    Uuid::parse_str(text)
        .map(StoryId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a story id")))
}

pub(crate) fn membership_text(id: MembershipId) -> String {
    id.as_uuid().to_string()
}

pub(crate) fn membership_from(text: &str) -> Result<MembershipId, StoreError> {
    Uuid::parse_str(text)
        .map(MembershipId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a membership id")))
}

fn link_text(id: StoryLinkId) -> String {
    id.as_uuid().to_string()
}

fn link_from(text: &str) -> Result<StoryLinkId, StoreError> {
    Uuid::parse_str(text)
        .map(StoryLinkId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a story link id")))
}

pub(crate) fn judgement_text(id: JudgementId) -> String {
    id.as_uuid().to_string()
}

pub(crate) fn judgement_from(text: &str) -> Result<JudgementId, StoreError> {
    Uuid::parse_str(text)
        .map(JudgementId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a judgement id")))
}

pub(crate) fn review_text(state: ReviewState) -> &'static str {
    match state {
        ReviewState::Unreviewed => "unreviewed",
        ReviewState::Accepted => "accepted",
        ReviewState::Rejected => "rejected",
        ReviewState::NeedsMoreEvidence => "needs_more_evidence",
    }
}

pub(crate) fn review_from(text: &str) -> Result<ReviewState, StoreError> {
    Ok(match text {
        "unreviewed" => ReviewState::Unreviewed,
        "accepted" => ReviewState::Accepted,
        "rejected" => ReviewState::Rejected,
        "needs_more_evidence" => ReviewState::NeedsMoreEvidence,
        other => return Err(corrupt(format!("unknown review state `{other}`"))),
    })
}

pub(crate) fn insert_judgement(
    tx: &Transaction<'_>,
    judgement: &StoryJudgement,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO story_judgement (judgement_id, kind, decided_by, reason, candidate_ref, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            judgement_text(judgement.id()),
            judgement.kind().as_str(),
            judgement.decided_by(),
            judgement.reason(),
            judgement.candidate_ref(),
            judgement.created_at_ms(),
        ],
    )?;
    Ok(())
}

fn insert_story(tx: &Transaction<'_>, story: &Story) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO story (story_id, canonical_label, description, review_state, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            story_text(story.id()),
            story.label(),
            story.description(),
            review_text(story.review_state()),
            story.created_at_ms(),
            story.updated_at_ms(),
        ],
    )?;
    Ok(())
}

fn require_story(tx: &Transaction<'_>, story: StoryId) -> Result<(), StoreError> {
    let found: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM story WHERE story_id = ?1",
            [story_text(story)],
            |row| row.get(0),
        )
        .optional()?;
    found.map(|_| ()).ok_or(StoreError::UnknownStory(story))
}

fn require_target(tx: &Transaction<'_>, target: MembershipTarget) -> Result<(), StoreError> {
    match target {
        MembershipTarget::Document(document) => {
            let found: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM document WHERE document_id = ?1",
                    [document.as_uuid().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            found
                .map(|_| ())
                .ok_or(StoreError::UnknownDocument(document))
        }
        MembershipTarget::Block(block) => {
            let found: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM parsed_block WHERE block_id = ?1",
                    [block.as_stored()],
                    |row| row.get(0),
                )
                .optional()?;
            found.map(|_| ()).ok_or(StoreError::UnknownBlock(block))
        }
    }
}

pub(crate) fn insert_membership(
    tx: &Transaction<'_>,
    membership: &StoryMembership,
) -> Result<(), StoreError> {
    require_story(tx, membership.story_id())?;
    require_target(tx, membership.target())?;
    let (document_id, block_id) = match membership.target() {
        MembershipTarget::Document(document) => (Some(document.as_uuid().to_string()), None),
        MembershipTarget::Block(block) => (None, Some(block.as_stored())),
    };
    tx.execute(
        "INSERT INTO story_membership
             (membership_id, story_id, document_id, block_id, role, judgement_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            membership_text(membership.id()),
            story_text(membership.story_id()),
            document_id,
            block_id,
            membership.role().as_str(),
            judgement_text(membership.judgement_id()),
            membership.created_at_ms(),
        ],
    )?;
    Ok(())
}

fn insert_link(tx: &Transaction<'_>, link: &StoryLink) -> Result<(), StoreError> {
    require_story(tx, link.story_a())?;
    require_story(tx, link.story_b())?;
    tx.execute(
        "INSERT INTO story_link (link_id, story_a, story_b, kind, judgement_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            link_text(link.id()),
            story_text(link.story_a()),
            story_text(link.story_b()),
            link.kind().as_str(),
            judgement_text(link.judgement_id()),
            link.created_at_ms(),
        ],
    )?;
    Ok(())
}

type MembershipRow = (
    String,
    String,
    Option<String>,
    Option<i64>,
    String,
    String,
    Option<String>,
    Option<String>,
    i64,
);

fn membership_from_row(row: MembershipRow) -> Result<StoryMembership, StoreError> {
    let (id, story, document, block, role, judgement, superseded_by, superseded_judgement, at) =
        row;
    let target = match (document, block) {
        (Some(document), None) => MembershipTarget::Document(
            Uuid::parse_str(&document)
                .map(DocumentId::from_uuid)
                .map_err(|_| corrupt(format!("`{document}` is not a document id")))?,
        ),
        (None, Some(block)) => MembershipTarget::Block(
            BlockId::from_stored(block)
                .ok_or_else(|| corrupt(format!("stored block id {block} is not positive")))?,
        ),
        _ => {
            return Err(corrupt(
                "a membership must target exactly one document or block",
            ))
        }
    };
    Ok(StoryMembership::from_stored(
        membership_from(&id)?,
        story_from(&story)?,
        target,
        MembershipRole::parse(&role)
            .ok_or_else(|| corrupt(format!("unregistered membership role `{role}`")))?,
        judgement_from(&judgement)?,
        superseded_by.as_deref().map(membership_from).transpose()?,
        superseded_judgement
            .as_deref()
            .map(judgement_from)
            .transpose()?,
        at,
    ))
}

const MEMBERSHIP_COLUMNS: &str = "membership_id, story_id, document_id, block_id, role, \
     judgement_id, superseded_by, superseded_by_judgement, created_at";

impl Store {
    /// Create a story by a recorded judgement, atomically.
    pub fn create_story(
        &mut self,
        story: &Story,
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        insert_judgement(&tx, judgement)?;
        insert_story(&tx, story)?;
        tx.commit()?;
        Ok(())
    }

    /// Accept a candidate: its story and first membership, created by the
    /// judgement in one transaction. This is the only candidate path (ST5).
    pub fn create_story_with_membership(
        &mut self,
        story: &Story,
        membership: &StoryMembership,
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        if membership.story_id() != story.id() {
            return Err(invalid("the membership belongs to a different story"));
        }
        let tx = self.connection.transaction()?;
        insert_judgement(&tx, judgement)?;
        insert_story(&tx, story)?;
        insert_membership(&tx, membership)?;
        tx.commit()?;
        Ok(())
    }

    /// Rename a story. The identity does not move (ST1); the judgement is recorded.
    pub fn rename_story(
        &mut self,
        story: StoryId,
        label: &str,
        judgement: &StoryJudgement,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        require_story(&tx, story)?;
        insert_judgement(&tx, judgement)?;
        tx.execute(
            "UPDATE story SET canonical_label = ?2, updated_at = ?3 WHERE story_id = ?1",
            params![story_text(story), label, now_ms],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Add a membership by a recorded judgement. The story and the target
    /// document/block must exist; the role is registered by construction (ST2).
    /// A target that is already a current member of the same story is
    /// refused (DEC-030) — change its role or remove it instead; the
    /// same target in another story stays allowed (ST3), and a removed
    /// (superseded) membership never blocks adding it again.
    pub fn add_membership(
        &mut self,
        membership: &StoryMembership,
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        require_story(&tx, membership.story_id())?;
        require_target(&tx, membership.target())?;
        let (document_id, block_id) = match membership.target() {
            MembershipTarget::Document(document) => (Some(document.as_uuid().to_string()), None),
            MembershipTarget::Block(block) => (None, Some(block.as_stored())),
        };
        let already: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM story_membership
                 WHERE story_id = ?1 AND superseded_by_judgement IS NULL
                   AND document_id IS ?2 AND block_id IS ?3",
                params![story_text(membership.story_id()), document_id, block_id],
                |row| row.get(0),
            )
            .optional()?;
        if already.is_some() {
            return Err(invalid(
                "this note or block is already a member of the story",
            ));
        }
        insert_judgement(&tx, judgement)?;
        insert_membership(&tx, membership)?;
        tx.commit()?;
        Ok(())
    }

    /// Merge two stories: both ids preserved, memberships unrewritten, one
    /// link created (ST6). A pair already merged (in either order) is refused.
    pub fn merge_stories(
        &mut self,
        link: &StoryLink,
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        require_story(&tx, link.story_a())?;
        require_story(&tx, link.story_b())?;
        let already: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM story_link
                 WHERE kind = 'merge' AND superseded_by_judgement IS NULL
                   AND ((story_a = ?1 AND story_b = ?2) OR (story_a = ?2 AND story_b = ?1))",
                params![story_text(link.story_a()), story_text(link.story_b())],
                |row| row.get(0),
            )
            .optional()?;
        if already.is_some() {
            return Err(invalid("these stories are already merged"));
        }
        insert_judgement(&tx, judgement)?;
        insert_link(&tx, link)?;
        tx.commit()?;
        Ok(())
    }

    /// Unmerge: supersede the link by a new judgement. Memberships and
    /// evidence are not touched (ST7).
    pub fn unmerge(
        &mut self,
        link: StoryLinkId,
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        let current: Option<Option<String>> = tx
            .query_row(
                "SELECT superseded_by_judgement FROM story_link WHERE link_id = ?1",
                [link_text(link)],
                |row| row.get(0),
            )
            .optional()?;
        match current {
            None => return Err(StoreError::UnknownStoryLink(link)),
            Some(Some(_)) => return Err(invalid("this link is already superseded")),
            Some(None) => {}
        }
        insert_judgement(&tx, judgement)?;
        tx.execute(
            "UPDATE story_link SET superseded_by_judgement = ?2 WHERE link_id = ?1",
            params![link_text(link), judgement_text(judgement.id())],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Split: create the new branch story and its link, re-create the moved
    /// memberships on it, and supersede the originals — one transaction,
    /// nothing deleted (ST8, ST9). `moved` pairs each superseded membership
    /// with its replacement on the new branch.
    pub fn split_story(
        &mut self,
        branch: &Story,
        link: &StoryLink,
        moved: &[(MembershipId, StoryMembership)],
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        if moved.is_empty() {
            return Err(invalid("a split must move at least one membership"));
        }
        let tx = self.connection.transaction()?;
        require_story(&tx, link.story_a())?;
        // The primary branch must keep at least one current membership.
        let current: i64 = tx.query_row(
            "SELECT COUNT(*) FROM story_membership
             WHERE story_id = ?1 AND superseded_by_judgement IS NULL",
            [story_text(link.story_a())],
            |row| row.get(0),
        )?;
        if current <= moved.len() as i64 {
            return Err(invalid(
                "a split must leave at least one membership on the primary branch",
            ));
        }
        for (old, _) in moved {
            let state: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT story_id, superseded_by_judgement FROM story_membership
                     WHERE membership_id = ?1",
                    [membership_text(*old)],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match state {
                None => return Err(StoreError::UnknownMembership(*old)),
                Some((owner, _)) if owner != story_text(link.story_a()) => {
                    return Err(invalid("a moved membership belongs to another story"));
                }
                Some((_, Some(_))) => {
                    return Err(invalid("a moved membership is already superseded"));
                }
                Some(_) => {}
            }
        }
        insert_judgement(&tx, judgement)?;
        insert_story(&tx, branch)?;
        insert_link(&tx, link)?;
        for (old, replacement) in moved {
            if replacement.story_id() != branch.id() {
                return Err(invalid("a replacement membership belongs to another story"));
            }
            insert_membership(&tx, replacement)?;
            tx.execute(
                "UPDATE story_membership
                 SET superseded_by = ?2, superseded_by_judgement = ?3
                 WHERE membership_id = ?1",
                params![
                    membership_text(*old),
                    membership_text(replacement.id()),
                    judgement_text(judgement.id()),
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Refine a document-level membership into block-level ones (ST11): the
    /// original is superseded by the judgement (pointing at the first
    /// replacement), never deleted.
    pub fn refine_membership(
        &mut self,
        original: MembershipId,
        replacements: &[StoryMembership],
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        if replacements.is_empty() {
            return Err(invalid("a refinement needs at least one block membership"));
        }
        let tx = self.connection.transaction()?;
        let state: Option<(Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT document_id, superseded_by_judgement FROM story_membership
                 WHERE membership_id = ?1",
                [membership_text(original)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match state {
            None => return Err(StoreError::UnknownMembership(original)),
            Some((None, _)) => {
                return Err(invalid("only a document-level membership can be refined"));
            }
            Some((_, Some(_))) => return Err(invalid("this membership is already superseded")),
            Some(_) => {}
        }
        insert_judgement(&tx, judgement)?;
        for replacement in replacements {
            if !matches!(replacement.target(), MembershipTarget::Block(_)) {
                return Err(invalid("a refinement target must be a block"));
            }
            insert_membership(&tx, replacement)?;
        }
        tx.execute(
            "UPDATE story_membership
             SET superseded_by = ?2, superseded_by_judgement = ?3
             WHERE membership_id = ?1",
            params![
                membership_text(original),
                membership_text(replacements[0].id()),
                judgement_text(judgement.id()),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Remove a membership (DEC-028): superseded by the judgement with no
    /// replacement. The row stays queryable as history; nothing is deleted.
    pub fn remove_membership(
        &mut self,
        membership: MembershipId,
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        let state: Option<Option<String>> = tx
            .query_row(
                "SELECT superseded_by_judgement FROM story_membership
                 WHERE membership_id = ?1",
                [membership_text(membership)],
                |row| row.get(0),
            )
            .optional()?;
        match state {
            None => return Err(StoreError::UnknownMembership(membership)),
            Some(Some(_)) => return Err(invalid("this membership is already superseded")),
            Some(None) => {}
        }
        insert_judgement(&tx, judgement)?;
        tx.execute(
            "UPDATE story_membership SET superseded_by_judgement = ?2
             WHERE membership_id = ?1",
            params![membership_text(membership), judgement_text(judgement.id()),],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Change a membership's role (DEC-028): the replacement carries the
    /// new role on the same story and target, the original is superseded
    /// pointing at it. The same role is refused, not recorded twice.
    pub fn change_membership_role(
        &mut self,
        original: MembershipId,
        replacement: &StoryMembership,
        judgement: &StoryJudgement,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        // (story, document, block, role, superseded_by_judgement)
        #[allow(clippy::type_complexity)]
        let state: Option<(String, Option<String>, Option<i64>, String, Option<String>)> = tx
            .query_row(
                "SELECT story_id, document_id, block_id, role, superseded_by_judgement
                 FROM story_membership WHERE membership_id = ?1",
                [membership_text(original)],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((story, document, block, role, superseded)) = state else {
            return Err(StoreError::UnknownMembership(original));
        };
        if superseded.is_some() {
            return Err(invalid("this membership is already superseded"));
        }
        if role == replacement.role().as_str() {
            return Err(invalid("the membership already has this role"));
        }
        let (replacement_document, replacement_block) = match replacement.target() {
            MembershipTarget::Document(document) => (Some(document.as_uuid().to_string()), None),
            MembershipTarget::Block(block) => (None, Some(block.as_stored())),
        };
        if story != story_text(replacement.story_id())
            || document != replacement_document
            || block != replacement_block
        {
            return Err(invalid("a role change keeps the same story and target"));
        }
        insert_judgement(&tx, judgement)?;
        insert_membership(&tx, replacement)?;
        tx.execute(
            "UPDATE story_membership
             SET superseded_by = ?2, superseded_by_judgement = ?3
             WHERE membership_id = ?1",
            params![
                membership_text(original),
                membership_text(replacement.id()),
                judgement_text(judgement.id()),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ---- reading ----------------------------------------------------------------------

    /// Every story, in creation order.
    pub fn stories(&self) -> Result<Vec<Story>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT story_id, canonical_label, description, review_state, created_at, updated_at
             FROM story ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut stories = Vec::new();
        for row in rows {
            let (id, label, description, review, created, updated) = row?;
            stories.push(Story::from_stored(
                story_from(&id)?,
                label,
                description,
                review_from(&review)?,
                created,
                updated,
            ));
        }
        Ok(stories)
    }

    /// One story by identity.
    pub fn story(&self, story: StoryId) -> Result<Option<Story>, StoreError> {
        Ok(self.stories()?.into_iter().find(|s| s.id() == story))
    }

    fn memberships_where(
        &self,
        clause: &str,
        value: rusqlite::types::Value,
        include_superseded: bool,
    ) -> Result<Vec<StoryMembership>, StoreError> {
        let current = if include_superseded {
            ""
        } else {
            " AND superseded_by_judgement IS NULL"
        };
        let mut statement = self.connection.prepare(&format!(
            "SELECT {MEMBERSHIP_COLUMNS} FROM story_membership
             WHERE {clause}{current} ORDER BY created_at, rowid"
        ))?;
        let rows = statement.query_map([value], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?;
        let mut memberships = Vec::new();
        for row in rows {
            memberships.push(membership_from_row(row?)?);
        }
        Ok(memberships)
    }

    /// A story's memberships; superseded ones only when asked (history).
    pub fn memberships_of(
        &self,
        story: StoryId,
        include_superseded: bool,
    ) -> Result<Vec<StoryMembership>, StoreError> {
        self.memberships_where(
            "story_id = ?1",
            story_text(story).into(),
            include_superseded,
        )
    }

    /// Current memberships naming a document. Empty means unreviewed or
    /// undecided — never evidence of absence (ST10).
    pub fn memberships_for_document(
        &self,
        document: DocumentId,
    ) -> Result<Vec<StoryMembership>, StoreError> {
        self.memberships_where(
            "document_id = ?1",
            document.as_uuid().to_string().into(),
            false,
        )
    }

    /// One membership by identity, superseded or not.
    pub fn membership(
        &self,
        membership: MembershipId,
    ) -> Result<Option<StoryMembership>, StoreError> {
        Ok(self
            .memberships_where(
                "membership_id = ?1",
                membership_text(membership).into(),
                true,
            )?
            .into_iter()
            .next())
    }

    /// Story links; superseded ones only when asked (history).
    pub fn story_links(&self, include_superseded: bool) -> Result<Vec<StoryLink>, StoreError> {
        let current = if include_superseded {
            ""
        } else {
            "WHERE superseded_by_judgement IS NULL"
        };
        let mut statement = self.connection.prepare(&format!(
            "SELECT link_id, story_a, story_b, kind, judgement_id, superseded_by_judgement, created_at
             FROM story_link {current} ORDER BY created_at, rowid"
        ))?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })?;
        let mut links = Vec::new();
        for row in rows {
            let (id, a, b, kind, judgement, superseded, at) = row?;
            links.push(StoryLink::from_stored(
                link_from(&id)?,
                story_from(&a)?,
                story_from(&b)?,
                StoryLinkKind::parse(&kind)
                    .ok_or_else(|| corrupt(format!("unknown story link kind `{kind}`")))?,
                judgement_from(&judgement)?,
                superseded.as_deref().map(judgement_from).transpose()?,
                at,
            ));
        }
        Ok(links)
    }

    /// The judgement records, oldest first. The audit trail of every story write.
    pub fn story_judgements(&self) -> Result<Vec<StoryJudgement>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT judgement_id, kind, decided_by, reason, candidate_ref, created_at
             FROM story_judgement ORDER BY created_at, rowid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut judgements = Vec::new();
        for row in rows {
            let (id, kind, decided_by, reason, candidate, at) = row?;
            judgements.push(
                StoryJudgement::new(
                    judgement_from(&id)?,
                    JudgementKind::parse(&kind)
                        .ok_or_else(|| corrupt(format!("unknown judgement kind `{kind}`")))?,
                    decided_by,
                    reason,
                    candidate,
                    at,
                )
                .map_err(|e| corrupt(format!("stored judgement is invalid: {e}")))?,
            );
        }
        Ok(judgements)
    }

    /// The parsed blocks of a document's active revision (its newest parse),
    /// in stored order. Empty when the active revision has no parse.
    pub fn blocks_of_document(&self, document: DocumentId) -> Result<Vec<StoredBlock>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT b.block_id, b.parent_block_id, b.ordinal, b.block_type, b.raw_start, b.raw_end
             FROM parsed_block b
             JOIN revision_parse p ON p.parse_id = b.parse_id
             JOIN document d ON d.active_revision_id = p.revision_id
             WHERE d.document_id = ?1
               AND p.parse_id = (SELECT MAX(p2.parse_id) FROM revision_parse p2
                                 WHERE p2.revision_id = d.active_revision_id)
             ORDER BY b.block_id",
        )?;
        let rows = statement.query_map([document.as_uuid().to_string()], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut blocks = Vec::new();
        for row in rows {
            let (id, parent, ordinal, block_type, start, end) = row?;
            blocks.push(StoredBlock {
                block_id: BlockId::from_stored(id)
                    .ok_or_else(|| corrupt(format!("stored block id {id} is not positive")))?,
                parent_block_id: parent.and_then(BlockId::from_stored),
                ordinal,
                block_type,
                raw_start: start,
                raw_end: end,
            });
        }
        Ok(blocks)
    }

    /// The document, revision and raw range a stored block belongs to, for
    /// resolving block memberships (DEC-021). `None` when the block is unknown.
    pub fn block_document(&self, block: BlockId) -> Result<Option<BlockDocument>, StoreError> {
        let row = self
            .connection
            .query_row(
                "SELECT r.document_id, p.revision_id, b.raw_start, b.raw_end
                 FROM parsed_block b
                 JOIN revision_parse p ON p.parse_id = b.parse_id
                 JOIN revision r ON r.revision_id = p.revision_id
                 WHERE b.block_id = ?1",
                [block.as_stored()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((document, revision, raw_start, raw_end)) = row else {
            return Ok(None);
        };
        let parse_uuid = |text: &str| {
            Uuid::parse_str(text).map_err(|_| corrupt(format!("stored id `{text}` is not a uuid")))
        };
        Ok(Some(BlockDocument {
            document_id: DocumentId::from_uuid(parse_uuid(&document)?),
            revision_id: RevisionId::from_uuid(parse_uuid(&revision)?),
            raw_start,
            raw_end,
        }))
    }
}
