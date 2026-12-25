//! How posters and lists look.

pub mod messages;
pub mod state;
pub mod update;

pub use messages::DisplayMessage;
pub use state::DisplayState;

use crate::common::messages::DomainUpdateResult;
use crate::state::State;

/// Display section marker for type-safe section identification
#[derive(Debug)]
pub struct DisplaySection;

/// Update display settings state
pub fn update(
    state: &mut State,
    message: DisplayMessage,
) -> DomainUpdateResult {
    update::handle_message(state, message)
}
