mod desktop;
pub(crate) use desktop::DesktopMenu;
pub mod messages;
pub mod state;
pub mod update;

pub use messages::PosterMenuMessage;
pub use state::PosterMenuState;
pub use update::poster_menu_update;

use crate::infra::constants;

/// A stalled frame must not strand an unfinished poster transition after its
/// incidental redraw keepalive expires.
pub(crate) fn needs_animation_frame<'a>(
    now: std::time::Instant,
    keepalive_until: Option<std::time::Instant>,
    menus: impl IntoIterator<Item = &'a PosterMenuState>,
) -> bool {
    keepalive_until.is_some_and(|until| until >= now)
        || menus.into_iter().any(|menu| !menu.is_settled())
}

/// The same hit regions serve pointer, keyboard and couch input. Keep the
/// couch selection and typography independent from desktop interaction.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct MenuAppearance {
    pub(crate) controller: bool,
    pub(crate) selected: Option<MenuButton>,
    pub(crate) pressed: Option<MenuButton>,
}

/// Menu button identifiers matching shader constants
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuButton {
    Play = 0,
    Details = 1,
    Watched = 2,
    Save = 3,
    Edit = 4, // Not implemented
}

impl MenuButton {
    pub const TENFOOT_ACTIONS: [Self; 3] =
        [MenuButton::Play, MenuButton::Details, MenuButton::Save];

    /// Returns true when the menu has no implemented action for this row.
    pub fn is_disabled(&self) -> bool {
        matches!(self, MenuButton::Edit)
    }

    pub fn next_tenfoot_action(self) -> Self {
        let actions = Self::TENFOOT_ACTIONS;
        let current = actions
            .iter()
            .position(|button| *button == self)
            .unwrap_or(0);
        actions[(current + 1).min(actions.len() - 1)]
    }

    pub fn previous_tenfoot_action(self) -> Self {
        let actions = Self::TENFOOT_ACTIONS;
        let current = actions
            .iter()
            .position(|button| *button == self)
            .unwrap_or(0);
        actions[current.saturating_sub(1)]
    }

    /// Stable shader index matching the WGSL button constants.
    pub fn shader_index(self) -> i32 {
        self as i32
    }

    /// Get button index from normalized y position.
    /// Uses centralized constants from `crate::infra::constants::menu`.
    pub fn from_position(y: f32) -> Option<Self> {
        constants::menu::button_from_y(y).and_then(|i| match i {
            0 => Some(MenuButton::Play),
            1 => Some(MenuButton::Details),
            2 => Some(MenuButton::Watched),
            3 => Some(MenuButton::Save),
            4 => Some(MenuButton::Edit),
            _ => None,
        })
    }

    /// Check if position is within button x bounds.
    /// Uses centralized constants from `crate::infra::constants::menu`.
    pub fn in_x_bounds(x: f32) -> bool {
        constants::menu::in_x_bounds(x)
    }
}

/// Explicit interaction phase - replaces boolean flags for clearer state management.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InteractionPhase {
    /// Animating toward target via direct spring physics.
    /// Used after single clicks or when settled.
    Idle,

    /// Right mouse button being held - continuous acceleration.
    Holding,

    /// Released after hold - uses periodic potential (sin-based gravity wells)
    /// for multi-rotation settling. If must_reach_opposite is true, will nudge
    /// toward the opposite face if settling on the same face we started from.
    Settling { must_reach_opposite: bool },
}
