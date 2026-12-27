//! Contract C1: nie-analysis depends on nie-domain and nie-normalize and
//! nothing else (DEC-020).

use std::process::Command;

#[test]
fn analysis_depends_only_on_nie_domain_and_nie_normalize() {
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
        .find(|p| p["name"] == "nie-analysis")
        .expect("nie-analysis package");
    for dependency in package["dependencies"].as_array().unwrap() {
        let name = dependency["name"].as_str().unwrap();
        if dependency["kind"].is_null() {
            assert!(
                ["nie-domain", "nie-normalize"].contains(&name),
                "nie-analysis gained a dependency outside the whitelist: {name}"
            );
        }
    }
}
