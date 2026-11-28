use std::time::{Duration, Instant};

use super::UiMessage;
use crate::domains::search::keyboard::TenFootKeyboardDirection;
use crate::domains::ui::shell_ui::Scope;
use crate::domains::ui::{
    feedback_ui::FeedbackMessage, interaction_ui::InteractionMessage,
};

use crate::{
    common::{
        controller_input::{
            ControllerButton, ControllerEvent, ControllerInputMapper,
        },
        focus::SpatialAction,
        messages::DomainMessage,
    },
    domains::{
        search::messages::SearchMessage,
        ui::{
            motion_controller::messages::{
                Direction as Dir, MotionMessage as KM,
            },
            shell_ui::UiShellMessage,
            tabs::{TabId, TabState},
            types::ViewState,
            views::{
                tenfoot::detail::is_tenfoot_detail_route,
                virtual_carousel::{
                    messages::VirtualCarouselMessage as VCM, types::CarouselKey,
                },
            },
        },
    },
    state::State,
};

use iced::{
    Subscription,
    event::{self, Event as RuntimeEvent, Status as EventStatus},
    keyboard::{self, Key, key::Named},
    window,
};

#[cfg(feature = "debug-cache-overlay")]
use iced::time;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    subscription_with_keyboard(state, true)
}

/// Preview scopes can own keyboard input without dropping window or animation events.
pub fn subscription_with_keyboard(
    state: &State,
    keyboard_enabled: bool,
) -> Subscription<DomainMessage> {
    // The modal widget owns input while preserving window/animation events.
    let keyboard_enabled = keyboard_enabled
        && !(state.domains.ui.state.collection_save.visible
            || crate::domains::ui::collections::authoring::browse_save_visible(
                state,
            ));
    let mut subscriptions = vec![];
    if !state.interface_mode.is_tenfoot() {
        subscriptions.push(event::listen_with(|event, _, _| match event {
            RuntimeEvent::Keyboard(keyboard::Event::ModifiersChanged(
                modifiers,
            )) => Some(DomainMessage::Ui(
                super::super::bulk_watch::Message::Modifiers(modifiers).into(),
            )),
            _ => None,
        }));
    }
    if keyboard_enabled {
        subscriptions.push(
            crate::domains::ui::settings_ui::keyboard::subscription(state),
        );
        subscriptions.push(
            crate::domains::ui::channels::personal_root::keyboard_subscription(
                state,
            ),
        );
    }
    subscriptions.push(
        crate::domains::ui::channels::personal_root::subscription(state),
    );
    let mut needs_frame_tick = false;
    let search_open = state.domains.search.state.presentation.is_open();
    let tenfoot_home_active =
        crate::domains::ui::views::tenfoot::is_home(state);
    let tenfoot_shell_active = state.interface_mode.is_tenfoot();
    let tenfoot_detail_active = is_tenfoot_detail_route(state);
    let tenfoot_playback_surface_active = state.interface_mode.is_tenfoot()
        && matches!(
            state.domains.ui.state.view,
            ViewState::Player
                | ViewState::LoadingVideo { .. }
                | ViewState::VideoError { .. }
        );

    // Delegate window lifecycle subscriptions (resize, move, focus) to the
    // window management module so secondary windows stay isolated
    subscriptions.push(
        crate::domains::ui::windows::subscriptions::subscription(state),
    );

    // Search surface keyboard interactions (overlay or detached window)
    if keyboard_enabled && search_open && state.interface_mode.is_tenfoot() {
        let tenfoot_search_overlay = state.interface_mode.is_tenfoot()
            && state.domains.search.state.presentation.is_overlay();
        let tenfoot_keyboard_open = tenfoot_search_overlay
            && state.domains.search.state.tenfoot_keyboard.is_open();
        let expected_window = state
            .windows
            .get(crate::common::input_focus::search_window(state));
        let header =
            state.domains.ui.state.tenfoot_shell.header_focus.is_some()
                && matches!(state.domains.ui.state.view, ViewState::Search(_))
                && crate::domains::ui::shell_ui::search_keyboard::child(state)
                    .is_none()
                && !state.domains.search.state.tenfoot_keyboard.is_open();
        subscriptions.push(
            event::listen_with(|event, status, window| {
                Some((event, status, window))
            })
            .with((
                expected_window,
                tenfoot_search_overlay,
                tenfoot_keyboard_open,
                header,
            ))
            .map(
                |(
                    (expected, overlay, keyboard, header),
                    (event, status, window),
                )| {
                    if Some(window) != expected
                        || status == EventStatus::Captured
                    {
                        DomainMessage::NoOp
                    } else if header {
                        tenfoot_shell_key_handler(event, status, window)
                            .unwrap_or(DomainMessage::NoOp)
                    } else {
                        search_surface_key_handler(event, overlay, keyboard)
                            .unwrap_or(DomainMessage::NoOp)
                    }
                },
            ),
        );
    }

    // Watch for close requests and close only our search window
    if let Some(search_id) = state.search_window_id {
        subscriptions.push(iced::window::close_requests().with(search_id).map(
            |(search_id, id)| {
                if id == search_id {
                    DomainMessage::Ui(UiShellMessage::CloseSearch.into())
                } else {
                    DomainMessage::NoOp
                }
            },
        ));
    }

    let in_grid_context = !tenfoot_shell_active
        && !search_open
        && !tenfoot_home_active
        && !tenfoot_detail_active
        && matches!(state.domains.ui.state.view, ViewState::Library)
        && matches!(state.domains.ui.state.scope, Scope::Library(_))
        && matches!(state.tab_manager.active_tab_id(), TabId::Library(_));

    if keyboard_enabled && in_grid_context {
        subscriptions.push(event::listen_with(main_window_grid_key_handler));
    }

    if keyboard_enabled
        && !search_open
        && tenfoot_shell_active
        && !tenfoot_playback_surface_active
    {
        subscriptions.push(event::listen_with(tenfoot_shell_key_handler));
    }

    if keyboard_enabled
        && !search_open
        && !tenfoot_shell_active
        && !tenfoot_playback_surface_active
    {
        if keyboard_enabled {
            subscriptions.push(event::listen_with(carousel_key_handler));
        }

        // Track mouse movement globally to gate hover-driven focus switches
        subscriptions.push(event::listen_with(mouse_moved_handler));
    }

    // All tab focus navigation (Up/Down to move between carousels)
    let in_all_curated = !search_open
        && !tenfoot_shell_active
        && !tenfoot_playback_surface_active
        && matches!(state.domains.ui.state.scope, Scope::Home)
        && matches!(state.tab_manager.active_tab_id(), TabId::Home);
    // Scope and tab stay Home on detail pages, Settings, Channels and the
    // desktop player, so also require Home to be the shown view.
    if keyboard_enabled
        && in_all_curated
        && crate::domains::ui::home_rows::runtime::active(state)
    {
        subscriptions.push(event::listen_with(home_focus_key_handler));
        if crate::domains::ui::home_rows::runtime::row_info_visible(state) {
            subscriptions.push(event::listen_with(home_row_info_key_handler));
        }
    }

    #[cfg(feature = "debug-cache-overlay")]
    {
        subscriptions.push(
            time::every(Duration::from_secs(5))
                .map(|_| DomainMessage::Ui(UiMessage::CacheOverlayTick)),
        );
    }

    // Frame-synchronized ticking for any per-frame motion/animation. We only
    // subscribe once, then dispatch work via `UiMessage::FrameTick`.
    if state.domains.ui.state.motion_controller.is_active() {
        needs_frame_tick = true;
    }

    // Motion ticking for virtual carousels (All view active carousel, seasons/episodes)
    let mut carousel_motion_active = false;
    {
        use ViewState::*;
        let mut keys: Vec<CarouselKey> =
            match state.domains.ui.state.view.clone() {
                SeriesDetail { series_id, .. } => {
                    vec![CarouselKey::ShowSeasons(series_id.to_uuid())]
                }
                SeasonDetail { season_id, .. } => {
                    vec![CarouselKey::SeasonEpisodes(season_id.to_uuid())]
                }
                _ => Vec::new(),
            };
        // If in All view (curated), include its active carousel key
        if !tenfoot_home_active
            && !tenfoot_detail_active
            && matches!(state.domains.ui.state.scope, Scope::Home)
            && matches!(state.tab_manager.active_tab_id(), TabId::Home)
            && let Some(TabState::Home(all_state)) =
                state.tab_manager.get_tab(TabId::Home)
            && let Some(k) = all_state.focus.active_carousel.clone()
        {
            keys.push(k);
        }
        if !keys.is_empty() {
            let reg = &state.domains.ui.state.carousel_registry;
            let mut any_active = false;
            for key in keys {
                let scroller_active = reg
                    .get_scroller(&key)
                    .map(|s| s.is_active())
                    .unwrap_or(false);
                let animator_active = reg
                    .get_animator(&key)
                    .map(|a| a.is_active())
                    .unwrap_or(false);

                if scroller_active || animator_active {
                    any_active = true;
                    break;
                }
            }
            if any_active {
                carousel_motion_active = true;
            }
        }
    }
    if carousel_motion_active {
        needs_frame_tick = true;
    }

    // Vertical snapping for All view focus changes and poster keep alive
    let mut home_focus_anim_active = false;
    if in_all_curated
        && let Some(TabState::Home(all_state)) =
            state.tab_manager.get_tab(TabId::Home)
        && all_state.focus.vertical_animator.is_active()
    {
        home_focus_anim_active = true;
    }
    if home_focus_anim_active {
        needs_frame_tick = true;
    }

    let poster_anim_active = crate::domains::ui::menu::needs_animation_frame(
        Instant::now(),
        state.domains.ui.state.poster_anim_active_until,
        state.domains.ui.state.poster_menu_states.values(),
    );

    if poster_anim_active {
        needs_frame_tick = true;
    }

    let transitions_active = state
        .domains
        .ui
        .state
        .background_shader_state
        .color_transitions
        .is_transitioning()
        || state
            .domains
            .ui
            .state
            .background_shader_state
            .backdrop_transitions
            .is_transitioning()
        || state
            .domains
            .ui
            .state
            .background_shader_state
            .gradient_transitions
            .is_transitioning()
        || poster_anim_active;
    if transitions_active {
        needs_frame_tick = true;
    }

    if needs_frame_tick {
        subscriptions.push(
            window::frames().map(|instant| {
                DomainMessage::Ui(UiMessage::FrameTick(instant))
            }),
        );
    }

    // Toast expiry subscription - tick every 100ms when toasts are active
    if state.domains.ui.state.toast_manager.has_toasts() {
        subscriptions.push(
            iced::time::every(Duration::from_millis(100))
                .map(|_| DomainMessage::Ui(FeedbackMessage::ToastTick.into())),
        );
    }

    Subscription::batch(subscriptions)
}

// The three handlers below replace `event::listen().map(..)` subscriptions.
// `listen()` forwarded only `EventStatus::Ignored` events, and each closure
// mapped every forwarded event it did not match (other keys, modified
// presses, arrow and other key releases, mouse buttons, wheel and window
// events, and cursor motion in the two keyboard closures) to
// `DomainMessage::NoOp`, so one event could yield up to three NoOps, each
// running the full post-reducer tail and a view rebuild. Each handler keeps
// the same Ignored-only filter and returns `Some` only for arms that produced
// a real message before; everything else is discarded by the subscription.
//
// A NoOp did no reducer work, so its tail pass only mattered to tail work
// that is time-throttled and can skip a pass whose demand changed. That is
// `home_rows::runtime::prefetch` and `wide_images::prefetch`: each skips
// work within 33 ms of its last demand.
// - Home (desktop only; these handlers are never subscribed in ten-foot):
//   `wide_images::prefetch` is inert (`browse_controls::active` is false).
//   `home_rows` demand is the `desktop_visible` report minus loaded images,
//   sized by the poster-quality setting and display pixel ratio.
//   The visible set only changes through a real `LayoutVisible` message,
//   published by the slot observer widget whenever its report or context key
//   (snapshot, visit, input generation, window size, scale) changes, and
//   installing an accepted report clears `image_at`, so that pass is never
//   throttled. Carousel and home-focus motion keeps `FrameTick`s running
//   until it settles, and image loads (real `UnifiedImageLoaded` messages)
//   only remove entries. Input and visibility changes therefore never relied
//   on a NoOp pass. A pixel-ratio or poster-quality message whose pass is
//   throttled waits for the next real message; before, an incidental
//   uncaptured event could have run that pass sooner.
// - Desktop `Scope::Library` / `Scope::BrowseAll` in Wide mode:
//   `wide_images` demand follows the scroll offset, and only a new display
//   pixel ratio resets its throttle. Library Up/Down releases are real
//   `KineticScroll(Stop)` messages and kinetic motion keeps `FrameTick`s
//   running; a NoOp from the same event saw the same state and throttle
//   window as the real message. A scroll change whose pass is throttled
//   waits for the next real message (frame tick, image load, `MouseMoved`,
//   scroll or input). An incidental uncaptured event after the scroll, such
//   as an unrelated key release, no longer re-runs the tail; it never
//   provided a timed trailing pass either.

/// Virtual-carousel arrows and boost outside the grid and ten-foot surfaces.
fn carousel_key_handler(
    event: RuntimeEvent,
    status: EventStatus,
    _window: window::Id,
) -> Option<DomainMessage> {
    if !matches!(status, EventStatus::Ignored) {
        return None;
    }
    let message = match event {
        RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            ..
        }) => {
            if modifiers.control() || modifiers.alt() || modifiers.logo() {
                return None;
            }
            match key {
                // Kinetic hold is disabled: step by one item with snap.
                Key::Named(Named::ArrowRight) if modifiers.shift() => {
                    VCM::NextPageActive
                }
                Key::Named(Named::ArrowRight) => VCM::NextItemActive,
                Key::Named(Named::ArrowLeft) if modifiers.shift() => {
                    VCM::PrevPageActive
                }
                Key::Named(Named::ArrowLeft) => VCM::PrevItemActive,
                Key::Named(Named::Shift) => VCM::SetBoostActive(true),
                _ => return None,
            }
        }
        RuntimeEvent::Keyboard(keyboard::Event::KeyReleased {
            key: Key::Named(Named::Shift),
            modifiers,
            ..
        }) => {
            if modifiers.control() || modifiers.alt() || modifiers.logo() {
                return None;
            }
            // Arrow releases are ignored while kinetic hold is disabled.
            VCM::SetBoostActive(false)
        }
        _ => return None,
    };
    Some(DomainMessage::Ui(UiMessage::VirtualCarousel(message)))
}

/// Global pointer movement gates hover-driven focus switches.
fn mouse_moved_handler(
    event: RuntimeEvent,
    status: EventStatus,
    _window: window::Id,
) -> Option<DomainMessage> {
    if !matches!(status, EventStatus::Ignored) {
        return None;
    }
    matches!(
        event,
        RuntimeEvent::Mouse(iced::mouse::Event::CursorMoved { .. })
    )
    .then(|| DomainMessage::Ui(InteractionMessage::MouseMoved.into()))
}

/// Home curated-row focus (Up/Down moves between carousels).
fn home_focus_key_handler(
    event: RuntimeEvent,
    status: EventStatus,
    _window: window::Id,
) -> Option<DomainMessage> {
    if !matches!(status, EventStatus::Ignored) {
        return None;
    }
    let RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
        key,
        modifiers,
        ..
    }) = event
    else {
        return None;
    };
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }
    let message = match key {
        Key::Named(Named::ArrowDown) => InteractionMessage::HomeFocusNext,
        Key::Named(Named::ArrowUp) => InteractionMessage::HomeFocusPrev,
        _ => return None,
    };
    Some(DomainMessage::Ui(message.into()))
}

fn tenfoot_spatial_action_for_key(
    key: Key,
    allow_search: bool,
    allow_menu: bool,
) -> Option<SpatialAction> {
    let button =
        tenfoot_controller_button_for_key(key, allow_search, allow_menu)?;
    Some(
        ControllerInputMapper::new()
            .handle_event(ControllerEvent::ButtonPressed(button)),
    )
}

fn tenfoot_controller_button_for_key(
    key: Key,
    allow_search: bool,
    allow_menu: bool,
) -> Option<ControllerButton> {
    match key {
        Key::Named(Named::ContextMenu) if allow_menu => {
            Some(ControllerButton::Start)
        }
        Key::Named(Named::ArrowUp) => Some(ControllerButton::DPadUp),
        Key::Named(Named::ArrowDown) => Some(ControllerButton::DPadDown),
        Key::Named(Named::ArrowLeft) => Some(ControllerButton::DPadLeft),
        Key::Named(Named::ArrowRight) => Some(ControllerButton::DPadRight),
        Key::Named(Named::Enter) | Key::Named(Named::Space) => {
            Some(ControllerButton::South)
        }
        Key::Named(Named::Escape) | Key::Named(Named::Backspace) => {
            Some(ControllerButton::East)
        }
        Key::Character(value)
            if allow_search
                && (value == "/" || value.eq_ignore_ascii_case("s")) =>
        {
            Some(ControllerButton::Select)
        }
        Key::Character(value)
            if allow_menu && value.eq_ignore_ascii_case("m") =>
        {
            Some(ControllerButton::Start)
        }
        Key::Character(value) if value == " " => Some(ControllerButton::South),
        Key::Character(value) if value.eq_ignore_ascii_case("b") => {
            Some(ControllerButton::East)
        }
        _ => None,
    }
}

fn tenfoot_shell_key_handler(
    event: RuntimeEvent,
    status: EventStatus,
    window: iced::window::Id,
) -> Option<DomainMessage> {
    if !matches!(status, EventStatus::Ignored) {
        return None;
    }
    let RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
        key,
        modifiers,
        repeat,
        ..
    }) = event
    else {
        return None;
    };
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }
    let action = tenfoot_spatial_action_for_key(key, true, true)?;
    Some(DomainMessage::Ui(
        UiShellMessage::TenFoot(
            crate::domains::ui::shell_ui::tenfoot::Message::WindowInput {
                window,
                action,
                repeat,
            },
        )
        .into(),
    ))
}

pub(crate) fn search_surface_key_handler(
    event: RuntimeEvent,
    tenfoot_search_overlay: bool,
    tenfoot_keyboard_open: bool,
) -> Option<DomainMessage> {
    use iced::keyboard::key::Named;

    if let RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
        key,
        modifiers,
        ..
    }) = event
    {
        if !tenfoot_search_overlay
            && modifiers.control()
            && !modifiers.alt()
            && !modifiers.logo()
            && matches!(&key, Key::Character(value) if value.eq_ignore_ascii_case("s"))
        {
            return Some(DomainMessage::Ui(super::super::collection_save::CollectionSaveMessage::OpenSelectedSearch.into()));
        }
        if modifiers.control() || modifiers.alt() || modifiers.logo() {
            return None;
        }

        if tenfoot_search_overlay && tenfoot_keyboard_open {
            return match key {
                Key::Named(Named::Escape) => {
                    Some(DomainMessage::Search(SearchMessage::HandleEscape))
                }
                Key::Named(Named::Enter) => Some(DomainMessage::Search(
                    SearchMessage::TenFootKeyboardActivate,
                )),
                Key::Named(Named::ArrowUp) => Some(DomainMessage::Search(
                    SearchMessage::TenFootKeyboardMove(
                        TenFootKeyboardDirection::Up,
                    ),
                )),
                Key::Named(Named::ArrowDown) => Some(DomainMessage::Search(
                    SearchMessage::TenFootKeyboardMove(
                        TenFootKeyboardDirection::Down,
                    ),
                )),
                Key::Named(Named::ArrowLeft) => Some(DomainMessage::Search(
                    SearchMessage::TenFootKeyboardMove(
                        TenFootKeyboardDirection::Left,
                    ),
                )),
                Key::Named(Named::ArrowRight) => Some(DomainMessage::Search(
                    SearchMessage::TenFootKeyboardMove(
                        TenFootKeyboardDirection::Right,
                    ),
                )),
                _ => None,
            };
        }

        match key {
            Key::Named(Named::Tab) if !tenfoot_search_overlay => {
                Some(DomainMessage::Search(SearchMessage::ToggleSaveFocus {
                    backward: modifiers.shift(),
                }))
            }
            Key::Named(Named::Escape) => {
                Some(DomainMessage::Search(SearchMessage::HandleEscape))
            }
            Key::Named(Named::Enter) => {
                Some(DomainMessage::Search(SearchMessage::SelectCurrent))
            }
            Key::Named(Named::ArrowUp) => {
                Some(DomainMessage::Search(SearchMessage::SelectPrevious))
            }
            Key::Named(Named::ArrowDown) => {
                Some(DomainMessage::Search(SearchMessage::SelectNext))
            }
            Key::Named(Named::ArrowLeft) | Key::Named(Named::ArrowRight)
                if tenfoot_search_overlay =>
            {
                Some(DomainMessage::Search(SearchMessage::ShowTenFootKeyboard))
            }
            Key::Character(value) if modifiers.shift() => None,
            Key::Character(value) if value.eq_ignore_ascii_case("k") => {
                Some(DomainMessage::Search(SearchMessage::SelectPrevious))
            }
            Key::Character(value) if value.eq_ignore_ascii_case("j") => {
                Some(DomainMessage::Search(SearchMessage::SelectNext))
            }
            _ => None,
        }
    } else {
        None
    }
}

fn main_window_grid_key_handler(
    event: RuntimeEvent,
    status: EventStatus,
    _window: iced::window::Id,
) -> Option<DomainMessage> {
    use iced::keyboard::key::Named;

    if !matches!(status, EventStatus::Ignored) {
        return None;
    }

    match event {
        RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) => {
            if modifiers.control() || modifiers.alt() || modifiers.logo() {
                return None;
            }
            // Ignore OS auto-repeat; motion controller handles continuous motion
            if repeat {
                return None;
            }
            match key {
                Key::Named(Named::ArrowDown) => Some(DomainMessage::Ui(
                    InteractionMessage::KineticScroll(KM::Start(Dir::Down))
                        .into(),
                )),
                Key::Named(Named::ArrowUp) => Some(DomainMessage::Ui(
                    InteractionMessage::KineticScroll(KM::Start(Dir::Up))
                        .into(),
                )),
                Key::Named(Named::Shift) => Some(DomainMessage::Ui(
                    InteractionMessage::KineticScroll(KM::SetBoost(true))
                        .into(),
                )),
                _ => None,
            }
        }
        // A release only ends motion, so it is not gated on modifiers: an
        // arrow let go while Ctrl/Alt is held must still stop the hold.
        RuntimeEvent::Keyboard(keyboard::Event::KeyReleased {
            key, ..
        }) => match key {
            Key::Named(Named::ArrowDown) => Some(DomainMessage::Ui(
                InteractionMessage::KineticScroll(KM::Stop(Dir::Down)).into(),
            )),
            Key::Named(Named::ArrowUp) => Some(DomainMessage::Ui(
                InteractionMessage::KineticScroll(KM::Stop(Dir::Up)).into(),
            )),
            Key::Named(Named::Shift) => Some(DomainMessage::Ui(
                InteractionMessage::KineticScroll(KM::SetBoost(false)).into(),
            )),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{Location, Modifiers, key::Physical};

    fn press(key: Key, modifiers: Modifiers) -> RuntimeEvent {
        RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }
    fn release(key: Key, modifiers: Modifiers) -> RuntimeEvent {
        RuntimeEvent::Keyboard(keyboard::Event::KeyReleased {
            modified_key: key.clone(),
            key,
            physical_key: Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: Location::Standard,
            modifiers,
        })
    }
    fn moved() -> RuntimeEvent {
        RuntimeEvent::Mouse(iced::mouse::Event::CursorMoved {
            position: iced::Point::new(4.0, 2.0),
        })
    }
    fn carousel(message: Option<DomainMessage>) -> Option<VCM> {
        match message? {
            DomainMessage::Ui(UiMessage::VirtualCarousel(message)) => {
                Some(message)
            }
            _ => panic!("carousel handler produced a non-carousel message"),
        }
    }
    fn interaction(
        message: Option<DomainMessage>,
    ) -> Option<InteractionMessage> {
        match message? {
            DomainMessage::Ui(UiMessage::Interaction(message)) => Some(message),
            _ => panic!("handler produced a non-interaction message"),
        }
    }
    type Handler =
        fn(RuntimeEvent, EventStatus, window::Id) -> Option<DomainMessage>;
    const HANDLERS: [Handler; 3] = [
        carousel_key_handler,
        mouse_moved_handler,
        home_focus_key_handler,
    ];

    #[test]
    fn pointer_motion_only_produces_mouse_moved_when_uncaptured() {
        let window = window::Id::unique();
        assert!(matches!(
            interaction(mouse_moved_handler(
                moved(),
                EventStatus::Ignored,
                window
            )),
            Some(InteractionMessage::MouseMoved)
        ));
        assert!(
            mouse_moved_handler(moved(), EventStatus::Captured, window)
                .is_none()
        );
        assert!(
            carousel_key_handler(moved(), EventStatus::Ignored, window)
                .is_none()
        );
        assert!(
            home_focus_key_handler(moved(), EventStatus::Ignored, window)
                .is_none()
        );
        let unrelated = press(Key::Named(Named::Space), Modifiers::empty());
        assert!(
            mouse_moved_handler(unrelated, EventStatus::Ignored, window)
                .is_none()
        );
    }

    #[test]
    fn carousel_keys_keep_their_messages_and_drop_everything_else() {
        let window = window::Id::unique();
        let right = || press(Key::Named(Named::ArrowRight), Modifiers::empty());
        let handle = |event, status| {
            carousel(carousel_key_handler(event, status, window))
        };
        assert!(matches!(
            handle(right(), EventStatus::Ignored),
            Some(VCM::NextItemActive)
        ));
        assert!(handle(right(), EventStatus::Captured).is_none());
        assert!(matches!(
            handle(
                press(Key::Named(Named::ArrowRight), Modifiers::SHIFT),
                EventStatus::Ignored
            ),
            Some(VCM::NextPageActive)
        ));
        assert!(matches!(
            handle(
                press(Key::Named(Named::ArrowLeft), Modifiers::empty()),
                EventStatus::Ignored
            ),
            Some(VCM::PrevItemActive)
        ));
        assert!(matches!(
            handle(
                press(Key::Named(Named::ArrowLeft), Modifiers::SHIFT),
                EventStatus::Ignored
            ),
            Some(VCM::PrevPageActive)
        ));
        assert!(matches!(
            handle(
                press(Key::Named(Named::Shift), Modifiers::SHIFT),
                EventStatus::Ignored
            ),
            Some(VCM::SetBoostActive(true))
        ));
        assert!(matches!(
            handle(
                release(Key::Named(Named::Shift), Modifiers::empty()),
                EventStatus::Ignored
            ),
            Some(VCM::SetBoostActive(false))
        ));
        for ignored in [
            press(Key::Named(Named::Space), Modifiers::empty()),
            press(Key::Named(Named::ArrowRight), Modifiers::CTRL),
            release(Key::Named(Named::ArrowRight), Modifiers::empty()),
            release(Key::Named(Named::ArrowLeft), Modifiers::empty()),
            release(Key::Named(Named::Shift), Modifiers::ALT),
        ] {
            assert!(handle(ignored, EventStatus::Ignored).is_none());
        }
    }

    #[test]
    fn home_focus_keys_keep_their_messages_and_drop_everything_else() {
        let window = window::Id::unique();
        let handle = |event, status| {
            interaction(home_focus_key_handler(event, status, window))
        };
        assert!(matches!(
            handle(
                press(Key::Named(Named::ArrowDown), Modifiers::empty()),
                EventStatus::Ignored
            ),
            Some(InteractionMessage::HomeFocusNext)
        ));
        assert!(matches!(
            handle(
                press(Key::Named(Named::ArrowUp), Modifiers::empty()),
                EventStatus::Ignored
            ),
            Some(InteractionMessage::HomeFocusPrev)
        ));
        assert!(
            handle(
                press(Key::Named(Named::ArrowDown), Modifiers::empty()),
                EventStatus::Captured
            )
            .is_none()
        );
        assert!(
            handle(
                press(Key::Named(Named::ArrowDown), Modifiers::LOGO),
                EventStatus::Ignored
            )
            .is_none()
        );
        assert!(
            handle(
                press(Key::Named(Named::Space), Modifiers::empty()),
                EventStatus::Ignored
            )
            .is_none()
        );
    }

    #[test]
    fn grid_releases_stop_motion_even_with_modifiers_held() {
        let window = window::Id::unique();
        let handle = |event, status| {
            interaction(main_window_grid_key_handler(event, status, window))
        };
        assert!(matches!(
            handle(
                release(Key::Named(Named::ArrowDown), Modifiers::CTRL),
                EventStatus::Ignored
            ),
            Some(InteractionMessage::KineticScroll(KM::Stop(Dir::Down)))
        ));
        assert!(matches!(
            handle(
                release(Key::Named(Named::ArrowUp), Modifiers::ALT),
                EventStatus::Ignored
            ),
            Some(InteractionMessage::KineticScroll(KM::Stop(Dir::Up)))
        ));
        assert!(matches!(
            handle(
                release(Key::Named(Named::Shift), Modifiers::CTRL),
                EventStatus::Ignored
            ),
            Some(InteractionMessage::KineticScroll(KM::SetBoost(false)))
        ));
        // Ctrl+Arrow still does not start a scroll.
        assert!(
            handle(
                press(Key::Named(Named::ArrowDown), Modifiers::CTRL),
                EventStatus::Ignored
            )
            .is_none()
        );
        assert!(matches!(
            handle(
                press(Key::Named(Named::ArrowDown), Modifiers::empty()),
                EventStatus::Ignored
            ),
            Some(InteractionMessage::KineticScroll(KM::Start(Dir::Down)))
        ));
        assert!(
            handle(
                release(Key::Named(Named::ArrowDown), Modifiers::CTRL),
                EventStatus::Captured
            )
            .is_none()
        );
    }

    #[test]
    fn non_input_events_never_become_messages() {
        let window = window::Id::unique();
        let events = || {
            [
                RuntimeEvent::Window(iced::window::Event::Focused),
                RuntimeEvent::Keyboard(keyboard::Event::ModifiersChanged(
                    Modifiers::SHIFT,
                )),
                RuntimeEvent::Mouse(iced::mouse::Event::CursorLeft),
            ]
        };
        for handler in HANDLERS {
            for event in events() {
                for status in [EventStatus::Ignored, EventStatus::Captured] {
                    assert!(handler(event.clone(), status, window).is_none());
                }
            }
        }
    }
}

/// An expanded row is still Home, not a modal. Escape dismisses only its
/// disclosure; an active child surface has already captured or owns the key.
pub(crate) fn home_row_info_key_handler(
    event: RuntimeEvent,
    status: EventStatus,
    _window: window::Id,
) -> Option<DomainMessage> {
    if !matches!(status, EventStatus::Ignored) {
        return None;
    }
    match event {
        RuntimeEvent::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            modifiers,
            repeat: false,
            ..
        }) if !modifiers.control() && !modifiers.alt() && !modifiers.logo() => {
            Some(DomainMessage::Ui(
                crate::domains::ui::shell_ui::UiShellMessage::NavigateBack
                    .into(),
            ))
        }
        _ => None,
    }
}
