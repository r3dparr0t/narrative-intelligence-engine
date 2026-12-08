//! # nie-app
//!
//! The composition root of the Narrative Intelligence Engine (SOURCE_CONTRACT §10): it wires the
//! scanner, identity matching, the parser and the store into one operation, [`App::ingest`].
//! It contains no domain logic of its own; every rule lives in the crate that owns it.
//!
//! This crate is the base the browser UI will sit on (PRODUCT_REQUIREMENTS UI-1 to UI-4).

#![forbid(unsafe_code)]

mod app;
mod clock;
mod ids;

pub use app::{App, AppConfig, AppError, IngestReport, ScanSettings};
pub use clock::{Clock, SystemClock};
pub use ids::{AppIds, RandomIds};
