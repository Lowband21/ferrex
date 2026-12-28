//! A transient sidebar stop owned by the page's vertical scroll surface.
use super::{HeaderTarget, Route, tenfoot};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        self, catalog,
        shell_ui::remote_scope,
        views::{library_surface, virtual_carousel::animator::SnapAnimator},
    },
    state::State,
};
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(crate) struct Shortcut {
    owner: Option<Id>,
    pending: Option<Instant>,
    shown: bool,
    pub(crate) opacity: f32,
    fade: SnapAnimator,
}

impl Shortcut {
    pub(crate) fn available(&self) -> bool {
        self.shown && self.opacity > 0.0
    }

    pub(crate) fn needs_frame(&self) -> bool {
        self.pending.is_some() || self.fade.needs_frame()
    }

    fn update(
        &mut self,
        y: f32,
        height: f32,
        now: Instant,
        reduce_motion: bool,
    ) {
        // Require a screenful for 120 ms. Once shown, keep it through small
        // reversals until less than half a screen remains above the viewport.
        let show = if self.shown {
            y > height * 0.5
        } else if y >= height {
            now.duration_since(*self.pending.get_or_insert(now))
                >= Duration::from_millis(120)
        } else {
            self.pending = None;
            false
        };
        let target = if show { 1.0 } else { 0.0 };
        if show != self.shown {
            self.pending = None;
            self.shown = show;
            self.fade.start_at(self.opacity, target, 160, 3, now);
        }
        if reduce_motion && self.fade.needs_frame() {
            self.opacity = target;
            self.fade.cancel();
        } else if let Some(opacity) = self.fade.tick_at(now) {
            self.opacity = opacity;
        }
    }
}

fn viewport(state: &State) -> Option<(&Id, f32, f32)> {
    let ui = &state.domains.ui.state;
    let shell = &ui.tenfoot_shell;
    let search = &state.domains.search.state;
    if !tenfoot::sidebar_visible(state)
        || tenfoot::access::active(state)
        || ui::messages::subscriptions::covered(state)
        || shell.confirm_sign_out
        || shell.browse_library_picker
        || ui.poster_menu_open.is_some()
        || search.presentation.is_overlay()
        || (search.presentation.is_open()
            && (search.tenfoot_keyboard.is_open()
                || ui.search_sessions.confirm_clear
                || ui::shell_ui::search_keyboard::child(state).is_some()))
        || crate::remote::controller::is_open(state)
        || ui::channels::player_recovery_visible(state)
        || ui::sharing::remote_scene(state).is_some()
        || ui::artwork::remote::active(state)
    {
        return None;
    }
    Some(match tenfoot::route(state)? {
        Route::Home => {
            let page = &ui.tenfoot_home;
            (&page.scrollable_id, page.scroll_y, page.viewport_height)
        }
        Route::Detail => {
            let page = &ui.tenfoot_detail;
            if page.options_open() {
                return None;
            }
            (&page.scrollable_id, page.scroll_y, page.viewport_height)
        }
        Route::Settings => {
            let page = &shell.settings;
            (&page.scrollable_id, page.scroll_y, page.viewport_height)
        }
        Route::Browse(_) | Route::Collection(_) | Route::Collections => {
            let surface = if catalog::visible(state) {
                catalog::page_grid(state)?
            } else {
                if ui.show_filter_panel
                    && matches!(tenfoot::route(state), Some(Route::Browse(_)))
                {
                    return None;
                }
                library_surface::retained(state)
                    .surfaces
                    .get(&tenfoot::library_surface_id(state)?)?
            };
            (
                &surface.scroll_id,
                surface.scroll_y,
                surface.viewport_height,
            )
        }
        Route::Channels | Route::Search => {
            let point =
                shell.remote.get(&remote_scope::current_scene(state)?)?;
            let page = point.page.as_ref()?;
            (&page.id, point.offsets.get(&page.id)?.y, page.height)
        }
        Route::Playback => return None,
    })
}

pub(crate) fn synchronize(state: &mut State, now: Instant) {
    let Some((id, y, height)) = viewport(state) else {
        let shell = &mut state.domains.ui.state.tenfoot_shell;
        if shell.back_to_top.owner.is_some() {
            shell.back_to_top = Shortcut::default();
        }
        if shell.header_focus == Some(HeaderTarget::BackToTop) {
            shell.header_focus = None;
        }
        return;
    };
    let changed = state
        .domains
        .ui
        .state
        .tenfoot_shell
        .back_to_top
        .owner
        .as_ref()
        != Some(id);
    let owner = changed.then(|| id.clone());
    let shell = &mut state.domains.ui.state.tenfoot_shell;
    if owner.is_some() {
        shell.back_to_top = Shortcut {
            owner,
            ..Default::default()
        };
    }
    shell.back_to_top.update(
        y,
        if height > 0.0 {
            height
        } else {
            state.window_size.height.max(1.0)
        },
        now,
        state.domains.settings.display.reduce_poster_motion,
    );
    if shell.header_focus == Some(HeaderTarget::BackToTop)
        && !shell.back_to_top.available()
    {
        shell.header_focus = Some(HeaderTarget::Search);
    }
}

pub(super) fn activate(state: &mut State) -> Task<DomainMessage> {
    // Pointer presses and controller events can arrive after a page change.
    synchronize(state, Instant::now());
    let shell = &mut state.domains.ui.state.tenfoot_shell;
    if !shell.back_to_top.available() {
        return Task::none();
    }
    let Some(id) = shell.back_to_top.owner.clone() else {
        return Task::none();
    };
    shell.header_focus = None;
    let focus = match tenfoot::route(state) {
        Some(Route::Home) => return tenfoot::home::back_to_top(state),
        Some(Route::Detail) => {
            tenfoot::detail::back_to_top(state);
            Task::none()
        }
        Some(Route::Settings) => {
            tenfoot::settings::back_to_top(state);
            Task::none()
        }
        Some(Route::Browse(_) | Route::Collections | Route::Collection(_)) => {
            tenfoot::components::navigation::back_to_top(state)
        }
        Some(Route::Channels | Route::Search) => {
            remote_scope::back_to_top(state)
        }
        _ => return Task::none(),
    };
    Task::batch([focus, scroll_to(id, AbsoluteOffset { x: 0.0, y: 0.0 })])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_excursions_cancel_and_fade_out_removes_the_action_immediately() {
        let mut shortcut = Shortcut::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        shortcut.update(600.0, 600.0, at(0), false);
        assert!(shortcut.needs_frame());
        shortcut.update(599.0, 600.0, at(110), false);
        assert!(!shortcut.needs_frame());
        shortcut.update(900.0, 600.0, at(120), false);
        shortcut.update(900.0, 600.0, at(230), false);
        assert!(!shortcut.available());
        shortcut.update(900.0, 600.0, at(240), false);
        shortcut.update(450.0, 600.0, at(320), false);
        assert!(shortcut.available());
        assert!(shortcut.opacity > 0.0 && shortcut.opacity < 1.0);
        shortcut.update(301.0, 600.0, at(420), false);
        assert_eq!(shortcut.opacity, 1.0);
        assert!(!shortcut.needs_frame());
        shortcut.update(300.0, 600.0, at(430), false);
        assert!(!shortcut.available());
        assert!(shortcut.needs_frame() && shortcut.opacity > 0.0);
        shortcut.update(0.0, 600.0, at(620), false);
        assert_eq!(shortcut.opacity, 0.0);
        assert!(!shortcut.needs_frame());
    }

    #[tokio::test]
    async fn desktop_and_covered_or_replaced_pages_have_no_shortcut() {
        use crate::{
            domains::ui::{
                home_rows::runtime::layout::tests::fixture, types::ViewState,
            },
            state::InterfaceMode,
        };
        let mut state = fixture().await;
        state.domains.settings.display.reduce_poster_motion = true;
        let ui = &mut state.domains.ui.state;
        ui.view = ViewState::UserSettings;
        ui.tenfoot_shell.settings.scroll_y = 900.0;
        ui.tenfoot_shell.settings.viewport_height = 450.0;
        state.interface_mode = InterfaceMode::Desktop;
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        let shown = |s: &State| {
            super::super::header_targets(s).contains(&HeaderTarget::BackToTop)
        };
        synchronize(&mut state, at(0));
        assert!(!shown(&state));
        assert!(
            !state
                .domains
                .ui
                .state
                .tenfoot_shell
                .back_to_top
                .needs_frame()
        );
        state.interface_mode = InterfaceMode::TenFoot;
        synchronize(&mut state, at(10));
        synchronize(&mut state, at(140));
        assert!(shown(&state));
        state.domains.ui.state.tenfoot_shell.confirm_sign_out = true;
        drop(activate(&mut state));
        assert!(!shown(&state));
        assert_eq!(
            state.domains.ui.state.tenfoot_shell.settings.scroll_y,
            900.0
        );
        state.domains.ui.state.tenfoot_shell.confirm_sign_out = false;
        synchronize(&mut state, at(150));
        synchronize(&mut state, at(300));
        assert!(shown(&state));
        state.domains.ui.state.view = ViewState::Library;
        synchronize(&mut state, at(310));
        assert!(!shown(&state));
    }
}
