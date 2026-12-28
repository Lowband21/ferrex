//! Small adapters shared by production contextual surfaces.
//! Selection belongs to the domain; focus belongs to the caller's input scope.
pub(crate) mod control;

pub use control::{ControlRole, ControlState, ControlStyle};
pub use ferrex_player_kit::pinned::PinnedPanel;

mod action;
pub(crate) use action::{
    COUCH_LIST, couch_button, couch_choice, couch_entry, couch_helper,
    text_action,
};

mod form;
pub(crate) use form::form_scrollbar;

mod tooltip;
pub use tooltip::hint_tooltip;
