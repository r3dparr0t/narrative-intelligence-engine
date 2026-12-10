//! Contract C1: nie-ollama depends on no NIE crate and on a short list of libraries only.

use std::process::Command;

const ALLOWED_DEPENDENCIES: &[&str] = &["serde_json", "thiserror"];

#[test]
fn ollama_depends_on_no_nie_crate_and_only_whitelisted_libraries() {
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
        .find(|p| p["name"] == "nie-ollama")
        .expect("nie-ollama package");
    for dependency in package["dependencies"].as_array().unwrap() {
        let name = dependency["name"].as_str().unwrap();
        assert!(!name.starts_with("nie-"), "nie-ollama must not depend on a NIE crate: {name}");
        if dependency["kind"].is_null() {
            assert!(
                ALLOWED_DEPENDENCIES.contains(&name),
                "nie-ollama gained a dependency outside the whitelist: {name}"
            );
        }
    }
}
