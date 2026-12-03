use std::fmt;
use uuid::Uuid;

macro_rules! id_type {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(Uuid);

        impl $name {
            /// Wrap an existing UUID. Generation belongs to the layer that owns randomness
            /// (ingest or storage), not to the domain.
            pub fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// The underlying UUID.
            pub fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

id_type!(
    /// Logical identity of a source file across its life (contract §5).
    /// Never changes once assigned; a path is not an identity.
    DocumentId
);
id_type!(
    /// Identity of one distinct byte content observed for a document. Immutable.
    RevisionId
);
id_type!(
    /// Identity of a configured source root (a vault folder). Paths are stored relative to
    /// it, so moving the folder on disk does not change any document's identity.
    SourceRootId
);
