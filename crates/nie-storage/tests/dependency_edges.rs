//! Contract C1 (storage half): nie-storage depends on the domain and on storage libraries only.
//! In particular never on nie-ingest.

use std::process::Command;

const ALLOWED_DEPENDENCIES: &[&str] = &["nie-domain", "rusqlite", "serde_json", "thiserror", "uuid"];

#[test]
fn storage_depends_only_on_domain_and_whitelisted_crates() {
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
        .find(|p| p["name"] == "nie-storage")
        .expect("nie-storage package");
    for dependency in package["dependencies"].as_array().unwrap() {
        let name = dependency["name"].as_str().unwrap();
        assert_ne!(name, "nie-ingest", "storage must never depend on ingest, not even in tests");
        if dependency["kind"].is_null() {
            assert!(
                ALLOWED_DEPENDENCIES.contains(&name),
                "nie-storage gained a dependency outside the whitelist: {name}"
            );
        }
    }
}
