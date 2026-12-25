use std::fs;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::error::ApiError;

/// The user's home directory, where the folder browser starts.
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// List the sub-directories of `requested` (or of the home directory) for the folder browser
/// (PRODUCT_REQUIREMENTS §3 item 3). Only directory **names** are returned: never a file name,
/// never file content. The path is resolved to its canonical form, so `..` and symlinks cannot
/// be used to mislead the page about where it is.
pub fn list_folders(requested: Option<&str>) -> Result<Value, ApiError> {
    let home = home_dir();
    let start = match requested {
        None => home.clone(),
        Some(text) => {
            let path = Path::new(text);
            if !path.is_absolute() {
                return Err(ApiError::bad_request("the folder must be an absolute path"));
            }
            path.to_path_buf()
        }
    };
    let canonical = fs::canonicalize(&start).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => ApiError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("{} does not exist", start.display()),
        ),
        std::io::ErrorKind::PermissionDenied => ApiError::new(
            StatusCode::FORBIDDEN,
            "unreadable",
            format!("{} cannot be read", start.display()),
        ),
        _ => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", error.to_string()),
    })?;
    if !canonical.is_dir() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "not_a_directory",
            format!("{} is not a folder", canonical.display()),
        ));
    }
    let entries = fs::read_dir(&canonical).map_err(|error| {
        let code = if error.kind() == std::io::ErrorKind::PermissionDenied { "unreadable" } else { "internal" };
        let status = if code == "unreadable" { StatusCode::FORBIDDEN } else { StatusCode::INTERNAL_SERVER_ERROR };
        ApiError::new(status, code, format!("{} cannot be listed: {error}", canonical.display()))
    })?;

    let mut folders: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    folders.sort_by_key(|name| (name.to_lowercase(), name.clone()));

    let text = |path: &Path| path.to_str().map(str::to_string);
    Ok(json!({
        "path": text(&canonical),
        "parent": canonical.parent().and_then(text),
        "home": text(&home),
        "folders": folders
            .iter()
            .map(|name| json!({ "name": name, "hidden": name.starts_with('.') }))
            .collect::<Vec<_>>(),
    }))
}
