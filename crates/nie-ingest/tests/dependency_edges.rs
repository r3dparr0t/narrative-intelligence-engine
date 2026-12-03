//! Contract C1 (ingest half): nie-ingest may depend on nie-domain and nothing heavier.
//! In particular never on nie-storage, SQLite, or an async runtime.

use std::process::Command;

const ALLOWED_DEPENDENCIES: &[&str] = &["nie-domain", "thiserror"];

#[test]
fn ingest_depends_only_on_domain_and_whitelisted_crates() {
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
        .find(|p| p["name"] == "nie-ingest")
        .expect("nie-ingest package");
    for dependency in package["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"].is_null())
        .map(|d| d["name"].as_str().unwrap())
    {
        assert!(
            ALLOWED_DEPENDENCIES.contains(&dependency),
            "nie-ingest gained a dependency outside the whitelist: {dependency}"
        );
    }
}
