//! Contract C1 (composition root): nie-app may depend on every NIE crate and on little else.
//! Web-server crates join this whitelist when the browser step adds them, deliberately.

use std::process::Command;

const ALLOWED_DEPENDENCIES: &[&str] = &[
    "nie-domain",
    "nie-ingest",
    "nie-storage",
    "nie-ollama",
    "nie-search",
    "nie-analysis",
    "serde_json",
    "thiserror",
    "uuid",
];

#[test]
fn app_depends_only_on_nie_crates_and_whitelisted_libraries() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo metadata must run");
    assert!(output.status.success(), "cargo metadata failed");
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let package = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "nie-app")
        .expect("nie-app package");
    for dependency in package["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"].is_null())
        .map(|d| d["name"].as_str().unwrap())
    {
        assert!(
            ALLOWED_DEPENDENCIES.contains(&dependency),
            "nie-app gained a dependency outside the whitelist: {dependency}"
        );
    }
}
