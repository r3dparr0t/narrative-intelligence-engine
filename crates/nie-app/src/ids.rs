use nie_domain::{
    DocumentId, EntityId, EntityLinkId, JudgementId, MembershipId, MotifId, MotifLinkId,
    RelationId, RelationLinkId, RevisionId, SourceRootId, StoryId, StoryLinkId,
};
use nie_ingest::IdGenerator;
use uuid::Uuid;

/// Everything that needs fresh ids: documents, revisions, and source roots.
pub trait AppIds: IdGenerator + Send {
    /// A new `SourceRootId`.
    fn source_root_id(&mut self) -> SourceRootId;
    /// A new `StoryId`.
    fn story_id(&mut self) -> StoryId {
        StoryId::from_uuid(Uuid::new_v4())
    }
    /// A new `MembershipId`.
    fn membership_id(&mut self) -> MembershipId {
        MembershipId::from_uuid(Uuid::new_v4())
    }
    /// A new `StoryLinkId`.
    fn story_link_id(&mut self) -> StoryLinkId {
        StoryLinkId::from_uuid(Uuid::new_v4())
    }
    /// A new `JudgementId`.
    fn judgement_id(&mut self) -> JudgementId {
        JudgementId::from_uuid(Uuid::new_v4())
    }
    /// A new `EntityId`.
    fn entity_id(&mut self) -> EntityId {
        EntityId::from_uuid(Uuid::new_v4())
    }
    /// A new `RelationId`.
    fn relation_id(&mut self) -> RelationId {
        RelationId::from_uuid(Uuid::new_v4())
    }
    /// A new `MotifId`.
    fn motif_id(&mut self) -> MotifId {
        MotifId::from_uuid(Uuid::new_v4())
    }
    /// A new `EntityLinkId`.
    fn entity_link_id(&mut self) -> EntityLinkId {
        EntityLinkId::from_uuid(Uuid::new_v4())
    }
    /// A new `MotifLinkId`.
    fn motif_link_id(&mut self) -> MotifLinkId {
        MotifLinkId::from_uuid(Uuid::new_v4())
    }
    /// A new `RelationLinkId`.
    fn relation_link_id(&mut self) -> RelationLinkId {
        RelationLinkId::from_uuid(Uuid::new_v4())
    }

    /// This id source as the plain generator the identity step takes. (Trait-object upcasting
    /// is not available at the workspace's minimum Rust version, so it is spelled out.)
    fn as_generator(&mut self) -> &mut dyn IdGenerator;
}

/// Random (version 4) ids. Randomness lives here, at the edge, never in the domain.
#[derive(Debug, Clone, Copy, Default)]
pub struct RandomIds;

impl IdGenerator for RandomIds {
    fn document_id(&mut self) -> DocumentId {
        DocumentId::from_uuid(Uuid::new_v4())
    }
    fn revision_id(&mut self) -> RevisionId {
        RevisionId::from_uuid(Uuid::new_v4())
    }
}

impl AppIds for RandomIds {
    fn source_root_id(&mut self) -> SourceRootId {
        SourceRootId::from_uuid(Uuid::new_v4())
    }
    fn story_id(&mut self) -> StoryId {
        StoryId::from_uuid(Uuid::new_v4())
    }
    fn membership_id(&mut self) -> MembershipId {
        MembershipId::from_uuid(Uuid::new_v4())
    }
    fn story_link_id(&mut self) -> StoryLinkId {
        StoryLinkId::from_uuid(Uuid::new_v4())
    }
    fn judgement_id(&mut self) -> JudgementId {
        JudgementId::from_uuid(Uuid::new_v4())
    }
    fn entity_id(&mut self) -> EntityId {
        EntityId::from_uuid(Uuid::new_v4())
    }
    fn relation_id(&mut self) -> RelationId {
        RelationId::from_uuid(Uuid::new_v4())
    }

    fn as_generator(&mut self) -> &mut dyn IdGenerator {
        self
    }
}
