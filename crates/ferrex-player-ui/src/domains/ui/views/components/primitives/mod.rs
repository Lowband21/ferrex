//! Small adapters shared by production contextual surfaces.
//! Selection belongs to the domain; focus belongs to the caller's input scope.
pub(crate) mod control;
mod status;
pub(crate) use status::{recovery_action, status_panel};

pub use control::{ControlRole, ControlState, ControlStyle};
pub use ferrex_player_kit::pinned::PinnedPanel;

mod action;
pub(crate) use action::{labelled_action, text_action};
mod material;
pub use action::{action_row, icon_action};
pub use material::material_surface;

mod confirmation;
pub use confirmation::{ConfirmationAction, confirmation_panel};

mod source_controls;
pub use source_controls::{SourceCardAction, SourceControlPaint};

mod form;
pub(crate) use form::form_scrollbar;
pub use form::form_surface;

mod tooltip;
pub use tooltip::hint_tooltip;
