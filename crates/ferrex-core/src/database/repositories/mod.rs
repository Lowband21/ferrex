//! PostgreSQL-backed repository implementations.

pub mod catalog;
pub mod channels;
mod collection_rule_evaluator;
pub mod collections;
pub mod connections;
pub mod file_watch;
pub mod folder_inventory;
mod fuzzy_title_search;
mod global_search;
mod global_watch_projection;
pub mod images;
pub mod indices;
pub mod intelligence;
pub mod known_titles;
pub mod lab;
pub mod library;
pub mod library_facts;
pub mod match_decisions;
pub mod match_hints;
pub mod match_verdicts;
pub mod media;
pub mod media_inspections;
pub mod media_problems;
pub mod media_references;
pub mod origins;
pub mod people;
pub mod playback_markers;
pub mod playbacks;
pub mod processing_status;
pub mod query;
pub mod query_expression;
pub mod rbac;
pub(crate) mod retitled;
pub mod reviews;
pub mod security_settings;
pub mod semantic_discovery;
pub mod server_changes;
pub mod setup_claims;
pub mod shares;
pub mod sharing;
pub mod story;
pub mod sync_sessions;
pub mod title_sources;
pub mod trailers;
pub mod transaction_retry;
pub mod transcripts;
pub mod users;
pub mod viewings;
pub mod watch_metrics;
pub mod watch_parties;
pub mod watch_status;

pub mod content_access;

pub mod live_collections;

pub mod companion;
pub mod history;
pub mod home;

pub mod artwork;
