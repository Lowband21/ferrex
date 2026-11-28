//! Global service registry for accessing services from widgets
//!
//! This module provides a way for widgets to access services without direct state dependency,
//! solving the immediate mode GUI limitation where widgets can't access state during conversion.
//!
//! In this crate's unit tests the registry is per thread instead: libtest runs
//! each test on its own thread with its own `State`, and a process-wide
//! registry let a parallel test replace the image service a fixture had just
//! registered, so views requested images from another test's service.

use crate::domains::metadata::image_service::UnifiedImageService;
#[cfg(not(test))]
use once_cell::sync::Lazy;
use std::sync::Arc;
#[cfg(not(test))]
use std::sync::RwLock;

/// Global service registry instance
#[cfg(not(test))]
static SERVICE_REGISTRY: Lazy<Arc<RwLock<Option<ServiceRegistry>>>> =
    Lazy::new(|| Arc::new(RwLock::new(None)));

#[cfg(test)]
thread_local! {
    /// Registry of the current test thread
    static SERVICE_REGISTRY: std::cell::RefCell<Option<ServiceRegistry>> =
        const { std::cell::RefCell::new(None) };
}

/// Registry containing all global services
#[derive(Clone)]
pub struct ServiceRegistry {
    /// The unified image service for loading and caching images
    pub image_service: Arc<UnifiedImageService>,
}

impl std::fmt::Debug for ServiceRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceRegistry")
            .field("image_service", &"<UnifiedImageService>")
            .finish()
    }
}

impl ServiceRegistry {
    /// Create a new service registry
    pub fn new(image_service: Arc<UnifiedImageService>) -> Self {
        Self { image_service }
    }
}

/// Initialize the global service registry
///
/// This should be called once during application startup
#[cfg(not(test))]
pub fn init_registry(image_service: Arc<UnifiedImageService>) {
    let registry = ServiceRegistry::new(image_service);

    match SERVICE_REGISTRY.write() {
        Ok(mut guard) => {
            *guard = Some(registry);
        }
        _ => {
            log::error!("Failed to initialize service registry");
        }
    }
}

/// Initialize the registry of the current test thread
#[cfg(test)]
pub fn init_registry(image_service: Arc<UnifiedImageService>) {
    let registry = ServiceRegistry::new(image_service);

    SERVICE_REGISTRY.with(|slot| *slot.borrow_mut() = Some(registry));
}

/// Get the global image service handle
///
/// Returns None if the registry hasn't been initialized
#[cfg(not(test))]
pub fn get_image_service() -> Option<Arc<UnifiedImageService>> {
    SERVICE_REGISTRY.read().ok().and_then(|guard| {
        guard
            .as_ref()
            .map(|registry| registry.image_service.clone())
    })
}

/// Get the image service of the current test thread
///
/// Returns None if this thread hasn't initialized the registry
#[cfg(test)]
pub fn get_image_service() -> Option<Arc<UnifiedImageService>> {
    SERVICE_REGISTRY.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|registry| registry.image_service.clone())
    })
}
