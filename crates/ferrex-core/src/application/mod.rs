//! Application-level composition services for core workflows.
//!
//! This layer coordinates domain services, repository ports, and database units
//! of work without depending on HTTP transport details.

/// Bounded grounded LLM run orchestration over providers and tools.
#[cfg(feature = "database")]
pub mod intelligence_runtime;
/// Bounded grounded LLM tool registry over intelligence/query repositories.
#[cfg(feature = "database")]
pub mod intelligence_tools;
/// Bootstrap helpers for role-based access control state.
#[cfg(feature = "database")]
pub mod rbac_bootstrap;
/// Unit-of-work facade over repository implementations.
#[cfg(feature = "database")]
pub mod unit_of_work;

/// Channel playback, programming and navigation for individual and shared progress.
pub mod channels;
pub mod lab_selection;
pub mod story;

/// Idempotent private collection creation request policy.
pub mod collection_creation;

/// Deterministic discovery filters and planning validation shared with clients.
pub mod discovery_constraints;

/// Compile a declarative media request separately from provider and database I/O.
#[cfg(feature = "database")]
pub(crate) mod media_intent;

/// Deterministic typed plan preview and discovery-specific stored context.
pub mod discovery_plan_edit;
/// Structured discovery rules, proposal revisions and contextual refinement.
pub mod discovery_refinement;
