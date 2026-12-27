//! Contract C1: nie-normalize depends on nie-domain and nothing else (DEC-016).

use std::process::Command;

#[test]
fn normalize_depends_only_on_nie_domain() {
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
        .find(|p| p["name"] == "nie-normalize")
        .expect("nie-normalize package");
    for dependency in package["dependencies"].as_array().unwrap() {
        let name = dependency["name"].as_str().unwrap();
        if dependency["kind"].is_null() {
            assert_eq!(
                name, "nie-domain",
                "nie-normalize gained a dependency outside the whitelist: {name}"
            );
        }
    }
}
