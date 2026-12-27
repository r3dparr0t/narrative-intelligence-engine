//! The workspace (PRODUCT_REQUIREMENTS UI-9, UI-10, UI-14): settings, vaults chosen by path, and the
//! lock that keeps the model, address, folder, language and port fixed while a job runs.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nie_app::{
    AppConfig, AppError, JobOutcome, Language, Settings, SettingsError, Workspace,
    WorkspaceError, SETTINGS_FILE,
};
use nie_domain::SourceRootId;
use nie_storage::StoreError;
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    base: PathBuf,
    data: PathBuf,
    ws: Workspace,
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let data = base.join("data");
        let ws = Workspace::open(AppConfig::new(data.clone())).unwrap();
        Self { _dir: dir, base, data, ws }
    }

    fn vault(&self, name: &str, files: usize) -> PathBuf {
        let path = self.base.join(name);
        for i in 0..files {
            let file = path.join(format!("f{i}.md"));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, format!("# {name} {i}\n")).unwrap();
        }
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn reopen(&mut self) {
        self.ws = Workspace::open(AppConfig::new(self.data.clone())).unwrap();
    }

    fn settings_file(&self) -> String {
        fs::read_to_string(self.data.join(SETTINGS_FILE)).unwrap_or_default()
    }

    fn active(&self) -> SourceRootId {
        self.ws.settings().active_vault.expect("a vault is active")
    }
}

fn locked(result: Result<Settings, WorkspaceError>, what: &str) {
    match result {
        Err(error @ WorkspaceError::Locked { .. }) => {
            let message = error.to_string();
            assert!(message.contains(what), "the message names the setting: {message}");
            assert!(message.to_lowercase().contains("stop"), "the message says to stop first: {message}");
        }
        other => panic!("expected {what} to be locked, got {other:?}"),
    }
}

// ---- settings -------------------------------------------------------------------------

#[test]
fn a_new_workspace_has_default_settings_and_no_vault() {
    let fx = Fx::new();
    assert_eq!(fx.ws.settings(), Settings::default());
    assert_eq!(fx.ws.warning(), None);
    assert!(fx.ws.vaults().unwrap().is_empty());
    assert!(!fx.ws.jobs().is_busy());
    assert_eq!(fx.settings_file(), "", "reading settings creates no file");
}

#[test]
fn settings_changes_are_saved_and_survive_reopening() {
    let mut fx = Fx::new();
    fx.ws.change_language(Some(Language::Persian)).unwrap();
    fx.ws.change_port(9123).unwrap();
    fx.ws.change_ollama_address(Some("localhost".into())).unwrap();
    fx.ws.change_ollama_model(Some("llama3.2:3b".into())).unwrap();
    let before = fx.ws.settings();
    assert_eq!(before.language, Some(Language::Persian));
    assert_eq!(before.port, 9123);
    assert_eq!(before.ollama.address.as_deref(), Some("http://localhost:11434"));
    assert_eq!(before.ollama.model.as_deref(), Some("llama3.2:3b"));
    fx.reopen();
    assert_eq!(fx.ws.settings(), before);
}

#[test]
fn a_bad_value_changes_nothing() {
    let fx = Fx::new();
    fx.ws.change_port(9000).unwrap();
    let file = fx.settings_file();
    assert!(matches!(fx.ws.change_port(80), Err(WorkspaceError::Settings(SettingsError::Invalid { field: "port", .. }))));
    assert!(matches!(fx.ws.change_ollama_model(Some("  ".into())), Err(WorkspaceError::Settings(SettingsError::Invalid { field: "ollama.model", .. }))));
    assert!(matches!(fx.ws.change_ollama_address(Some("https://x".into())), Err(WorkspaceError::Settings(SettingsError::Invalid { field: "ollama.address", .. }))));
    assert_eq!(fx.ws.settings().port, 9000);
    assert_eq!(fx.settings_file(), file);
}

#[test]
fn a_corrupt_settings_file_gives_defaults_and_a_warning_and_is_kept() {
    let mut fx = Fx::new();
    fs::create_dir_all(&fx.data).unwrap();
    fs::write(fx.data.join(SETTINGS_FILE), "{ broken").unwrap();
    fx.reopen();
    assert_eq!(fx.ws.settings(), Settings::default());
    assert!(fx.ws.warning().is_some_and(|w| !w.is_empty()));
    assert_eq!(fx.settings_file(), "{ broken", "nothing is written until the user changes something");
    // The user's next change replaces the bad file, and the warning goes away on reopening.
    fx.ws.change_port(9001).unwrap();
    fx.reopen();
    assert_eq!(fx.ws.warning(), None);
    assert_eq!(fx.ws.settings().port, 9001);
}

#[test]
fn an_unknown_active_vault_in_the_file_is_dropped_with_a_warning() {
    let mut fx = Fx::new();
    fs::create_dir_all(&fx.data).unwrap();
    fs::write(
        fx.data.join(SETTINGS_FILE),
        r#"{"version":1,"port":9100,"active_vault":"00000000-0000-0000-0000-00000000dead"}"#,
    )
    .unwrap();
    fx.reopen();
    assert_eq!(fx.ws.settings().active_vault, None);
    assert_eq!(fx.ws.settings().port, 9100, "the rest of the file is used");
    assert!(fx.ws.warning().is_some());
}

// ---- the vault is a path --------------------------------------------------------------

#[test]
fn switching_vault_by_path_keeps_each_vault_s_history() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 3);
    let b = fx.vault("vault-b", 2);

    fx.ws.switch_vault(&a).unwrap();
    let id_a = fx.active();
    fx.ws.start_job().unwrap();
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(20)));

    fx.ws.switch_vault(&b).unwrap();
    let id_b = fx.active();
    assert_ne!(id_a, id_b, "a new path starts a new vault");
    fx.ws.start_job().unwrap();
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(20)));

    // Back to the first path: the same vault, its documents still there.
    fx.ws.switch_vault(&a).unwrap();
    assert_eq!(fx.active(), id_a);
    assert_eq!(fx.ws.vaults().unwrap().len(), 2);
    assert_eq!(fx.ws.document_count(id_a).unwrap(), 3);
    assert_eq!(fx.ws.document_count(id_b).unwrap(), 2);
}

#[test]
fn the_path_is_what_matters_not_how_it_is_written() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 1);
    fx.ws.switch_vault(&a).unwrap();
    let id = fx.active();
    // The same folder through a `..` detour is the same vault.
    fx.ws.switch_vault(&a.join("..").join("vault-a")).unwrap();
    assert_eq!(fx.active(), id);
    assert_eq!(fx.ws.vaults().unwrap().len(), 1);
    #[cfg(unix)]
    {
        let alias = fx.base.join("alias");
        std::os::unix::fs::symlink(&a, &alias).unwrap();
        fx.ws.switch_vault(&alias).unwrap();
        assert_eq!(fx.active(), id, "a symlink to the same folder is the same vault");
    }
}

#[test]
fn a_folder_that_does_not_exist_or_is_a_file_is_refused_and_changes_nothing() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 1);
    fx.ws.switch_vault(&a).unwrap();
    let before = (fx.ws.settings(), fx.settings_file());
    assert!(matches!(fx.ws.switch_vault(&fx.base.join("missing")), Err(WorkspaceError::App(AppError::NotADirectory(_)))));
    assert!(matches!(fx.ws.switch_vault(&a.join("f0.md")), Err(WorkspaceError::App(AppError::NotADirectory(_)))));
    assert_eq!((fx.ws.settings(), fx.settings_file()), before);
    assert_eq!(fx.ws.vaults().unwrap().len(), 1);
}

#[test]
fn a_vault_inside_the_data_directory_is_refused() {
    let fx = Fx::new();
    let inside = fx.data.join("sneaky-vault");
    fs::create_dir_all(&inside).unwrap();
    assert!(matches!(
        fx.ws.switch_vault(&inside),
        Err(WorkspaceError::App(AppError::Store(StoreError::VaultOverlap { .. })))
    ));
    assert_eq!(fx.ws.settings().active_vault, None);
}

#[test]
fn a_moved_vault_is_a_separate_explicit_action_for_a_missing_folder_only() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 4);
    fx.ws.switch_vault(&a).unwrap();
    let id = fx.active();
    fx.ws.start_job().unwrap();
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(20)));

    // The folder still exists: "moved" would be a lie, so it is refused.
    let elsewhere = fx.base.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    assert!(matches!(fx.ws.vault_moved(&elsewhere), Err(WorkspaceError::FolderStillExists(_))));

    // The folder really moved: the same vault, history kept, nothing tombstoned.
    let moved = fx.base.join("vault-a-moved");
    fs::rename(&a, &moved).unwrap();
    fx.ws.vault_moved(&moved).unwrap();
    assert_eq!(fx.active(), id);
    fx.ws.start_job().unwrap();
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(20)));
    match fx.ws.jobs().status().last_outcome {
        Some(JobOutcome::Finished { report, .. }) => assert_eq!((report.created, report.tombstones), (0, 0)),
        other => panic!("expected Finished, got {other:?}"),
    }
    assert_eq!(fx.ws.document_count(id).unwrap(), 4);

    // Without an active vault there is nothing that moved.
    let empty = Fx::new();
    assert!(matches!(empty.ws.vault_moved(&moved), Err(WorkspaceError::NoActiveVault)));
}

// ---- the lock (UI-10, UI-14) ----------------------------------------------------------

#[test]
fn everything_is_locked_while_a_job_runs() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 2);
    let b = fx.vault("vault-b", 2);
    fx.ws.switch_vault(&a).unwrap();
    fx.ws.change_port(9300).unwrap();
    let before = (fx.ws.settings(), fx.settings_file());

    // A job is active (parked, so the test is deterministic).
    let handle = fx.ws.jobs().begin(fx.active()).unwrap();
    locked(fx.ws.change_language(Some(Language::English)), "language");
    locked(fx.ws.change_port(9301), "port");
    locked(fx.ws.change_ollama_address(Some("localhost".into())), "address");
    locked(fx.ws.change_ollama_model(Some("qwen2.5:7b".into())), "model");
    locked(fx.ws.switch_vault(&b), "folder");
    let _ = &handle;
    // Pausing the job does not unlock anything; a stopping job is still active.
    fx.ws.pause().unwrap();
    locked(fx.ws.change_port(9302), "port");
    fx.ws.stop().unwrap();
    locked(fx.ws.change_language(None), "language");
    assert_eq!((fx.ws.settings(), fx.settings_file()), before, "a refused change touches nothing");
    assert_eq!(fx.ws.vaults().unwrap().len(), 1, "and registers no vault");

    // Once the job has ended the same changes go through.
    fx.ws.jobs().finish(JobOutcome::Stopped);
    fx.ws.change_language(Some(Language::English)).unwrap();
    fx.ws.change_port(9301).unwrap();
    fx.ws.switch_vault(&b).unwrap();
    assert_eq!(fx.ws.settings().port, 9301);
}

#[test]
fn a_moved_vault_report_is_locked_too() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 1);
    fx.ws.switch_vault(&a).unwrap();
    let _handle = fx.ws.jobs().begin(fx.active()).unwrap();
    assert!(matches!(fx.ws.vault_moved(&fx.base), Err(WorkspaceError::Locked { .. })));
}

#[test]
fn scan_preview_is_refused_while_a_job_runs() {
    // DEC-026: the preview classifies the state a running job is
    // replacing, so it is refused rather than stale. With no vault
    // chosen it says so; once the job ends it answers.
    let empty = Fx::new();
    assert!(matches!(
        empty.ws.preview_scan(),
        Err(WorkspaceError::NoActiveVault)
    ));

    let fx = Fx::new();
    let a = fx.vault("vault-a", 2);
    fx.ws.switch_vault(&a).unwrap();
    let _handle = fx.ws.jobs().begin(fx.active()).unwrap();
    match fx.ws.preview_scan() {
        Err(error @ WorkspaceError::Locked { .. }) => {
            assert!(error.to_string().contains("scan preview"), "{error}");
        }
        other => panic!("expected the preview to be locked, got {other:?}"),
    }
    fx.ws.jobs().finish(JobOutcome::Stopped);
    let preview = fx.ws.preview_scan().unwrap();
    assert_eq!((preview.files_seen, preview.created), (2, 2));
}

// ---- running jobs ---------------------------------------------------------------------

#[test]
fn start_job_needs_an_active_vault() {
    let fx = Fx::new();
    assert!(matches!(fx.ws.start_job(), Err(WorkspaceError::NoActiveVault)));
    assert!(!fx.ws.jobs().is_busy());
}

#[test]
fn a_job_runs_on_the_active_vault_and_unlocks_the_settings_when_it_ends() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 12);
    fx.ws.switch_vault(&a).unwrap();
    let number = fx.ws.start_job().unwrap();
    assert_eq!(number, 1);
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(20)));
    match fx.ws.jobs().status().last_outcome {
        Some(JobOutcome::Finished { report, .. }) => assert_eq!(report.created, 12),
        other => panic!("expected Finished, got {other:?}"),
    }
    fx.ws.change_language(Some(Language::Persian)).unwrap();
    assert_eq!(fx.ws.document_count(fx.active()).unwrap(), 12);
}

#[test]
fn a_second_job_is_refused_and_control_requests_pass_through() {
    let fx = Fx::new();
    let a = fx.vault("vault-a", 1);
    fx.ws.switch_vault(&a).unwrap();
    assert!(matches!(fx.ws.pause(), Err(WorkspaceError::Job(_))));
    assert!(matches!(fx.ws.resume(), Err(WorkspaceError::Job(_))));
    assert!(matches!(fx.ws.stop(), Err(WorkspaceError::Job(_))));
    let _handle = fx.ws.jobs().begin(fx.active()).unwrap();
    assert!(matches!(fx.ws.start_job(), Err(WorkspaceError::Job(_))));
    fx.ws.pause().unwrap();
    fx.ws.resume().unwrap();
    fx.ws.stop().unwrap();
}

#[test]
fn a_workspace_can_be_shared_between_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Workspace>();
}

fn _unused(_: &Path) {}
