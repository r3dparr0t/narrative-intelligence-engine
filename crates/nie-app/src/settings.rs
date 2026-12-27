use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use nie_domain::SourceRootId;
use nie_ollama::normalize_address;
use serde_json::{json, Value};
use uuid::Uuid;

/// The newest settings file version this build writes and understands.
const FILE_VERSION: u64 = 1;

/// The longest model name accepted. Real names are far shorter.
const MAX_MODEL_LEN: usize = 200;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The port the local server uses unless the user changes it.
pub const DEFAULT_PORT: u16 = 7878;

/// The lowest port a user may choose (below this, ports are privileged).
pub const MIN_PORT: u16 = 1024;

/// Name of the settings file inside NIE's data directory.
pub const SETTINGS_FILE: &str = "settings.json";

/// The interface language (PRODUCT_REQUIREMENTS UI-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// English, left to right.
    English,
    /// Persian, right to left.
    Persian,
}

impl Language {
    /// The language code used in the settings file and on the page: `en` or `fa`.
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Persian => "fa",
        }
    }

    /// Inverse of [`Language::code`].
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "en" => Some(Language::English),
            "fa" => Some(Language::Persian),
            _ => None,
        }
    }
}

/// What the user chose about Ollama (PRODUCT_REQUIREMENTS UI-4, UI-7a).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OllamaSettings {
    /// An address the user set explicitly. `None` means "find it automatically".
    pub address: Option<String>,
    /// The chosen generation model (extraction). `None` means none chosen yet.
    pub model: Option<String>,
    /// The chosen embedding model (semantic retrieval, DEC-025),
    /// separate from the generation model: embedding is a different
    /// job, and a good multilingual embedding model is usually not a
    /// chat model. `None` means semantic retrieval is not set up;
    /// there is deliberately no default, because the author picks the
    /// model whose Persian quality they trust.
    pub embedding_model: Option<String>,
}

/// The user's settings (PRODUCT_REQUIREMENTS UI-7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The interface language. `None` follows the browser until the user chooses.
    pub language: Option<Language>,
    /// The port the local server listens on.
    pub port: u16,
    /// Ollama choices.
    pub ollama: OllamaSettings,
    /// The vault the user is working with.
    pub active_vault: Option<SourceRootId>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            port: DEFAULT_PORT,
            ollama: OllamaSettings::default(),
            active_vault: None,
        }
    }
}

/// Why settings could not be read, checked or written.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// A value is not allowed.
    #[error("invalid {field}: {reason}")]
    Invalid {
        /// The setting, as named in the file (`port`, `ollama.model`, ...).
        field: &'static str,
        /// What is wrong.
        reason: String,
    },
    /// The file is not valid JSON or has the wrong shape.
    #[error("the settings file is not readable: {0}")]
    Parse(String),
    /// The file was written by a newer NIE.
    #[error("the settings file has version {found} but this build understands up to {supported}")]
    TooNew {
        /// Version found in the file.
        found: u64,
        /// Highest version this build knows.
        supported: u64,
    },
    /// A filesystem error.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Where it happened.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}

fn invalid(field: &'static str, reason: impl Into<String>) -> SettingsError {
    SettingsError::Invalid {
        field,
        reason: reason.into(),
    }
}

fn parse_error(reason: impl Into<String>) -> SettingsError {
    SettingsError::Parse(reason.into())
}

impl Settings {
    /// Check every value and return the settings in their stored form (the Ollama address
    /// normalized to `http://host:port`, the model name trimmed).
    pub fn validated(mut self) -> Result<Settings, SettingsError> {
        if self.port < MIN_PORT {
            return Err(invalid(
                "port",
                format!("{} is below {MIN_PORT}; choose a port from {MIN_PORT} to 65535", self.port),
            ));
        }
        if let Some(address) = &self.ollama.address {
            let normalized = normalize_address(address).map_err(|e| invalid("ollama.address", e.to_string()))?;
            self.ollama.address = Some(normalized);
        }
        for (field, model) in [
            ("ollama.model", &mut self.ollama.model),
            ("ollama.embedding_model", &mut self.ollama.embedding_model),
        ] {
            if let Some(name) = model {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return Err(invalid(field, "the model name is empty"));
                }
                if trimmed.chars().count() > MAX_MODEL_LEN {
                    return Err(invalid(field, format!("longer than {MAX_MODEL_LEN} characters")));
                }
                if trimmed.chars().any(char::is_control) {
                    return Err(invalid(field, "the model name has a control character"));
                }
                *name = trimmed.to_string();
            }
        }
        Ok(self)
    }

    /// The settings file's content.
    pub fn to_json(&self) -> String {
        let value = json!({
            "version": FILE_VERSION,
            "language": self.language.map(Language::code),
            "port": self.port,
            "ollama": {
                "address": self.ollama.address,
                "model": self.ollama.model,
                "embedding_model": self.ollama.embedding_model,
            },
            "active_vault": self.active_vault.map(|id| id.as_uuid().to_string()),
        });
        let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
        text.push('\n');
        text
    }

    /// Parse and validate a settings file's content. Unknown fields are ignored and missing
    /// ones take their defaults.
    pub fn from_json(text: &str) -> Result<Settings, SettingsError> {
        let value: Value = serde_json::from_str(text).map_err(|e| parse_error(e.to_string()))?;
        let object = value
            .as_object()
            .ok_or_else(|| parse_error("the file is not a JSON object"))?;

        if let Some(version) = object.get("version") {
            let version = version
                .as_u64()
                .ok_or_else(|| parse_error("`version` must be a number"))?;
            if version > FILE_VERSION {
                return Err(SettingsError::TooNew {
                    found: version,
                    supported: FILE_VERSION,
                });
            }
        }

        let mut settings = Settings::default();

        match object.get("language") {
            None | Some(Value::Null) => {}
            Some(Value::String(code)) => {
                settings.language = Some(
                    Language::from_code(code)
                        .ok_or_else(|| invalid("language", format!("`{code}` is not `en` or `fa`")))?,
                );
            }
            Some(_) => return Err(parse_error("`language` must be text or null")),
        }

        match object.get("port") {
            None | Some(Value::Null) => {}
            Some(Value::Number(number)) => {
                settings.port = number
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok())
                    .ok_or_else(|| invalid("port", format!("{number} is not a port number")))?;
            }
            Some(_) => return Err(parse_error("`port` must be a number")),
        }

        match object.get("ollama") {
            None | Some(Value::Null) => {}
            Some(Value::Object(ollama)) => {
                let text_or_null = |key: &str| -> Result<Option<String>, SettingsError> {
                    match ollama.get(key) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::String(s)) => Ok(Some(s.clone())),
                        Some(_) => Err(parse_error(format!("`ollama.{key}` must be text or null"))),
                    }
                };
                settings.ollama.address = text_or_null("address")?;
                settings.ollama.model = text_or_null("model")?;
                settings.ollama.embedding_model = text_or_null("embedding_model")?;
            }
            Some(_) => return Err(parse_error("`ollama` must be an object")),
        }

        match object.get("active_vault") {
            None | Some(Value::Null) => {}
            Some(Value::String(id)) => {
                settings.active_vault = Some(
                    Uuid::parse_str(id)
                        .map(SourceRootId::from_uuid)
                        .map_err(|_| invalid("active_vault", format!("`{id}` is not a vault id")))?,
                );
            }
            Some(_) => return Err(parse_error("`active_vault` must be text or null")),
        }

        settings.validated()
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> SettingsError + '_ {
    move |source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Read the settings file from a data directory. `Ok(None)` when there is none.
pub fn load_settings(data_dir: &Path) -> Result<Option<Settings>, SettingsError> {
    let path = data_dir.join(SETTINGS_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => Settings::from_json(&text).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(SettingsError::Io { path, source }),
    }
}

/// The settings to use, and a warning when the file exists but cannot be used. A bad file is
/// never overwritten by this call.
pub fn load_or_default(data_dir: &Path) -> (Settings, Option<String>) {
    match load_settings(data_dir) {
        Ok(Some(settings)) => (settings, None),
        Ok(None) => (Settings::default(), None),
        Err(error) => (Settings::default(), Some(error.to_string())),
    }
}

/// Validate and write the settings atomically; returns what was stored. The data is written to
/// a temporary file, synced, and renamed over the old file, so a crash leaves either the old or
/// the new settings, never half of one.
pub fn save_settings(data_dir: &Path, settings: &Settings) -> Result<Settings, SettingsError> {
    let stored = settings.clone().validated()?;
    fs::create_dir_all(data_dir).map_err(io_error(data_dir))?;
    let path = data_dir.join(SETTINGS_FILE);
    let temporary = data_dir.join(format!(
        ".{SETTINGS_FILE}.tmp-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| -> std::io::Result<()> {
        let mut file = File::create(&temporary)?;
        file.write_all(stored.to_json().as_bytes())?;
        file.sync_all()
    })();
    if let Err(source) = written {
        let _ = fs::remove_file(&temporary);
        return Err(SettingsError::Io {
            path: temporary,
            source,
        });
    }
    if let Err(source) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(SettingsError::Io { path, source });
    }
    if let Ok(dir) = File::open(data_dir) {
        let _ = dir.sync_all();
    }
    Ok(stored)
}
