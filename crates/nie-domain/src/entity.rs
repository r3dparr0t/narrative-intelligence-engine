//! Entity and relation candidates (DEC-023, DATA_MODEL §2.4–§3.1).
//!
//! A mention is not an entity and a relation candidate is not a relation:
//! deterministic signals (wikilinks, frontmatter) and a model only ever
//! *propose*, carrying exact source evidence, and a recorded human
//! judgement accepts. Nothing here is ever deleted; a rejected candidate
//! stays rejected and does not resurface.

use crate::{
    EntityCandidateId, EntityId, JudgementId, RelationCandidateId, RelationId, ReviewState,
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
}

impl ProposalSource {
    /// Stable text for persistence and the API.
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalSource::Wikilink => "wikilink",
            ProposalSource::Frontmatter => "frontmatter",
            ProposalSource::Model => "model",
            ProposalSource::Recurrence => "recurrence",
        }
    }

    /// Inverse of [`ProposalSource::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "wikilink" => Some(ProposalSource::Wikilink),
            "frontmatter" => Some(ProposalSource::Frontmatter),
            "model" => Some(ProposalSource::Model),
            "recurrence" => Some(ProposalSource::Recurrence),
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
