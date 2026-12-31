//! Server infrastructure adapters and runtime state.
//!
//! This namespace contains process-local wiring that belongs to the HTTP server:
//! configuration re-exports, caches, middleware, websocket fan-out, scan
//! orchestration, startup helpers, content negotiation, and shared Axum state.

pub mod address;
/// Dependency container assembled during startup.
pub mod app_context;
/// Shared Axum application state.
pub mod app_state;
/// Who makes a change and from where, and how it gets on record.
pub mod author;
pub mod backup;
pub mod broadcast;
/// Server-side cache adapters for media batch payloads.
pub mod cache;
/// Background scalar catalog lifecycle.
pub mod catalog_projection;
pub mod companion_live;
/// Configuration re-exports sourced from `ferrexctl`.
pub mod config;
pub mod connections;
/// HTTP content negotiation for JSON and FlatBuffers responses.
pub mod content_negotiation;
pub mod corrections;
pub mod database;
pub mod day;
/// Demo-mode runtime flags and helpers.
pub mod demo_mode;
/// Opt-in direct encrypted ingress for native Ferrex clients.
pub mod direct_connect;
pub mod direct_publication;
pub mod direct_status;
/// HTTP-facing error conversion helpers.
pub mod errors;
/// FlatBuffers request body parsing helpers.
pub mod fb_request_parsing;
pub mod folders;
pub mod health;
pub mod jobs;
/// The identity, libraries and accounts in files, in case the database is lost.
pub mod keep;
pub mod keys;
pub mod libraries;
/// Bounded HTTP/HTTPS draining using the shared shutdown owner.
pub mod lifecycle;
pub mod log;
pub mod machine;
pub mod matches;
/// HTTP middleware layers.
pub mod middleware;
pub mod needs;
/// Durable scan-orchestrator server wiring.
pub mod orchestration;
pub mod origins;
pub mod playback;
/// PostgreSQL connection/session tuning helpers.
pub mod postgres_tuning;
pub mod regular;
pub(crate) mod request_log;
pub mod review;
/// Scan runtime adapters, event buses, and control-plane helpers.
pub mod scan;
pub mod settings;
pub mod setup_code;
pub mod shares;
/// Startup and server-lifecycle helpers.
pub mod startup;
pub mod stuck;
/// Thumbnail resolution and serving support.
pub mod thumbnail_service;
pub mod upkeep;
pub mod wallpapers;
pub mod web;
/// Websocket connection management and event messages.
pub mod websocket;

pub mod remote;

pub mod http_app;

pub mod direct_identity;
