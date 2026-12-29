//! Capture one action from the *visible* detail page. Resolve its episode
//! order only on a press. The picker never asks for episode names or plots.
use super::*;
use crate::domains::{media::selectors, ui::types::ViewState};
use ferrex_presentation::{
    navigation::VisitId,
    play_intent::{self, StartChoice},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub media: MediaID,
    pub file: Uuid,
    pub episode: Option<(u32, u32)>,
    pub limit: Option<u64>,
}

impl Entry {
    pub(super) fn number(&self) -> Option<String> {
        self.episode.map(|(s, e)| format!("S{s} E{e}"))
    }
    pub(super) fn at(&self, position: u64) -> String {
        let time = clock(position);
        self.number()
            .map_or_else(|| time.clone(), |n| format!("{n}  ·  {time}"))
    }

    pub(super) fn current(&self, state: &State) -> bool {
        target(state, self.media, false).is_some_and(|item| {
            item.file == self.file && item.episode == self.episode
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Access {
    pub scope: Scope,
    pub connection: StoryConnection,
}
impl Access {
    pub(super) fn current(&self, state: &State) -> bool {
        state.is_authenticated
            && state.connection.network_actions()
            && state.content_access.is_some()
            && state.companion_api.story_tools_supported()
            && !state.domains.ui.state.connections.active()
            && self.scope.is_current(state)
            && self.connection.current()
            && super::super::catch_up::local(state)
    }
}
#[derive(Debug, Clone)]
pub(super) struct Offer {
    pub access: Access,
    pub origin: Entry,
    visit: VisitId,
    attempt: u64,
}

fn target(state: &State, media: MediaID, detail: bool) -> Option<Entry> {
    let ui = &state.domains.ui.state;
    let (file, episode) = match ui.repo_accessor.get(&media).ok()? {
        Media::Movie(m)
            if m.file.library_id == m.library_id
                && (!detail
                    || matches!(
                        ui.view,
                        ViewState::MovieDetail { movie_id } if movie_id == m.id
                    )) =>
        {
            (m.file, None)
        }
        Media::Episode(e)
            if e.file.library_id == e.library_id
                && (!detail
                    || matches!(
                        ui.view,
                        ViewState::EpisodeDetail { episode_id } if episode_id == e.id
                    )
                    || matches!(
                        ui.view,
                        ViewState::SeriesDetail { series_id } if series_id == e.series_id
                    )) =>
        {
            (
                e.file,
                Some((
                    u32::from(e.season_number.value()),
                    u32::from(e.episode_number.value()),
                )),
            )
        }
        _ => return None,
    };
    if file.media_id != media || file.id.is_nil() {
        return None;
    }
    let limit = if detail {
        use crate::domains::ui::playback_ui::start::{
            progress_fact, resume_policy,
        };
        let progress = progress_fact(
            state.domains.media.state.user_watch_state.as_ref(),
            media,
            Some(file.id),
        );
        match play_intent::start_choice(&progress, &resume_policy(state)) {
            StartChoice::Resume { position_ms } if position_ms > 0 => {
                Some(position_ms)
            }
            _ => None,
        }
    } else {
        None
    };
    Some(Entry {
        media,
        file: file.id,
        episode,
        limit,
    })
}

pub(crate) fn offer(
    state: &State,
    media: MediaID,
) -> Option<Result<PlaybackMessage, &'static str>> {
    if !state.companion_api.story_tools_supported() {
        return None;
    }
    let origin = target(state, media, true)?;
    if !state.connection.network_actions() {
        return Some(Err("Reconnect to load pictures from your server."));
    }
    if !super::super::catch_up::local(state) {
        return Some(Err(
            "Use Find my place during solo playback on this device.",
        ));
    }
    let scope = Scope::capture(state)?;
    let Ok(connection) = state
        .companion_api
        .story_connection(scope.content.account_id)
    else {
        return Some(Err("Reconnect to refresh access to this video."));
    };
    let req = Box::new(Offer {
        origin,
        visit: state.domains.ui.state.navigation.view().top.visit,
        attempt: state.domains.player.state.playback_attempt,
        access: Access { scope, connection },
    });
    Some(Ok(PlaybackMessage::Ordinary(
        super::super::Message::Finder(Box::new(Event(Kind::Open(req)))),
    )))
}

impl Offer {
    pub(super) fn current(&self, state: &State) -> bool {
        let ui = &state.domains.ui.state;
        self.attempt == state.domains.player.state.playback_attempt
            && self.visit == ui.navigation.view().top.visit
            && self.access.current(state)
            && target(state, self.origin.media, true) == Some(self.origin)
    }

    pub(super) fn catalog(&self, state: &State) -> Option<Catalog> {
        if !self.current(state) {
            return None;
        }
        let ui = &state.domains.ui.state;
        let series = matches!(ui.view, ViewState::SeriesDetail { .. });
        let here = self.origin;
        let Some(number) = here.episode else {
            return Some(Catalog::one(here));
        };
        let repo = &ui.repo_accessor;
        let Media::Episode(ep) = repo.get(&here.media).ok()? else {
            return None;
        };
        if series
            && selectors::select_next_episode_for_series(state, ep.series_id)
                != Some(ep.id)
        {
            return None;
        }
        if number.0 == 0 || number.1 == 0 {
            return Some(Catalog::one(here));
        }
        let mut rows = std::collections::BTreeMap::new();
        rows.insert(number, here);
        let watch = state.domains.media.state.user_watch_state.as_ref();
        let mut seen = false;
        for season in repo.get_series_seasons(&ep.series_id).unwrap_or_default()
        {
            if season.library_id != ep.library_id
                || season.series_id != ep.series_id
            {
                continue;
            }
            for e in repo.get_season_episodes(&season.id).unwrap_or_default() {
                let n = (
                    u32::from(e.season_number.value()),
                    u32::from(e.episode_number.value()),
                );
                let media = MediaID::Episode(e.id);
                if n.0 == 0
                    || n.1 == 0
                    || e.series_id != ep.series_id
                    || e.season_id != season.id
                    || e.library_id != ep.library_id
                    || e.file.library_id != ep.library_id
                    || e.file.media_id != media
                    || e.file.id.is_nil()
                {
                    continue;
                }
                seen |= watch.is_some_and(|w| {
                    w.completed.contains(&e.id.0)
                        || w.in_progress.contains_key(&e.id.0)
                });
                if e.file.id != here.file {
                    rows.entry(n).or_insert(Entry {
                        media,
                        file: e.file.id,
                        episode: Some(n),
                        limit: None,
                    });
                }
            }
        }
        // A watched flag on an unrelated episode must not strand a new
        // viewer at the pilot. Only a concrete resume (or choosing one
        // specific episode) supplies a ceiling for this series pass.
        let by_episode = series && here.limit.is_none();
        let entries: Vec<_> = rows
            .into_iter()
            .filter_map(|(n, e)| (by_episode || n <= number).then_some(e))
            .collect();
        let selected = entries.iter().position(|e| e.file == here.file)?;
        let tour = by_episode && (!seen || selected == 0) && entries.len() > 1;
        let first = if tour {
            0
        } else if series {
            selected.saturating_sub(1)
        } else {
            selected
        };
        Some(Catalog {
            entries: entries.into(),
            first,
            tour,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Catalog {
    pub entries: Arc<[Entry]>,
    pub first: usize,
    pub tour: bool,
}
impl Catalog {
    pub fn one(e: Entry) -> Self {
        Self {
            entries: Arc::from([e]),
            first: 0,
            tour: false,
        }
    }
}
