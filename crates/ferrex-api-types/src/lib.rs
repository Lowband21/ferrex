//! # Ferrex API types
//!
//! The serde types of the Ferrex HTTP API, shared by the server and its
//! clients: requests, responses, the error body, query expressions and the
//! watch, content-access and policy types they carry. With default features
//! the crate has no I/O and no database or async runtime, so a client can
//! depend on it alone; the `database` feature adds sqlx for the server.
//!
//! ferrex-core re-exports every module at its old path (`ferrex_core::api`,
//! `ferrex_core::query::types`, `ferrex_core::domain::watch`, ...), and the
//! module layout here mirrors those paths. Behaviour that needs core's
//! errors, database or capabilities stays in core as extension traits.
//!
//! ## Feature flags
//!
//! - `rkyv`: rkyv archives for the types the desktop player reads as rkyv.
//! - `database`: `sqlx::Type` for the types stored in PostgreSQL.

#![cfg_attr(docsrs, feature(doc_cfg))]
// Moved from ferrex-core with its pre-alpha public surface; field-level docs
// follow the same incremental cleanup as core.
#![allow(missing_docs)]

/// Versioned routes and API data transfer objects.
pub mod api;

/// Canonical JSON hashing for stored plans and revisions.
pub mod canonical;

/// Domain wire types.
pub mod domain;

/// Media queries, query expressions and discovery-plan logic.
pub mod query;

/// Common model types used by both server and clients.
pub use ferrex_model as types;

/// rkyv wrapper types for external dependencies.
#[cfg(feature = "rkyv")]
#[cfg_attr(docsrs, doc(cfg(feature = "rkyv")))]
pub use ferrex_model::rkyv_wrappers;
