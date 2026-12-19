//! Process-local remote transport. Only the actor owns coordination state.
mod actor;
mod link;
mod party;
mod party_progress;
pub use actor::RemoteHub;
pub use link::upgrade;
