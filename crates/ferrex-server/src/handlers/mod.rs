//! HTTP handler modules for Ferrex server routes.
//!
//! Handlers are grouped by product/API area and should stay thin: parse inputs,
//! call application/core services, and convert results into HTTP responses.

/// Administrative handlers for demo controls, media roots, scan history, and developer utilities.
pub mod admin;
/// Versioned catalog, reading and playback contracts.
pub(crate) mod broadcast;
pub mod catalog;
/// Private channel definitions and explicit playback commands.
pub mod channels;
/// Collection browsing, rule preview, and manual-editing handlers.
pub mod collections;
/// Account-scoped recommendations and verified credit paths.
pub mod connections;
/// Local-network discovery handler for client bootstrap.
pub mod discovery;
/// Websocket upgrade handler for realtime events.
pub mod handle_websocket;
/// Bounded intelligence read-model, artifact, candidate-search, and audit-summary handlers.
pub mod intelligence;
/// Library, media, search, image, and streaming-adjacent media handlers.
pub mod media;
pub mod peer;
/// Which source plays a title, for its page.
pub mod plays_from;
/// Scan-control and scan-status handlers.
pub mod scan;
/// Scoped, temporary replays from previously played film intervals.
pub mod story;
/// Streaming and synchronized playback handlers.
pub mod stream;
/// The trailers of films and series.
pub mod trailers;
/// User, role, setup, and authentication handlers.
pub mod users;

/// Private recommendation authoring and immutable checkpoints.
pub mod lab;

pub mod live_collections;

/// Explicit, server-grounded semantic discovery proposals.
pub mod semantic_discovery;

pub mod companion;
pub mod history;
pub mod home;
pub mod native_capabilities;

pub mod collection_authoring;
pub mod sharing;

// Shared typed target boundary for JSON and stream watch progress.
mod watch_target;

pub mod artwork;

/// Admin-only server Discovery model settings.
pub mod discovery_settings;
