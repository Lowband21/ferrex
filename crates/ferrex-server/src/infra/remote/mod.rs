//! Process-local remote transport. Only the actor owns coordination state.
mod actor;
mod link;
mod party;
mod party_progress;
mod party_store;
pub use actor::RemoteHub;
pub use ferrex_remote_core::hub::StoryParty;
pub use link::{story_device, upgrade};
