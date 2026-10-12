//! Bounded desktop Home preparation using the retained Core row service.
//!
//! Viewport demand and presentation identities never claim global catalogue
//! readiness. Only an explicit card action prepares its selected canonical
//! reference. Existing shell/tab state remains the exact return owner.

pub(crate) mod actions;
pub mod demand;
pub(crate) mod geometry;
pub mod presentation;
pub(crate) mod runtime;
pub(crate) mod view;

#[cfg(test)]
mod tests;
