//! A detail page knows only whether the current file has a projection.
//! Fetch destinations after reveal, then authorize the selected interval
//! again against the actual session before opening a private scene.
use super::*;
use crate::domains::ui::{
    feedback_ui::ToastNotification,
    playback_ui,
    views::detail::{DetailAction, DetailActionMenuItem},
};
use ferrex_player_playback::{
    contract::PlaybackSource, state::Untitled,
    update::resolve_playback_stream_source,
};
use ferrex_presentation::navigation::CallerToken;

#[derive(Debug)]
pub(super) struct Page {
    id: Uuid,
    caller: CallerToken,
    media: MediaID,
    file: Uuid,
    map: Option<PlaybackCues>,
    revealed: bool,
    pending: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub(super) enum Event {
    Read(Uuid, bool, Option<PlaybackCues>),
    Reveal(Uuid),
    Last(Uuid),
    Play(Uuid, Uuid),
    Ready(Uuid, Option<(Box<PlaybackSource>, u64)>),
}

fn shown(state: &State) -> Option<MediaID> {
    match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id } => Some(MediaID::Movie(movie_id)),
        ViewState::EpisodeDetail { episode_id } => {
            Some(MediaID::Episode(episode_id))
        }
        _ => None,
    }
}

fn menu(media: MediaID) -> &'static str {
    if matches!(media, MediaID::Movie(_)) {
        "more"
    } else {
        "episode-more"
    }
}

fn clock(ms: u64) -> String {
    ferrex_player_playback::view::format_time(ms as f64 / 1000.0)
}

fn fetch(state: &mut State, reveal: bool) -> Task<DomainMessage> {
    let Ok(api) = capture_api(state) else {
        if reveal {
            unavailable(state);
        }
        return Task::none();
    };
    let Some(page) = state.ordinary_playback.cues.details.as_mut() else {
        return Task::none();
    };
    let id = Uuid::new_v4();
    let file = page.file;
    page.pending = Some(id);
    Task::perform(
        async move { api.playback_cues(file, None, reveal).await.ok().flatten() },
        move |map| event(Kind::Details(Event::Read(id, reveal, map))),
    )
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let Some(media) = shown(state).filter(|_| local(state)) else {
        state.ordinary_playback.cues.details = None;
        return Task::none();
    };
    let file = playback_ui::start::file_id(state, media);
    select_file(state, media, file)
}

/// An asynchronous library refresh can replace the selected edition
/// without changing the title or navigating away from this page.
fn select_file(
    state: &mut State,
    media: MediaID,
    file: Option<Uuid>,
) -> Task<DomainMessage> {
    let Some(file) = file else {
        state.ordinary_playback.cues.details = None;
        return Task::none();
    };
    let caller = state.domains.ui.state.navigation.caller();
    if state
        .ordinary_playback
        .cues
        .details
        .as_ref()
        .is_some_and(|page| {
            page.caller == caller && page.media == media && page.file == file
        })
    {
        return Task::none();
    }
    state.ordinary_playback.cues.details = Some(Page {
        id: Uuid::new_v4(),
        caller,
        media,
        file,
        map: None,
        pending: None,
        revealed: false,
    });
    fetch(state, false)
}

pub(crate) fn append_actions(
    state: &State,
    media: MediaID,
    actions: &mut Vec<DetailAction>,
) {
    let Some(page) =
        state
            .ordinary_playback
            .cues
            .details
            .as_ref()
            .filter(|page| {
                page.media == media
                    && page.caller == state.domains.ui.state.navigation.caller()
                    && playback_ui::start::file_id(state, media)
                        == Some(page.file)
                    && local(state)
            })
    else {
        return;
    };
    let completed = state
        .domains
        .media
        .state
        .user_watch_state
        .as_ref()
        .is_some_and(|w| w.completed.contains(media.as_uuid()));
    let items = menu_items(page, completed);
    if items.is_empty() {
        return;
    }
    if let Some(more) = actions.iter_mut().find(|a| a.id == menu(media)) {
        more.menu_items.extend(items);
    } else {
        actions.push(DetailAction::menu(menu(media), "More", items));
    }
}

fn menu_items(page: &Page, completed: bool) -> Vec<DetailActionMenuItem> {
    if page.map.is_none() && !page.revealed {
        return vec![];
    }
    let mut items = Vec::new();
    let command = |event| press(Kind::Details(event));
    if page.pending.is_none()
        && let Some(map) = &page.map
        && let Some(at) = map
            .last_position_ms
            .filter(|t| *t > 0 && *t < map.duration_ms)
        && completed
    {
        items.push(DetailActionMenuItem::new(
            format!("Play from last position · {}", clock(at)),
            command(Event::Last(page.id)),
        ));
    }
    if page.pending.is_some() {
        items.push(DetailActionMenuItem::disabled(
            "Extra scenes",
            "Checking this edition…",
        ));
    } else if page.revealed
        && let Some(map) = &page.map
    {
        let before = items.len();
        for (i, scene) in map.scenes.iter().enumerate() {
            if scene.end_ms.is_some() {
                items.push(DetailActionMenuItem::new(
                    format!(
                        "Preview scene {} · {}",
                        i + 1,
                        clock(scene.onset_ms)
                    ),
                    command(Event::Play(page.id, scene.id)),
                ));
            }
        }
        if before == items.len() {
            items.push(DetailActionMenuItem::disabled(
                "Extra scenes",
                "No verified previews available",
            ));
        }
    } else {
        let label = if page.revealed {
            "Retry extra scenes"
        } else {
            "Extra scenes"
        };
        items.push(DetailActionMenuItem::new(
            label,
            command(Event::Reveal(page.id)),
        ));
    }
    items
}

fn unavailable(state: &mut State) {
    state.domains.ui.state.toast_manager.push(
        ToastNotification::warning(
            "Couldn’t verify this edition. Try Extra scenes again.",
        ),
        Duration::from_secs(6),
    );
}

pub(super) fn update(state: &mut State, msg: Event) -> Task<DomainMessage> {
    let Some(media) = shown(state) else {
        return Task::none();
    };
    let file = playback_ui::start::file_id(state, media);
    if !local(state) {
        return Task::none();
    }
    let Some(page) =
        state
            .ordinary_playback
            .cues
            .details
            .as_mut()
            .filter(|page| {
                page.caller == state.domains.ui.state.navigation.caller()
                    && page.media == media
                    && Some(page.file) == file
            })
    else {
        return Task::none();
    };
    match msg {
        Event::Read(request, reveal, map) if page.pending == Some(request) => {
            page.pending = None;
            page.revealed = reveal;
            page.id = Uuid::new_v4();
            page.map = map.filter(|m| m.valid_for(page.file, None));
            if reveal && page.map.is_none() {
                unavailable(state);
            }
        }
        Event::Reveal(id) if page.id == id && page.pending.is_none() => {
            // Selection normally closes More. Keep it open for the list.
            state.domains.ui.state.navigation.detail_menu =
                Some(menu(media).to_owned());
            return fetch(state, true);
        }
        Event::Last(id) if page.id == id && page.pending.is_none() => {
            if let Some(map) = &page.map
                && state
                    .domains
                    .media
                    .state
                    .user_watch_state
                    .as_ref()
                    .is_some_and(|w| w.completed.contains(media.as_uuid()))
                && let Some(at) = map
                    .last_position_ms
                    .filter(|t| *t > 0 && *t < map.duration_ms)
            {
                return playback_ui::update::launch_at(
                    state,
                    media,
                    at as f32 / 1000.0,
                    playback_ui::start::Point::LastPosition,
                )
                .task;
            }
        }
        Event::Play(id, scene_id)
            if page.id == id && page.pending.is_none() && page.revealed =>
        {
            let Some(map) = &page.map else {
                return Task::none();
            };
            let Some(scene) =
                map.scenes.iter().find(|s| s.id == scene_id).cloned()
            else {
                return Task::none();
            };
            let Some(end_ms) = scene.end_ms else {
                return Task::none();
            };
            let revision = map.revision;
            let file = page.file;
            if !state.domains.player.state.idle()
                || state.ordinary_playback.starting()
                || !catch_up::local(state)
                || playback_ui::trailers::blocked(state).is_some()
            {
                unavailable(state);
                return Task::none();
            }
            let Ok(api) = capture_api(state) else {
                return Task::none();
            };
            let request = Uuid::new_v4();
            state
                .ordinary_playback
                .cues
                .details
                .as_mut()
                .unwrap()
                .pending = Some(request);
            let service = state.api_service.clone();
            let server = service.base_url().to_owned();
            return Task::perform(
                async move {
                    // The scene is a place in this very cut of the title.
                    let source = resolve_playback_stream_source(
                        service,
                        server,
                        file,
                        Duration::from_millis(scene.target_ms),
                        None,
                        true,
                    )
                    .await
                    .ok()?;
                    let session = source.original_session()?;
                    let fresh = api
                        .playback_cues(file, Some(session), true)
                        .await
                        .ok()??;
                    if fresh.revision != revision
                        || !fresh.scenes.contains(&scene)
                    {
                        return None;
                    }
                    let clip = source.scene_source(
                        session,
                        scene.target_ms,
                        end_ms,
                    )?;
                    Some((Box::new(clip), end_ms - scene.target_ms))
                },
                move |source| {
                    event(Kind::Details(Event::Ready(request, source)))
                },
            );
        }
        Event::Ready(request, source) if page.pending == Some(request) => {
            page.pending = None;
            // Drop the old buttons and their token, retaining a way to
            // retry in this menu after a lookup or plan failure.
            page.id = Uuid::new_v4();
            page.map = None;
            let Some((source, length)) = source.filter(|_| {
                state.domains.player.state.idle()
                    && !state.ordinary_playback.starting()
                    && catch_up::local(state)
                    && playback_ui::trailers::blocked(state).is_none()
            }) else {
                unavailable(state);
                return Task::none();
            };
            let retired = crate::remote::local_start(state);
            playback_ui::origin::capture(state);
            let player = &mut state.domains.player.state;
            player.reset();
            player.queue = None;
            player.queue_items.clear();
            player.untitled = Some(Untitled::ExtraScene("Extra scene".into()));
            player.last_valid_duration = length as f64 / 1000.0;
            state.domains.media.state.pending_resume_position = None;
            return Task::batch([
                retired,
                update_player(state, PlayerMessage::SetStreamSource(*source)),
            ]);
        }
        _ => {}
    }
    Task::none()
}

#[cfg(test)]
mod tests {
    use super::super::tests::player;
    use super::*;

    #[tokio::test]
    async fn selecting_another_file_on_the_same_page_restarts_the_lookup() {
        let (mut state, _) = player().await;
        let media = state.domains.player.state.current_media_id.unwrap();
        let file = Uuid::new_v4();
        let _ = select_file(&mut state, media, Some(file));
        let page = state.ordinary_playback.cues.details.as_mut().unwrap();
        let (id, request) = (page.id, page.pending.unwrap());
        page.revealed = true;
        let _ = select_file(&mut state, media, Some(file));
        assert_eq!(
            state.ordinary_playback.cues.details.as_ref().unwrap().id,
            id
        );
        let next = Uuid::new_v4();
        let _ = select_file(&mut state, media, Some(next));
        let page = state.ordinary_playback.cues.details.as_ref().unwrap();
        assert_ne!(page.id, id);
        assert_ne!(page.pending.unwrap(), request);
        assert_eq!(page.file, next);
        assert!(!page.revealed && page.map.is_none());
        assert!(menu_items(page, true).is_empty());
        let _ = select_file(&mut state, media, None);
        assert!(state.ordinary_playback.cues.details.is_none());
    }

    #[tokio::test]
    async fn failed_explicit_reveal_leaves_a_retry_without_stale_bookmarks_or_scenes()
     {
        let (mut state, _) = player().await;
        let media = state.domains.player.state.current_media_id.unwrap();
        let mut map = state
            .ordinary_playback
            .cues
            .active
            .as_ref()
            .unwrap()
            .map
            .clone()
            .unwrap();
        map.session = None;
        map.last_position_ms = Some(80_000);
        let _ = select_file(&mut state, media, Some(map.file_id));
        let page = state.ordinary_playback.cues.details.as_mut().unwrap();
        page.map = Some(map);
        let checking = menu_items(page, true);
        assert_eq!(checking.len(), 1);
        assert!(checking[0].on_press.is_none());
        page.pending = None;
        assert_eq!(menu_items(page, true).len(), 2);
        page.revealed = true;
        page.map = None;
        let retry = menu_items(page, true);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].label, "Retry extra scenes");
        assert!(retry[0].on_press.is_some());
    }
}
