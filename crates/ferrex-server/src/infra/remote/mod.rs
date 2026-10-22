//! Process-local remote transport. Only the actor owns coordination state.
mod actor;
mod link;
pub use actor::RemoteHub;
pub use link::upgrade;
