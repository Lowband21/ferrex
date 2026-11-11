//! Infrastructure module containing core utilities and shared components
//!
//! This module provides foundational services used across all domains

pub mod adapters;
pub mod api_client;
pub mod api_types;
pub mod background;
pub mod cache;
pub mod color;
pub mod config;
pub mod constants;
pub mod design_preview;
pub mod design_tokens;
pub mod image_log;
pub mod render;
pub mod runtime_config;
pub mod shader_widgets;
pub mod theme;
pub mod units;

// New profiling modules (feature-gated)
#[cfg(any(
    feature = "profile-with-puffin",
    feature = "profile-with-tracy",
    feature = "profile-with-tracing",
    feature = "profiling-stats"
))]
pub mod profiling;

pub mod profiling_scopes;
pub mod repository;
pub mod service_registry;
pub mod services;

// Preset services must also be available to the installed screenshot command.
// Compiling them does not select them: runtime bootstrap defaults to real services.
#[path = "testing/stubs/mod.rs"]
pub mod preset_stubs;

#[cfg(any(test, feature = "iced_tester"))]
pub mod testing;

// Re-export commonly used items
pub use api_client::ApiClient;
pub use ferrex_player_api::content_access;
pub use api_types::*;
pub use config::Config;

// Export the main profiler
#[cfg(any(
    feature = "profile-with-puffin",
    feature = "profile-with-tracy",
    feature = "profile-with-tracing",
    feature = "profiling-stats"
))]
pub use profiling::PROFILER;

// Export profiling scope definitions
pub use profiling_scopes::{PerformanceTargets, analyze_performance, scopes};

// For backward compatibility when no profiling features are enabled
#[cfg(not(any(
    feature = "profile-with-puffin",
    feature = "profile-with-tracy",
    feature = "profile-with-tracing",
    feature = "profiling-stats"
)))]
pub mod profiling {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[derive(Debug)]
    pub struct Profiler {
        _enabled: AtomicBool,
    }

    impl Profiler {
        pub fn new() -> Arc<Self> {
            Arc::new(Self {
                _enabled: AtomicBool::new(false),
            })
        }

        pub fn is_enabled(&self) -> bool {
            false
        }

        pub fn begin_frame(&self) {}

        pub fn set_enabled(&self, _enabled: bool) {}
    }

    lazy_static::lazy_static! {
        pub static ref PROFILER: Arc<Profiler> = Profiler::new();
    }

    pub fn init() {}
}

#[cfg(not(any(
    feature = "profile-with-puffin",
    feature = "profile-with-tracy",
    feature = "profile-with-tracing",
    feature = "profiling-stats"
)))]
pub use self::profiling::PROFILER;

pub use services::{CompatToggles, ServiceBuilder};
