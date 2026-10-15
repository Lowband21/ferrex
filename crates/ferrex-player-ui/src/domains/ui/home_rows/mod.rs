//! Bounded desktop Home preparation using the retained Core row service.
//!
//! Viewport demand and presentation identities never claim global catalogue
//! readiness. Only an explicit card action prepares its selected canonical
//! reference. Existing shell/tab state remains the exact return owner.

pub(crate) mod actions;
pub(crate) mod channel_card;
pub mod demand;
pub(crate) mod geometry;
pub mod presentation;
pub(crate) mod runtime;
pub(crate) mod view;
pub use geometry::observe_channel_slots;
pub(crate) use runtime::channels::{
    artwork_presentation as channel_artwork_presentation,
    programme_metadata as channel_programme_metadata,
};

pub use presentation::{
    ChannelAction, ChannelCard, ChannelFocus, ChannelKey, ChannelKind,
    ChannelSlot, ChannelViewport, ConfiguredChannels,
};
pub use runtime::channels::{
    CardStatus as ChannelCardStatus, Status as ChannelStatus,
    action as channel_action, card as channel_card,
    card_status as channel_card_status, configured as configured_channels,
    demand as channel_demand, entries as channel_entries,
    error as channel_error, focused as channel_focus, retry as retry_channels,
    slot_action as channel_slot_action, slot_card as channel_slot_card,
    slot_status as channel_slot_status, slots as configured_channel_slots,
    status as channel_status,
};

#[cfg(test)]
mod tests;
