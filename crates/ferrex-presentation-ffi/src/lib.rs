//! Foreign-language bindings for `ferrex-presentation`.
//!
//! The cdylib carries both crates' scaffolding: `uniffi-bindgen` in library
//! mode reads it from the unstripped host build and emits one Kotlin (or
//! Swift) file per crate. Nothing async crosses the boundary; hosts run
//! effects themselves and feed results back through `step`.

// Linking the core crate keeps its exported scaffolding symbols in the cdylib.
pub use ferrex_presentation;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();
