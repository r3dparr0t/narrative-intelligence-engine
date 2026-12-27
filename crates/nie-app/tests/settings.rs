//! Settings (PRODUCT_REQUIREMENTS UI-7): valid defaults, a validated and atomically written file,
//! and a corrupt file that is reported but never overwritten.

use std::fs;

use nie_app::{
    load_or_default, load_settings, save_settings, Language, OllamaSettings, Settings,
    SettingsError, DEFAULT_PORT, MIN_PORT, SETTINGS_FILE,
};
use nie_domain::SourceRootId;
use tempfile::tempdir;
use uuid::Uuid;

fn invalid_field(result: Result<Settings, SettingsError>) -> Option<&'static str> {
    match result {
        Err(SettingsError::Invalid { field, .. }) => Some(field),
        _ => None,
    }
}

fn vault() -> SourceRootId {
    SourceRootId::from_uuid(Uuid::from_u128(0xABCD))
}

#[test]
fn defaults_are_valid_and_follow_the_requirements() {
    let defaults = Settings::default();
    assert_eq!(DEFAULT_PORT, 7878);
    assert_eq!(defaults.port, DEFAULT_PORT);
    assert_eq!(defaults.language, None, "the language follows the browser until the user chooses");
    assert_eq!(defaults.ollama, OllamaSettings { address: None, model: None, embedding_model: None });
    assert_eq!(defaults.active_vault, None);
    assert_eq!(defaults.clone().validated().unwrap(), defaults);
}

#[test]
fn settings_round_trip_through_the_file() {
    let dir = tempdir().unwrap();
    let settings = Settings {
        language: Some(Language::Persian),
        port: 9001,
        ollama: OllamaSettings { address: Some("localhost".into()), model: Some("  llama3.2:3b ".into()), embedding_model: Some(" bge-m3 ".into()) },
        active_vault: Some(vault()),
    };
    let stored = save_settings(dir.path(), &settings).unwrap();
    // What is stored is the normalized form.
    assert_eq!(stored.ollama.address.as_deref(), Some("http://localhost:11434"));
    assert_eq!(stored.ollama.model.as_deref(), Some("llama3.2:3b"));
    assert_eq!(stored.ollama.embedding_model.as_deref(), Some("bge-m3"));
    assert_eq!(load_settings(dir.path()).unwrap(), Some(stored.clone()));

    let text = fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["language"], "fa");
    assert_eq!(json["port"], 9001);
    assert_eq!(json["ollama"]["address"], "http://localhost:11434");
    assert_eq!(json["ollama"]["model"], "llama3.2:3b");
    assert_eq!(json["ollama"]["embedding_model"], "bge-m3");
    assert_eq!(json["active_vault"], vault().as_uuid().to_string());

    // Persian text in a model or address never matters to the file format, and saving again is stable.
    assert_eq!(save_settings(dir.path(), &stored).unwrap(), stored);
    assert_eq!(Settings::from_json(&stored.to_json()).unwrap(), stored);
}

#[test]
fn language_can_be_automatic() {
    let dir = tempdir().unwrap();
    save_settings(dir.path(), &Settings::default()).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap()).unwrap();
    assert!(json["language"].is_null());
    assert_eq!(load_settings(dir.path()).unwrap().unwrap().language, None);

    for (code, language) in [("en", Language::English), ("fa", Language::Persian)] {
        assert_eq!(language.code(), code);
        assert_eq!(Language::from_code(code), Some(language));
        let s = Settings { language: Some(language), ..Settings::default() };
        assert_eq!(Settings::from_json(&s.to_json()).unwrap().language, Some(language));
    }
    assert_eq!(Language::from_code("de"), None);
    assert_eq!(Language::from_code("FA"), None);
}

#[test]
fn invalid_values_are_rejected() {
    let base = Settings::default();
    // Ports below the lowest allowed and zero; the boundaries themselves are fine.
    for port in [0, 1, 80, MIN_PORT - 1] {
        assert_eq!(invalid_field(Settings { port, ..base.clone() }.validated()), Some("port"), "port {port}");
    }
    for port in [MIN_PORT, DEFAULT_PORT, 65535] {
        assert!(Settings { port, ..base.clone() }.validated().is_ok(), "port {port}");
    }
    // Models.
    let model = |m: &str| Settings { ollama: OllamaSettings { address: None, model: Some(m.into()), embedding_model: None }, ..base.clone() };
    for bad in ["", "   ", "tab\there", "new\nline", &"x".repeat(201)] {
        assert_eq!(invalid_field(model(bad).validated()), Some("ollama.model"), "model {bad:?}");
    }
    assert!(model(&"x".repeat(200)).validated().is_ok());
    assert!(model("qwen2.5:7b-instruct-q4_K_M").validated().is_ok());
    // Addresses.
    let address = |a: &str| Settings { ollama: OllamaSettings { address: Some(a.into()), model: None, embedding_model: None }, ..base.clone() };
    for bad in ["https://example.com", "a b", "", "host:99999", "http://host/path"] {
        assert_eq!(invalid_field(address(bad).validated()), Some("ollama.address"), "address {bad:?}");
    }
}

#[test]
fn invalid_file_content_is_rejected_with_the_field_that_is_wrong() {
    let field = |json: &str| invalid_field(Settings::from_json(json));
    assert_eq!(field(r#"{"port": 80}"#), Some("port"));
    assert_eq!(field(r#"{"port": 70000}"#), Some("port"));
    assert_eq!(field(r#"{"port": -5}"#), Some("port"));
    assert_eq!(field(r#"{"language": "de"}"#), Some("language"));
    assert_eq!(field(r#"{"active_vault": "not-a-uuid"}"#), Some("active_vault"));
    assert_eq!(field(r#"{"ollama": {"model": ""}}"#), Some("ollama.model"));
    assert_eq!(field(r#"{"ollama": {"address": "https://x"}}"#), Some("ollama.address"));

    for broken in [
        "{ not json",
        "",
        "[]",
        "42",
        r#"{"port": "7878"}"#,
        r#"{"language": 5}"#,
        r#"{"ollama": "x"}"#,
        r#"{"ollama": {"model": 7}}"#,
        r#"{"active_vault": 1}"#,
    ] {
        assert!(matches!(Settings::from_json(broken), Err(SettingsError::Parse(_))), "{broken:?}");
    }
    assert!(matches!(
        Settings::from_json(r#"{"version": 2}"#),
        Err(SettingsError::TooNew { found: 2, supported: 1 })
    ));
}

#[test]
fn unknown_fields_are_ignored_and_missing_ones_default() {
    let s = Settings::from_json(r#"{"version":1,"future_feature":{"x":1},"port":9000,"ollama":{"colour":"red"}}"#).unwrap();
    assert_eq!(s.port, 9000);
    assert_eq!(s.language, None);
    assert_eq!(s.ollama, OllamaSettings::default());
    assert_eq!(Settings::from_json("{}").unwrap(), Settings::default());
    assert_eq!(Settings::from_json(r#"{"version":1}"#).unwrap(), Settings::default());
    assert_eq!(
        Settings::from_json(r#"{"language":null,"ollama":{"address":null,"model":null},"active_vault":null}"#).unwrap(),
        Settings::default()
    );
}

#[test]
fn a_corrupt_file_falls_back_to_defaults_with_a_warning_and_is_not_overwritten() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(SETTINGS_FILE);

    // No file: defaults, no warning, and nothing is created by reading.
    assert_eq!(load_or_default(dir.path()), (Settings::default(), None));
    assert!(!path.exists());

    // Garbage, and a file with a value that is not allowed: both fall back with a warning.
    for content in ["{ not json", r#"{"port": 80, "language": "fa"}"#, r#"{"version": 9}"#] {
        fs::write(&path, content).unwrap();
        let (settings, warning) = load_or_default(dir.path());
        assert_eq!(settings, Settings::default(), "{content}");
        assert!(warning.is_some_and(|w| !w.is_empty()), "{content}");
        assert_eq!(fs::read_to_string(&path).unwrap(), content, "the user's file must be left alone");
    }
    assert!(load_settings(dir.path()).is_err());

    // A good file is used as it is.
    fs::write(&path, r#"{"port": 9100, "language": "en"}"#).unwrap();
    let (settings, warning) = load_or_default(dir.path());
    assert_eq!((settings.port, settings.language, warning), (9100, Some(Language::English), None));
}

#[test]
fn saving_is_atomic_and_creates_the_data_directory() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("not").join("yet").join("there");
    save_settings(&data, &Settings::default()).unwrap();
    let mut names: Vec<_> = fs::read_dir(&data).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, vec![SETTINGS_FILE.to_string()], "no temporary file is left behind");

    // A second save replaces the first completely.
    let changed = Settings { port: 8123, ..Settings::default() };
    save_settings(&data, &changed).unwrap();
    assert_eq!(load_settings(&data).unwrap().unwrap().port, 8123);

    // Invalid settings are refused and the existing file is untouched.
    let before = fs::read_to_string(data.join(SETTINGS_FILE)).unwrap();
    assert!(save_settings(&data, &Settings { port: 22, ..Settings::default() }).is_err());
    assert_eq!(fs::read_to_string(data.join(SETTINGS_FILE)).unwrap(), before);
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
}
