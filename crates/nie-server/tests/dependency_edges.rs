//! Contract C1 (server half): nie-server sits on the application and a small web stack. It must not
//! reach past `nie-app` into the engine crates, and the engine crates must not depend on it.

use std::process::Command;

const ALLOWED_DEPENDENCIES: &[&str] = &["axum", "nie-app", "nie-ollama", "serde_json", "tokio"];

#[test]
fn server_depends_on_nie_app_nie_ollama_and_the_web_stack_only() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo metadata must run");
    assert!(output.status.success(), "cargo metadata failed");
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = metadata["packages"].as_array().unwrap();

    let server = packages.iter().find(|p| p["name"] == "nie-server").expect("nie-server package");
    for dependency in server["dependencies"].as_array().unwrap().iter().filter(|d| d["kind"].is_null()) {
        let name = dependency["name"].as_str().unwrap();
        assert!(ALLOWED_DEPENDENCIES.contains(&name), "nie-server gained a dependency outside the whitelist: {name}");
    }

    // Nothing else in the workspace depends on the server.
    for package in packages.iter().filter(|p| p["name"] != "nie-server") {
        for dependency in package["dependencies"].as_array().unwrap() {
            assert_ne!(dependency["name"], "nie-server", "{} must not depend on nie-server", package["name"]);
        }
    }
}
