//! Entity and relation candidates (DEC-023, DATA_MODEL §2.4–§3.1).
//!
//! A mention is not an entity and a relation candidate is not a relation:
//! deterministic signals (wikilinks, frontmatter) and a model only ever
//! *propose*, carrying exact source evidence, and a recorded human
//! judgement accepts. Nothing here is ever deleted; a rejected candidate
//! stays rejected and does not resurface.

use crate::{
    EntityCandidateId, EntityId, EntityLinkId, JudgementId, RelationCandidateId, RelationId,
    RelationLinkId, ReviewState,
};

/// Why an entity or relation record could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EntityError {
    /// A name a human can read is required.
    #[error("an entity name must not be empty")]
    EmptyName,
    /// A relation predicate a human can read is required.
    #[error("a relation predicate must not be empty")]
    EmptyPredicate,
    /// A judgement needs a named human; an anonymous decision is not a judgement.
    #[error("a judgement must name who decided")]
    AnonymousJudgement,
    /// A link needs two different records.
    #[error("a link needs two different records")]
    SameRecord,
}

/// The registered entity kinds (DATA_MODEL §2.4). The set may grow by
/// decision; it is never free text. `Unknown` is what deterministic
/// signals propose when nothing in the source says what a name is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityKind {
    /// A character in a story world.
    Character,
    /// A real person.
    Person,
    /// A place.
    Place,
    /// An organization.
    Organization,
    /// An object.
    Object,
    /// An event.
    Event,
    /// A concept.
    Concept,
    /// A motif named as an entity. Motif candidates proper are their
    /// own records (DEC-024); this kind remains for a name the author
    /// judges an entity of motif kind.
    Motif,
    /// A document's world or setting as a whole.
    DocumentWorld,
    /// The source names something without saying what it is.
    Unknown,
}

impl EntityKind {
    /// Every registered kind, in registry order.
    pub const ALL: [EntityKind; 10] = [
        EntityKind::Character,
        EntityKind::Person,
        EntityKind::Place,
        EntityKind::Organization,
        EntityKind::Object,
        EntityKind::Event,
        EntityKind::Concept,
        EntityKind::Motif,
        EntityKind::DocumentWorld,
        EntityKind::Unknown,
    ];

    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            EntityKind::Character => "character",
            EntityKind::Person => "person",
            EntityKind::Place => "place",
            EntityKind::Organization => "organization",
            EntityKind::Object => "object",
            EntityKind::Event => "event",
            EntityKind::Concept => "concept",
            EntityKind::Motif => "motif",
            EntityKind::DocumentWorld => "document-world",
            EntityKind::Unknown => "unknown",
        }
    }

    /// Inverse of [`EntityKind::as_str`]; anything unregistered is refused.
    pub fn parse(text: &str) -> Option<Self> {
        EntityKind::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }
}

/// What proposed a candidate or a mention: explicit source structure, or a
/// model. Provenance kind is not confidence (DATA_MODEL §3.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProposalSource {
    /// A wikilink or embed target names it.
    Wikilink,
    /// A frontmatter value under an entity key names it.
    Frontmatter,
    /// A model proposed it, with evidence the source had to confirm.
    Model,
    /// A phrase recurred across documents (motif candidates, DEC-024).
    Recurrence,
    /// A split created the candidate already accepted (DEC-029): the
    /// author named the new record while moving evidence onto it, so
    /// later extraction absorbs into it instead of re-proposing it.
    Split,
}

impl ProposalSource {
    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalSource::Wikilink => "wikilink",
            ProposalSource::Frontmatter => "frontmatter",
            ProposalSource::Model => "model",
            ProposalSource::Recurrence => "recurrence",
            ProposalSource::Split => "split",
        }
    }

    /// Inverse of [`ProposalSource::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "wikilink" => Some(ProposalSource::Wikilink),
            "frontmatter" => Some(ProposalSource::Frontmatter),
            "model" => Some(ProposalSource::Model),
            "recurrence" => Some(ProposalSource::Recurrence),
            "split" => Some(ProposalSource::Split),
            _ => None,
        }
    }
}

/// What a human decided about an entity or relation candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CandidateDecision {
    /// The candidate becomes an accepted record.
    Accept,
    /// The candidate is not a record; it does not resurface.
    Reject,
}

impl CandidateDecision {
    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateDecision::Accept => "accept",
            CandidateDecision::Reject => "reject",
        }
    }

    /// Inverse of [`CandidateDecision::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "accept" => Some(CandidateDecision::Accept),
            "reject" => Some(CandidateDecision::Reject),
            _ => None,
        }
    }

    /// The candidate's review state once this decision is current.
    pub fn review_state(self) -> ReviewState {
        match self {
            CandidateDecision::Accept => ReviewState::Accepted,
            CandidateDecision::Reject => ReviewState::Rejected,
        }
    }
}

/// An accepted entity: created only by a recorded human judgement on a
/// candidate. The label is the source form the author accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    id: EntityId,
    label: String,
    kind: EntityKind,
}

impl Entity {
    /// An entity as accepted. The label must be readable.
    pub fn new(
        id: EntityId,
        label: impl Into<String>,
        kind: EntityKind,
    ) -> Result<Self, EntityError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(EntityError::EmptyName);
        }
        Ok(Self { id, label, kind })
    }

    /// The stable identity.
    pub fn id(&self) -> EntityId {
        self.id
    }
    /// The accepted label, in its source form.
    pub fn label(&self) -> &str {
        &self.label
    }
    /// Its registered kind.
    pub fn kind(&self) -> EntityKind {
        self.kind
    }
}

/// An accepted relation between two named entities. The predicate is the
/// label the author accepted (possibly edited from the model's wording);
/// it is a candidate label made record by judgement, not a registered
/// relation type (DEC-023).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
    id: RelationId,
    subject: String,
    predicate: String,
    object: String,
}

impl Relation {
    /// A relation as accepted. Every part must be readable.
    pub fn new(
        id: RelationId,
        subject: impl Into<String>,
        predicate: impl Into<String>,
        object: impl Into<String>,
    ) -> Result<Self, EntityError> {
        let subject = subject.into();
        let predicate = predicate.into();
        let object = object.into();
        if subject.trim().is_empty() || object.trim().is_empty() {
            return Err(EntityError::EmptyName);
        }
        if predicate.trim().is_empty() {
            return Err(EntityError::EmptyPredicate);
        }
        Ok(Self {
            id,
            subject,
            predicate,
            object,
        })
    }

    /// The stable identity.
    pub fn id(&self) -> RelationId {
        self.id
    }
    /// The subject's name, in source form.
    pub fn subject(&self) -> &str {
        &self.subject
    }
    /// The accepted predicate label.
    pub fn predicate(&self) -> &str {
        &self.predicate
    }
    /// The object's name, in source form.
    pub fn object(&self) -> &str {
        &self.object
    }
}

/// One recorded human decision about an entity candidate: who, when, why,
/// the kind chosen on acceptance, the entity it created, and the
/// judgement it superseded when the decision changed (DEC-019 pattern).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityCandidateJudgement {
    id: JudgementId,
    candidate_id: EntityCandidateId,
    decision: CandidateDecision,
    kind: Option<EntityKind>,
    entity_id: Option<EntityId>,
    decided_by: String,
    reason: Option<String>,
    supersedes: Option<JudgementId>,
    created_at_ms: i64,
}

impl EntityCandidateJudgement {
    /// Record a decision. The human must be named.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: JudgementId,
        candidate_id: EntityCandidateId,
        decision: CandidateDecision,
        kind: Option<EntityKind>,
        entity_id: Option<EntityId>,
        decided_by: impl Into<String>,
        reason: Option<String>,
        supersedes: Option<JudgementId>,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(EntityError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            candidate_id,
            decision,
            kind,
            entity_id,
            decided_by,
            reason,
            supersedes,
            created_at_ms: now_ms,
        })
    }

    /// The judgement's identity.
    pub fn id(&self) -> JudgementId {
        self.id
    }
    /// The candidate it decided.
    pub fn candidate_id(&self) -> EntityCandidateId {
        self.candidate_id
    }
    /// Accept or reject.
    pub fn decision(&self) -> CandidateDecision {
        self.decision
    }
    /// The kind chosen on acceptance.
    pub fn kind(&self) -> Option<EntityKind> {
        self.kind
    }
    /// The entity acceptance created.
    pub fn entity_id(&self) -> Option<EntityId> {
        self.entity_id
    }
    /// Who decided.
    pub fn decided_by(&self) -> &str {
        &self.decided_by
    }
    /// Why, when the human said.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    /// The judgement this one superseded, when the decision changed.
    pub fn supersedes(&self) -> Option<JudgementId> {
        self.supersedes
    }
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}

/// One recorded human decision about a relation candidate: who, when, why,
/// the predicate label accepted (possibly edited), the relation it
/// created, and the judgement it superseded (DEC-019 pattern).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationCandidateJudgement {
    id: JudgementId,
    candidate_id: RelationCandidateId,
    decision: CandidateDecision,
    predicate: Option<String>,
    relation_id: Option<RelationId>,
    decided_by: String,
    reason: Option<String>,
    supersedes: Option<JudgementId>,
    created_at_ms: i64,
}

impl RelationCandidateJudgement {
    /// Record a decision. The human must be named.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: JudgementId,
        candidate_id: RelationCandidateId,
        decision: CandidateDecision,
        predicate: Option<String>,
        relation_id: Option<RelationId>,
        decided_by: impl Into<String>,
        reason: Option<String>,
        supersedes: Option<JudgementId>,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(EntityError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            candidate_id,
            decision,
            predicate,
            relation_id,
            decided_by,
            reason,
            supersedes,
            created_at_ms: now_ms,
        })
    }

    /// The judgement's identity.
    pub fn id(&self) -> JudgementId {
        self.id
    }
    /// The candidate it decided.
    pub fn candidate_id(&self) -> RelationCandidateId {
        self.candidate_id
    }
    /// Accept or reject.
    pub fn decision(&self) -> CandidateDecision {
        self.decision
    }
    /// The predicate label accepted, when accepted.
    pub fn predicate(&self) -> Option<&str> {
        self.predicate.as_deref()
    }
    /// The relation acceptance created.
    pub fn relation_id(&self) -> Option<RelationId> {
        self.relation_id
    }
    /// Who decided.
    pub fn decided_by(&self) -> &str {
        &self.decided_by
    }
    /// Why, when the human said.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    /// The judgement this one superseded, when the decision changed.
    pub fn supersedes(&self) -> Option<JudgementId> {
        self.supersedes
    }
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}

/// What kind of entity link joins two accepted entities (DEC-029),
/// mirroring story links (DEC-006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityLinkKind {
    /// The two entities are one thing under two names or kinds. Both
    /// ids, labels, kinds and evidence survive; reading (search
    /// filtering, DEC-027) treats the merged group as one.
    Merge,
    /// `entity_b` split off `entity_a`, which kept the original
    /// identity; selected mentions moved to the fresh record.
    Split,
}

impl EntityLinkKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            EntityLinkKind::Merge => "merge",
            EntityLinkKind::Split => "split",
        }
    }

    /// Inverse of [`EntityLinkKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "merge" => Some(EntityLinkKind::Merge),
            "split" => Some(EntityLinkKind::Split),
            _ => None,
        }
    }
}

/// A merge or split link between two accepted entities, created by one
/// judgement. Unmerging supersedes the link; it never rewrites
/// mentions or evidence (DEC-029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityLink {
    id: EntityLinkId,
    entity_a: EntityId,
    entity_b: EntityId,
    kind: EntityLinkKind,
    judgement_id: JudgementId,
    superseded_by_judgement: Option<JudgementId>,
    created_at_ms: i64,
}

impl EntityLink {
    /// A current link created by `judgement_id`.
    pub fn new(
        id: EntityLinkId,
        entity_a: EntityId,
        entity_b: EntityId,
        kind: EntityLinkKind,
        judgement_id: JudgementId,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        if entity_a == entity_b {
            return Err(EntityError::SameRecord);
        }
        Ok(Self {
            id,
            entity_a,
            entity_b,
            kind,
            judgement_id,
            superseded_by_judgement: None,
            created_at_ms: now_ms,
        })
    }

    /// Rebuild a stored link.
    pub fn from_stored(
        id: EntityLinkId,
        entity_a: EntityId,
        entity_b: EntityId,
        kind: EntityLinkKind,
        judgement_id: JudgementId,
        superseded_by_judgement: Option<JudgementId>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id,
            entity_a,
            entity_b,
            kind,
            judgement_id,
            superseded_by_judgement,
            created_at_ms,
        }
    }

    /// The link's identity.
    pub fn id(&self) -> EntityLinkId {
        self.id
    }
    /// First entity (for a split: the branch that kept the original identity).
    pub fn entity_a(&self) -> EntityId {
        self.entity_a
    }
    /// Second entity (for a split: the fresh identity).
    pub fn entity_b(&self) -> EntityId {
        self.entity_b
    }
    /// Merge or split.
    pub fn kind(&self) -> EntityLinkKind {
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

/// What kind of entity decision a merge/split judgement records
/// (DEC-029).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityJudgementKind {
    /// Two entities were merged (linked).
    Merge,
    /// A merge link was superseded.
    Unmerge,
    /// Selected mentions moved onto a fresh entity.
    Split,
}

impl EntityJudgementKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            EntityJudgementKind::Merge => "merge",
            EntityJudgementKind::Unmerge => "unmerge",
            EntityJudgementKind::Split => "split",
        }
    }

    /// Inverse of [`EntityJudgementKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "merge" => Some(EntityJudgementKind::Merge),
            "unmerge" => Some(EntityJudgementKind::Unmerge),
            "split" => Some(EntityJudgementKind::Split),
            _ => None,
        }
    }
}

/// One recorded human merge/unmerge/split decision about accepted
/// entities (DEC-029): who decided, when, and why. Beside
/// [`EntityCandidateJudgement`] in shape; candidate acceptance stays
/// that record's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityJudgement {
    id: JudgementId,
    kind: EntityJudgementKind,
    decided_by: String,
    reason: Option<String>,
    created_at_ms: i64,
}

impl EntityJudgement {
    /// Record a decision. The human must be named.
    pub fn new(
        id: JudgementId,
        kind: EntityJudgementKind,
        decided_by: impl Into<String>,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(EntityError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            kind,
            decided_by,
            reason,
            created_at_ms: now_ms,
        })
    }

    /// The judgement's identity.
    pub fn id(&self) -> JudgementId {
        self.id
    }
    /// What was decided.
    pub fn kind(&self) -> EntityJudgementKind {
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
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}

/// What kind of relation link joins two accepted relations (DEC-032),
/// mirroring entity links (DEC-029).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelationLinkKind {
    /// The two relations are one fact under variant subject,
    /// predicate or object wordings. Both ids, triples and evidence
    /// survive; reading (the relation-type search filter, DEC-031)
    /// treats the merged group as one, and the two predicates are
    /// synonyms everywhere for that filter (DEC-032 amendment,
    /// 2026-12-29) until the link is superseded by an unmerge.
    Merge,
    /// `relation_b` split off `relation_a`, which kept the original
    /// identity; selected evidence moved to the fresh record.
    Split,
}

impl RelationLinkKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            RelationLinkKind::Merge => "merge",
            RelationLinkKind::Split => "split",
        }
    }

    /// Inverse of [`RelationLinkKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "merge" => Some(RelationLinkKind::Merge),
            "split" => Some(RelationLinkKind::Split),
            _ => None,
        }
    }
}

/// A merge or split link between two accepted relations, created by
/// one judgement. Unmerging supersedes the link; it never rewrites
/// triples or evidence (DEC-032).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationLink {
    id: RelationLinkId,
    relation_a: RelationId,
    relation_b: RelationId,
    kind: RelationLinkKind,
    judgement_id: JudgementId,
    superseded_by_judgement: Option<JudgementId>,
    created_at_ms: i64,
}

impl RelationLink {
    /// A current link created by `judgement_id`.
    pub fn new(
        id: RelationLinkId,
        relation_a: RelationId,
        relation_b: RelationId,
        kind: RelationLinkKind,
        judgement_id: JudgementId,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        if relation_a == relation_b {
            return Err(EntityError::SameRecord);
        }
        Ok(Self {
            id,
            relation_a,
            relation_b,
            kind,
            judgement_id,
            superseded_by_judgement: None,
            created_at_ms: now_ms,
        })
    }

    /// Rebuild a stored link.
    pub fn from_stored(
        id: RelationLinkId,
        relation_a: RelationId,
        relation_b: RelationId,
        kind: RelationLinkKind,
        judgement_id: JudgementId,
        superseded_by_judgement: Option<JudgementId>,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id,
            relation_a,
            relation_b,
            kind,
            judgement_id,
            superseded_by_judgement,
            created_at_ms,
        }
    }

    /// The link's identity.
    pub fn id(&self) -> RelationLinkId {
        self.id
    }
    /// First relation (for a split: the branch that kept the original identity).
    pub fn relation_a(&self) -> RelationId {
        self.relation_a
    }
    /// Second relation (for a split: the fresh identity).
    pub fn relation_b(&self) -> RelationId {
        self.relation_b
    }
    /// Merge or split.
    pub fn kind(&self) -> RelationLinkKind {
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

/// What kind of relation decision a merge/split judgement records
/// (DEC-032).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelationJudgementKind {
    /// Two relations were merged (linked).
    Merge,
    /// A merge link was superseded.
    Unmerge,
    /// Selected evidence moved onto a fresh relation.
    Split,
}

impl RelationJudgementKind {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            RelationJudgementKind::Merge => "merge",
            RelationJudgementKind::Unmerge => "unmerge",
            RelationJudgementKind::Split => "split",
        }
    }

    /// Inverse of [`RelationJudgementKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "merge" => Some(RelationJudgementKind::Merge),
            "unmerge" => Some(RelationJudgementKind::Unmerge),
            "split" => Some(RelationJudgementKind::Split),
            _ => None,
        }
    }
}

/// One recorded human merge/unmerge/split decision about accepted
/// relations (DEC-032): who decided, when, and why. Beside
/// [`RelationCandidateJudgement`] in shape; candidate acceptance
/// stays that record's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationJudgement {
    id: JudgementId,
    kind: RelationJudgementKind,
    decided_by: String,
    reason: Option<String>,
    created_at_ms: i64,
}

impl RelationJudgement {
    /// Record a decision. The human must be named.
    pub fn new(
        id: JudgementId,
        kind: RelationJudgementKind,
        decided_by: impl Into<String>,
        reason: Option<String>,
        now_ms: i64,
    ) -> Result<Self, EntityError> {
        let decided_by = decided_by.into();
        if decided_by.trim().is_empty() {
            return Err(EntityError::AnonymousJudgement);
        }
        Ok(Self {
            id,
            kind,
            decided_by,
            reason,
            created_at_ms: now_ms,
        })
    }

    /// The judgement's identity.
    pub fn id(&self) -> JudgementId {
        self.id
    }
    /// What was decided.
    pub fn kind(&self) -> RelationJudgementKind {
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
    /// When it was decided (Unix ms).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }
}
