use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use nie_app::{AppError, JobError, SettingsError, StoreError, WorkspaceError};
use serde_json::{json, Value};

/// An error the page can show: a status, a stable code, a message, and sometimes the field.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub field: Option<&'static str>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            field: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "bad_request", message)
    }

    pub fn body(&self) -> Value {
        let mut error = json!({ "code": self.code, "message": self.message });
        if let Some(field) = self.field {
            error["field"] = json!(field);
        }
        json!({ "error": error })
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}

impl From<WorkspaceError> for ApiError {
    fn from(error: WorkspaceError) -> Self {
        let message = error.to_string();
        match error {
            WorkspaceError::Locked { .. } => Self::new(StatusCode::CONFLICT, "locked", message),
            WorkspaceError::Settings(SettingsError::Invalid { field, .. }) => Self {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message,
                field: Some(field),
            },
            WorkspaceError::Settings(_) => Self::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "settings_unusable",
                message,
            ),
            WorkspaceError::App(AppError::NotADirectory(_) | AppError::NonUtf8Path(_)) => {
                Self::new(StatusCode::BAD_REQUEST, "not_a_directory", message)
            }
            WorkspaceError::App(ref app) if app.is_vault_overlap() => {
                Self::new(StatusCode::BAD_REQUEST, "vault_overlaps_data", message)
            }
            WorkspaceError::App(ref app) if app.is_vault_missing() => {
                Self::new(StatusCode::CONFLICT, "vault_missing", message)
            }
            WorkspaceError::App(ref app) if app.is_vault_not_directory() => {
                Self::new(StatusCode::BAD_REQUEST, "not_a_directory", message)
            }
            WorkspaceError::App(AppError::Story(_)) => Self {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message,
                field: None,
            },
            WorkspaceError::App(AppError::Store(StoreError::UnknownStory(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_story", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownEntity(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_entity", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownMotif(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_motif", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownSource(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_source", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownRelationType(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_relation_type", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::InvalidSearchFilter(_))) => Self {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message,
                field: None,
            },
            WorkspaceError::App(AppError::Store(StoreError::UnknownDocument(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_document", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownBlock(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_block", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownMembership(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_membership", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownStoryLink(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_story_link", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::InvalidStoryOperation(_))) => {
                Self::new(StatusCode::CONFLICT, "story_conflict", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownMembershipCandidate(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_candidate", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownEntityCandidate(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_entity_candidate", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownRelationCandidate(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_relation_candidate", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::InvalidEntityOperation(_))) => {
                Self::new(StatusCode::CONFLICT, "entity_conflict", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownEntityLink(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_entity_link", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownMention(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_mention", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownMotifLink(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_motif_link", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownOccurrence(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_occurrence", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownMotifCandidate(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_motif_candidate", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownRelation(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_relation", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownRelationLink(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_relation_link", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::UnknownRelationEvidence(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_relation_evidence", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::InvalidRelationOperation(_))) => {
                Self::new(StatusCode::CONFLICT, "relation_conflict", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::InvalidMotifOperation(_))) => {
                Self::new(StatusCode::CONFLICT, "motif_conflict", message)
            }
            WorkspaceError::App(AppError::Entity(_)) => Self {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message,
                field: None,
            },
            WorkspaceError::App(AppError::Store(StoreError::UnknownHypothesis(_))) => {
                Self::new(StatusCode::NOT_FOUND, "unknown_hypothesis", message)
            }
            WorkspaceError::App(AppError::Store(StoreError::InvalidContinuityOperation(_))) => {
                Self::new(StatusCode::CONFLICT, "hypothesis_conflict", message)
            }
            WorkspaceError::App(_) => {
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
            }
            WorkspaceError::Job(JobError::AlreadyRunning) => {
                Self::new(StatusCode::CONFLICT, "already_running", message)
            }
            WorkspaceError::Job(JobError::NotRunning) => {
                Self::new(StatusCode::CONFLICT, "not_running", message)
            }
            WorkspaceError::Job(JobError::NotPaused) => {
                Self::new(StatusCode::CONFLICT, "not_paused", message)
            }
            WorkspaceError::ModelUnavailable { code, .. } => Self::new(
                if code == "no_model" {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_GATEWAY
                },
                code,
                message,
            ),
            WorkspaceError::NoActiveVault => Self::new(StatusCode::CONFLICT, "no_vault", message),
            WorkspaceError::FolderStillExists(_) => {
                Self::new(StatusCode::CONFLICT, "folder_still_exists", message)
            }
        }
    }
}
