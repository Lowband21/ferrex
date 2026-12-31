use crate::{
    common::messages::DomainUpdateResult,
    domains::ui::{
        collection_save::CollectionSaveMessage,
        collections::member_media,
        feedback_ui::{FeedbackMessage, ToastNotification},
        home_rows::actions as home_actions,
        library_ui::browse_actions,
        menu::{MenuButton, PosterMenuMessage, PosterMenuState},
        messages::UiMessage,
        playback_ui::PlaybackMessage,
        shell_ui::UiShellMessage,
        types::ViewState,
        views::library_surface::{self, SurfaceId, ViewMode},
    },
    infra::{
        constants::menu::MENU_KEEPALIVE_MS,
        shader_widgets::poster::{PosterFace, PosterInstanceKey, PosterOwner},
    },
    state::State,
};

use ferrex_core::player_prelude::{Media, MediaID, MovieID, SeriesID};
use iced::Task;
use std::time::Instant;
use uuid::Uuid;

/// A poster key is untyped. The repository's owned lookup returns the actual
/// variant, including for runtime overlays, so never infer kind from a probe.
fn resolve_poster_target(
    uuid: Uuid,
    mut lookup: impl FnMut(MediaID) -> Option<MediaID>,
) -> Option<MediaID> {
    let mut resolved = None;
    for probe in [
        MediaID::Movie(MovieID(uuid)),
        MediaID::Series(SeriesID(uuid)),
    ] {
        if let Some(actual) = lookup(probe) {
            if !matches!(actual, MediaID::Movie(_) | MediaID::Series(_))
                || actual.as_uuid() != &uuid
                || resolved.is_some_and(|prior| prior != actual)
            {
                return None;
            }
            resolved = Some(actual);
        }
    }
    resolved
}

fn poster_action_message(
    media: MediaID,
    instance_key: PosterInstanceKey,
    button: MenuButton,
) -> Option<UiMessage> {
    match (button, media) {
        (MenuButton::Play, MediaID::Movie(_)) => {
            Some(PlaybackMessage::PlayMediaWithId(media).into())
        }
        (MenuButton::Play, MediaID::Series(id)) => {
            Some(PlaybackMessage::PlaySeriesNextEpisode(id).into())
        }
        (MenuButton::Details, MediaID::Movie(id)) => {
            Some(UiShellMessage::ViewMovieDetails(id).into())
        }
        (MenuButton::Details, MediaID::Series(id)) => {
            Some(UiShellMessage::ViewTvShow(id).into())
        }
        (MenuButton::Watched, MediaID::Movie(_) | MediaID::Series(_)) => {
            Some(super::super::bulk_watch::Message::Choose(media).into())
        }
        (MenuButton::Save, MediaID::Movie(_) | MediaID::Series(_)) => Some(
            CollectionSaveMessage::OpenFromPoster(media, instance_key).into(),
        ),
        _ => None,
    }
}

fn on_grid(owner: PosterOwner, surface: SurfaceId) -> bool {
    matches!(
        (owner, surface),
        (
            PosterOwner::LibraryGrid | PosterOwner::Browse,
            SurfaceId::Library(_) | SurfaceId::BrowseAll
        ) | (PosterOwner::Collection, SurfaceId::Collection(_))
    )
}

/// A grid removed by reflow receives neither a final tick nor a pointer exit.
/// A poster in another window, such as detached search, can remain open.
pub(crate) fn leave_grid(state: &mut State, surface: SurfaceId) {
    let ui = &mut state.domains.ui.state;
    let leaving = |key: &PosterInstanceKey| on_grid(key.owner, surface);
    if ui.poster_menu_open.as_ref().is_some_and(leaving) {
        ui.poster_menu_open = None;
        ui.tenfoot_home.clear_poster_menu_state();
    }
    ui.poster_menu_states.retain(|key, _| !leaving(key));
    if ui.poster_menu_states.is_empty() {
        ui.poster_anim_active_until = None;
    }
    if ui.hovered_media_id.as_ref().is_some_and(leaving) {
        ui.hovered_media_id = None;
    }
}

/// A stale opening event must not replace another poster's menu or
/// fall through to a lookup by UUID.
fn prepare_menu(state: &mut State, key: &PosterInstanceKey) -> bool {
    match key.owner {
        PosterOwner::Home => home_actions::capture_layout_menu(state, key),
        _ if state.interface_mode.is_tenfoot() => true,
        PosterOwner::Browse => {
            browse_actions::desktop_poster(state, key).is_some()
        }
        PosterOwner::Collection => {
            member_media::poster_target(state, key).is_some()
        }
        PosterOwner::LibraryGrid => {
            matches!(
                state.domains.ui.state.view,
                ViewState::Library | ViewState::CollectionDetail { .. }
            ) && library_surface::current_surface(state).is_some_and(|id| {
                on_grid(key.owner, id)
                    && library_surface::retained(state).preferences.mode(id)
                        == ViewMode::Posters
            })
        }
        PosterOwner::Catalog => super::super::catalog::poster_message(
            state,
            key,
            MenuButton::Details,
        )
        .is_some(),
        PosterOwner::Local => true,
    }
}

/// Handle a menu button click - close menu and dispatch action
fn handle_button_click(
    state: &mut State,
    instance_key: PosterInstanceKey,
    button: MenuButton,
    now: Instant,
) -> DomainUpdateResult {
    if state.domains.ui.state.poster_menu_open.as_ref() != Some(&instance_key) {
        return DomainUpdateResult::task(Task::none());
    }
    let owner = instance_key.owner;
    let layout_command = (owner == PosterOwner::Home)
        .then(|| {
            home_actions::layout_menu_message(state, &instance_key, button)
        })
        .flatten();
    let ui_state = &mut state.domains.ui.state;
    ui_state.poster_menu_open = None;
    ui_state.tenfoot_home.clear_poster_menu_state();
    // A route change can suspend this grid before it receives another
    // frame. Its first frame on Back must already show the front.
    if !state.interface_mode.is_tenfoot()
        && matches!(button, MenuButton::Details | MenuButton::Play)
    {
        ui_state.poster_menu_states.remove(&instance_key);
    } else {
        let entry = ui_state
            .poster_menu_states
            .entry(instance_key.clone())
            .or_insert_with(|| PosterMenuState::new(now));
        entry.force_to(now, PosterFace::Front);
        finish_transition(state, now);
    }

    if owner == PosterOwner::Catalog {
        return super::super::catalog::poster_message(
            state,
            &instance_key,
            button,
        )
        .map_or_else(
            || DomainUpdateResult::task(Task::none()),
            |message| crate::domains::ui::update::update_ui(state, message),
        );
    }

    if owner == PosterOwner::Home {
        return layout_command.map_or_else(
            || DomainUpdateResult::task(Task::none()),
            |message| crate::domains::ui::update::update_ui(state, message),
        );
    }

    if state.interface_mode.is_tenfoot() {
        let message = match crate::domains::ui::views::tenfoot::route(state) {
            Some(crate::domains::ui::views::tenfoot::Route::Browse(_)) => {
                Some(crate::domains::ui::views::tenfoot::browse::menu_message(
                    state,
                    &instance_key,
                    button,
                ))
            }
            Some(
                crate::domains::ui::views::tenfoot::Route::Collections
                | crate::domains::ui::views::tenfoot::Route::Collection(_),
            ) => Some(
                crate::domains::ui::views::tenfoot::collections::menu_message(
                    state,
                    &instance_key,
                    button,
                ),
            ),
            _ => None,
        };
        if let Some(message) = message {
            return message.map_or_else(
                || DomainUpdateResult::task(Task::none()),
                |message| crate::domains::ui::update::update_ui(state, message),
            );
        }
    }
    if !state.interface_mode.is_tenfoot() && owner == PosterOwner::Browse {
        return browse_actions::poster_message(state, &instance_key, button)
            .map_or_else(
                || DomainUpdateResult::task(Task::none()),
                |message| crate::domains::ui::update::update_ui(state, message),
            );
    }
    if !state.interface_mode.is_tenfoot() && owner == PosterOwner::Collection {
        return member_media::poster_message(state, &instance_key, button)
            .map_or_else(
                || DomainUpdateResult::task(Task::none()),
                |message| crate::domains::ui::update::update_ui(state, message),
            );
    }
    let media = resolve_poster_target(instance_key.media_id, |probe| {
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get(&probe)
            .ok()
            .map(|media| match media {
                Media::Movie(movie) => MediaID::Movie(movie.id),
                Media::Series(series) => MediaID::Series(series.id),
                Media::Season(season) => MediaID::Season(season.id),
                Media::Episode(episode) => MediaID::Episode(episode.id),
            })
    });
    if button == MenuButton::Connections
        && let Some(media) = media
    {
        let action = super::super::connections::poster(state, media);
        return super::super::connections::update(state, action);
    }
    let message = media
        .and_then(|media| poster_action_message(media, instance_key, button))
        .unwrap_or_else(|| {
            FeedbackMessage::ShowToast(ToastNotification::error(
                "This poster no longer identifies an available movie or series. Refresh the library and try again.",
            ))
            .into()
        });
    crate::domains::ui::update::update_ui(state, message)
}

/// The logical target still comes from the existing click/hold state machine.
/// With reduced motion only the open face must survive this update. A closed
/// poster defaults to the front and should not keep requesting redraws.
fn finish_transition(state: &mut State, now: Instant) {
    let ui = &mut state.domains.ui.state;
    if state.domains.settings.display.reduce_poster_motion {
        ui.poster_menu_states.retain(|key, menu| {
            if Some(key) != ui.poster_menu_open.as_ref() {
                return false;
            }
            menu.force_to(now, PosterFace::Back);
            menu.angle = std::f32::consts::PI;
            true
        });
    } else {
        ui.poster_anim_active_until =
            Some(now + std::time::Duration::from_millis(MENU_KEEPALIVE_MS));
    }
}

pub fn poster_menu_update(
    state: &mut State,
    menu_msg: PosterMenuMessage,
) -> DomainUpdateResult {
    if let PosterMenuMessage::Open(key) | PosterMenuMessage::Start(key) =
        &menu_msg
        && !prepare_menu(state, key)
    {
        return DomainUpdateResult::task(Task::none());
    }
    let ui_state = &mut state.domains.ui.state;
    let now = Instant::now();

    match menu_msg {
        PosterMenuMessage::Close(instance_key) => {
            if ui_state.poster_menu_open.as_ref() != Some(&instance_key) {
                return DomainUpdateResult::task(Task::none());
            }
            if let Some(menu) =
                ui_state.poster_menu_states.get_mut(&instance_key)
            {
                menu.force_to(now, PosterFace::Front);
            }
            ui_state.poster_menu_open = None;
            ui_state.tenfoot_home.clear_poster_menu_state();
        }
        PosterMenuMessage::Open(instance_key) => {
            // Close previous open poster if exists
            if let Some(ref open_key) = ui_state.poster_menu_open
                && open_key != &instance_key
            {
                let entry_prev = ui_state
                    .poster_menu_states
                    .entry(open_key.clone())
                    .or_insert_with(|| PosterMenuState::new(now));
                entry_prev.force_to(now, PosterFace::Front);
            }

            let entry = ui_state
                .poster_menu_states
                .entry(instance_key.clone())
                .or_insert_with(|| PosterMenuState::new(now));
            // The second press of a double click must not turn it back again.
            if entry.target_face == PosterFace::Front {
                entry.mark_begin(now);
                entry.mark_end(now);
            }
            let unavailable =
                ui_state.home_rows.actions.unavailable(&instance_key);
            let initial = if unavailable.allows(MenuButton::Play) {
                MenuButton::Play
            } else {
                MenuButton::Details
            };
            entry.selection =
                (!state.interface_mode.is_tenfoot()).then_some(initial);

            ui_state.poster_menu_open = Some(instance_key);
            ui_state.tenfoot_home.reset_poster_menu_selection(initial);
        }
        PosterMenuMessage::Start(instance_key) => {
            // Close previous open poster if exists
            if let Some(ref open_key) = ui_state.poster_menu_open
                && open_key != &instance_key
            {
                let entry_prev = ui_state
                    .poster_menu_states
                    .entry(open_key.clone())
                    .or_insert_with(|| PosterMenuState::new(now));
                entry_prev.force_to(now, PosterFace::Front);
            }

            // Start hold on target poster
            let entry = ui_state
                .poster_menu_states
                .entry(instance_key.clone())
                .or_insert_with(|| PosterMenuState::new(now));
            entry.mark_begin(now);

            entry.selection = None;

            // A press on an open poster flips it back, which releases the menu.
            let opening = entry.target_face == PosterFace::Back;
            ui_state.poster_menu_open = opening.then_some(instance_key);
            ui_state.tenfoot_home.clear_poster_menu_state();
        }
        PosterMenuMessage::End(instance_key) => {
            let Some(entry) =
                ui_state.poster_menu_states.get_mut(&instance_key)
            else {
                return DomainUpdateResult::task(Task::none());
            };
            entry.mark_end(now);
        }
        PosterMenuMessage::Select(key, button) => {
            if !state.interface_mode.is_tenfoot()
                && ui_state.poster_menu_open.as_ref() == Some(&key)
                && let Some(entry) = ui_state.poster_menu_states.get_mut(&key)
            {
                entry.selection = Some(button);
            }
            return DomainUpdateResult::task(Task::none());
        }
        PosterMenuMessage::ButtonClicked(instance_key, button) => {
            return handle_button_click(state, instance_key, button, now);
        }
    }

    finish_transition(state, now);
    DomainUpdateResult::task(Task::none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::player_prelude::EpisodeID;

    #[test]
    fn poster_resolution_uses_actual_overlay_kind_and_rejects_ambiguity() {
        let uuid = Uuid::from_u128(1);
        let series = MediaID::Series(SeriesID(uuid));
        // Runtime overlays can return the same actual series for either probe.
        assert_eq!(resolve_poster_target(uuid, |_| Some(series)), Some(series));
        // Two distinct typed entities cannot safely share an untyped poster key.
        assert_eq!(resolve_poster_target(uuid, Some), None);
        assert_eq!(resolve_poster_target(uuid, |_| None), None);
        assert_eq!(
            resolve_poster_target(uuid, |_| Some(MediaID::Episode(EpisodeID(
                uuid
            )))),
            None
        );
        assert_eq!(
            resolve_poster_target(uuid, |_| Some(MediaID::Movie(MovieID(
                Uuid::from_u128(2)
            )))),
            None
        );
    }

    #[test]
    fn poster_actions_preserve_typed_routes_and_save_instance() {
        let uuid = Uuid::from_u128(3);
        let movie = MovieID(uuid);
        let series = SeriesID(uuid);
        let key = PosterInstanceKey::standalone(uuid)
            .with_item_identity(Some("second occurrence".into()));
        assert!(matches!(
            poster_action_message(MediaID::Movie(movie), key.clone(), MenuButton::Play),
            Some(UiMessage::Playback(PlaybackMessage::PlayMediaWithId(MediaID::Movie(id)))) if id == movie
        ));
        assert!(matches!(
            poster_action_message(MediaID::Series(series), key.clone(), MenuButton::Play),
            Some(UiMessage::Playback(PlaybackMessage::PlaySeriesNextEpisode(id))) if id == series
        ));
        assert!(matches!(
            poster_action_message(MediaID::Movie(movie), key.clone(), MenuButton::Details),
            Some(UiMessage::Shell(UiShellMessage::ViewMovieDetails(id))) if id == movie
        ));
        assert!(matches!(
            poster_action_message(MediaID::Series(series), key.clone(), MenuButton::Details),
            Some(UiMessage::Shell(UiShellMessage::ViewTvShow(id))) if id == series
        ));
        assert!(matches!(
            poster_action_message(MediaID::Movie(movie), key.clone(), MenuButton::Save),
            Some(UiMessage::CollectionSave(CollectionSaveMessage::OpenFromPoster(MediaID::Movie(id), origin)))
                if id == movie && origin == key
        ));
        assert!(
            poster_action_message(
                MediaID::Episode(EpisodeID(uuid)),
                key,
                MenuButton::Save
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn reduced_motion_opens_switches_and_closes_without_a_frame_tick() {
        let mut state = State::default();
        state.domains.settings.display.reduce_poster_motion = true;
        let first = PosterInstanceKey::standalone(Uuid::from_u128(1));
        let second = PosterInstanceKey::standalone(Uuid::from_u128(2));
        for key in [&first, &second] {
            drop(poster_menu_update(
                &mut state,
                PosterMenuMessage::Start(key.clone()),
            ));
            drop(poster_menu_update(
                &mut state,
                PosterMenuMessage::End(key.clone()),
            ));
            let ui = &state.domains.ui.state;
            assert_eq!(ui.poster_menu_states.len(), 1);
            assert_eq!(ui.poster_menu_open.as_ref(), Some(key));
            let menu = &ui.poster_menu_states[key];
            assert_eq!(menu.face_from_angle(), PosterFace::Back);
            assert!(menu.is_settled());
            assert!(ui.poster_anim_active_until.is_none());
        }
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::Start(second.clone()),
        ));
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::End(second),
        ));
        assert!(state.domains.ui.state.poster_menu_open.is_none());
        assert!(state.domains.ui.state.poster_menu_states.is_empty());
    }

    #[tokio::test]
    async fn remote_menu_keeps_the_first_action_without_motion() {
        let mut state = State::default();
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.settings.display.reduce_poster_motion = true;
        let key = PosterInstanceKey::standalone(Uuid::from_u128(1));
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::Open(key.clone()),
        ));
        let menu = &state.domains.ui.state.poster_menu_states[&key];
        assert_eq!(menu.face_from_angle(), PosterFace::Back);
        assert!(menu.is_settled());
        assert_eq!(
            crate::domains::ui::views::tenfoot::home::menu_selection(&state),
            MenuButton::Play
        );
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::Close(key),
        ));
        assert!(state.domains.ui.state.poster_menu_states.is_empty());
    }

    #[tokio::test]
    async fn a_double_click_on_a_sign_leaves_the_menu_open() {
        let mut state = State::default();
        let key = PosterInstanceKey::standalone(Uuid::from_u128(1));
        for _ in 0..2 {
            let open = PosterMenuMessage::Open(key.clone());
            drop(poster_menu_update(&mut state, open));
            let ui = &state.domains.ui.state;
            assert_eq!(ui.poster_menu_open.as_ref(), Some(&key));
            let menu = &ui.poster_menu_states[&key];
            assert_eq!(menu.target_face, PosterFace::Back);
        }
    }

    #[tokio::test]
    async fn right_press_on_open_poster_releases_the_menu_latch() {
        let mut state = State::default();
        let key = PosterInstanceKey::standalone(Uuid::from_u128(1));
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::Start(key.clone()),
        ));
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::End(key.clone()),
        ));
        assert_eq!(state.domains.ui.state.poster_menu_open, Some(key.clone()));
        let menu = state.domains.ui.state.poster_menu_states.get_mut(&key);
        let menu = menu.expect("an opening press tracks the flip");
        let mut now = Instant::now();
        for _ in 0..600 {
            if menu.is_settled() {
                break;
            }
            now += std::time::Duration::from_millis(16);
            menu.step(now);
        }
        assert!(menu.is_settled());
        assert_eq!(menu.face_from_angle(), PosterFace::Back);
        // Home channel rows stay suspended while the latch is held.
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::Start(key.clone()),
        ));
        assert!(state.domains.ui.state.poster_menu_open.is_none());
        let menu = &state.domains.ui.state.poster_menu_states[&key];
        assert_eq!(menu.target_face, PosterFace::Front);
    }
}
