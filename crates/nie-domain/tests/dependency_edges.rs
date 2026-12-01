//! Contract C1 (partial): nie-domain may not depend on I/O crates or other NIE crates.
//! The full edge check for nie-ingest / nie-storage joins this test when those crates exist.

use std::process::Command;

const ALLOWED_DEPENDENCIES: &[&str] = &["blake3", "thiserror", "uuid"];

#[test]
fn domain_has_no_io_or_nie_dependencies() {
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
        .find(|p| p["name"] == "nie-domain")
        .expect("nie-domain package");
    let normal: Vec<&str> = package["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"].is_null())
        .map(|d| d["name"].as_str().unwrap())
        .collect();

    for dependency in &normal {
        assert!(
            ALLOWED_DEPENDENCIES.contains(dependency),
            "nie-domain gained a dependency outside the whitelist: {dependency}"
        );
    }
}
