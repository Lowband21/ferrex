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
    /// The front has the signs that turn it to this menu.
    pub(crate) connections_hint: bool,
    pub(crate) unavailable: Unavailable,
    pub(crate) selected: Option<MenuButton>,
    pub(crate) pressed: Option<MenuButton>,
}

/// Home can offer a title before it has a play target. Preserve each
/// button's hit region even when its command is absent.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Unavailable(u8);

impl Unavailable {
    pub(crate) fn from_commands(
        commands: &[Option<super::messages::UiMessage>; 5],
    ) -> Self {
        let mut mask = 0;
        for (i, command) in commands.iter().enumerate() {
            if command.is_none() {
                mask |= 1 << i;
            }
        }
        Self(mask)
    }

    pub(crate) fn without(self, button: MenuButton) -> Self {
        Self(self.0 | (1 << button.shader_index()))
    }

    pub(crate) fn allows(self, button: MenuButton) -> bool {
        self.0 & (1 << button.shader_index()) == 0
    }

    pub(crate) fn shader_bits(self) -> f32 {
        f32::from(self.0)
    }
}

/// Menu button identifiers matching shader constants
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuButton {
    Play = 0,
    Details = 1,
    Watched = 2,
    Save = 3,
    Connections = 4,
}

impl MenuButton {
    pub const TENFOOT_ACTIONS: [Self; 4] =
        [Self::Play, Self::Details, Self::Save, Self::Connections];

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
            4 => Some(MenuButton::Connections),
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
