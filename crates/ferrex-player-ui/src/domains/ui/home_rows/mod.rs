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

pub use presentation::{ChannelAction, ChannelCard, ChannelKey, ChannelKind};
pub use runtime::channels::{
    CardStatus as ChannelCardStatus, Status as ChannelStatus,
    action as channel_action, card as channel_card,
    card_status as channel_card_status, demand as channel_demand,
    entries as channel_entries, error as channel_error,
    retry as retry_channels, status as channel_status,
};

#[cfg(test)]
mod tests;
