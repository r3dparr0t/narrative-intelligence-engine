use nie_domain::{DocumentId, RevisionId, SourceRootId};
use nie_ingest::IdGenerator;
use uuid::Uuid;

/// Everything that needs fresh ids: documents, revisions, and source roots.
pub trait AppIds: IdGenerator + Send {
    /// A new `SourceRootId`.
    fn source_root_id(&mut self) -> SourceRootId;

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

    fn as_generator(&mut self) -> &mut dyn IdGenerator {
        self
    }
}
