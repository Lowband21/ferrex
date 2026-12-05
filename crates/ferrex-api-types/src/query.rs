//! Media queries, typed query expressions and discovery-plan logic.

/// Fluent media-query builder types.
pub mod builder;
/// Full Boolean discovery-plan semantics.
pub mod discovery_logic;
/// Typed expressions shared by library filtering and discovery.
pub mod expression;
/// Query DTOs and enums.
pub mod types;

pub use builder::MediaQueryBuilder;
