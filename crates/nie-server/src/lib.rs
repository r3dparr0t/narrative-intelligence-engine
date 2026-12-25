//! # nie-server
//!
//! NIE's local web server: the JSON API the browser page uses (PRODUCT_REQUIREMENTS UI-1 to UI-14)
//! and the guards that keep every other web page away from it.
//!
//! The API is thin: every rule it enforces (the lock while a job runs, validation, vault paths)
//! lives in `nie-app`; this crate translates between HTTP and the workspace and never contains
//! domain logic of its own.

#![forbid(unsafe_code)]

mod api;
mod error;
mod folders;
mod guard;
mod opener;
mod server;
mod state;

pub use api::router;
pub use opener::{open_browser, open_browser_in};
pub use server::{bind_with_fallback, local_url, start, RunningServer, ServerOptions};
pub use state::{AppState, OllamaProbe};
