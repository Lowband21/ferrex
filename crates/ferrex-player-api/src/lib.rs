//! HTTP API boundary for Ferrex player clients.
//!
//! This crate owns the concrete HTTP client, trait-based API service contracts,
//! API-only adapters, authentication DTOs, API-facing type re-exports, and test
//! stubs shared by the desktop player and future clients.

/// Persistable native connection profile, independent of an HTTP route.
pub use ferrex_model::connection::{ConnectionDescriptor, ServerProfile};

/// Concrete service adapters built on the HTTP client.
pub mod adapters;
/// Low-level HTTP client for the Ferrex server API.
pub mod api_client;
/// Curated API DTO re-export surface for player crates.
pub mod api_types;
/// Authentication DTOs shared at the player API boundary.
pub mod auth;
mod capability_memo;
/// Trait-based API service contracts.
pub mod services;
/// API-focused test stubs for player clients.
pub mod testing;

/// Default API adapter implementation used by the player shell.
pub use adapters::ApiClientAdapter;
/// HTTP client and refresh-token callback type.
pub use api_client::{ApiClient, RefreshTokenCallback};
/// Player-facing API DTOs re-exported from core/model crates.
pub use api_types::*;
/// Server setup status DTO.
pub use auth::SetupStatus;

/// Authenticated programme guide, recorder and short-lived broadcast screen.
pub mod broadcast;
/// Authenticated catalog requests shared with native clients.
pub mod catalog;
pub mod channels;
pub mod discovery_events;

/// The v2 content-access lease and its receipts (D6).
pub mod content_access;
/// Login-scoped portable history transport.
pub mod history;
/// Verified native-service capability negotiation.
pub mod native_capabilities;

/// Session-bound companion transport; no playback executor or automatic replay.
pub mod companion;

/// Captured, capability-gated collection authoring transport.
pub mod collection_authoring;

/// Server-prepared combined Browse transport.
pub mod catalog_indices;

/// Captured bounded Home row windows, independent of full catalogue readiness.
pub mod home_rows;
pub mod media_cards;
/// Bounded current-authority reference hydration.
pub mod media_references;

/// Captured read-only personalized Home layout and enrolled rows.
pub mod home_layout;

/// Captured, capability-gated entity artwork transport.
pub mod artwork;
pub mod sharing;

/// Login-scoped administration with explicit readback and no write replay.
pub mod admin;

mod live_reader;
pub mod remote;
