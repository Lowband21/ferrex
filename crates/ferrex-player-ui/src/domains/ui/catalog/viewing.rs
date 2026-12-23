//! Film and TV keep the existing reference hydration, route and watch owners.
//! Recheck the file identity as well as the library before starting a ticket.
use super::*;
use crate::domains::ui::{
    playback_ui::{self, PlaybackMessage},
    shell_ui::{self, UiShellMessage},
};
use ferrex_core::player_prelude::{
    EpisodeID, LibraryId, Media, MediaID, MovieID, SeasonID, SeriesID,
};
use ferrex_player_api::media_references::{
    ReferenceHydrationRequest, ReferenceHydrationResponse,
};

#[derive(Clone)]
pub struct Answer {
    request: ReferenceHydrationRequest,
    response: Option<ReferenceHydrationResponse>,
    library: LibraryId,
    file: Option<Uuid>,
}

/// Normal playback and details consume the same media repository as
/// Browse. The user's first catalog read can finish before it is installed.
pub(super) fn ready(state: &State) -> bool {
    state.domains.library.state.repo_accessor.is_initialized()
}

pub(super) fn start(
    state: &mut State,
    plan: Option<OpenedCatalogItem>,
) -> DomainUpdateResult {
    if !ready(state) {
        if let Some(s) = state.catalog.surface.as_mut() {
            s.busy = false;
        }
        return none();
    }
    let Some(s) = state.catalog.surface.as_mut() else {
        return none();
    };
    let Some(detail) = s.detail.as_ref() else {
        return none();
    };
    let Some(session) = s.session() else {
        return none();
    };
    let Ok(reference) = session.reference(&s.grant, &detail.summary) else {
        return none();
    };
    let Ok(item) = Uuid::parse_str(&reference.media_id) else {
        return none();
    };
    let Ok(library) = Uuid::parse_str(&detail.summary.target.library) else {
        return none();
    };
    let library = LibraryId(library);
    let id = match reference.kind {
        ContentKind::Movie => MediaID::Movie(MovieID(item)),
        ContentKind::Series => MediaID::Series(SeriesID(item)),
        ContentKind::Season => MediaID::Season(SeasonID(item)),
        ContentKind::Episode => MediaID::Episode(EpisodeID(item)),
    };
    let file = if let Some(plan) = plan {
        let Some(file) = plan
            .summary(&s.grant)
            .ok()
            .filter(|summary| {
                summary.film_ticket
                    && summary.target == detail.summary.target
                    && summary.part_count == 1
            })
            .and_then(|_| plan.parts(&s.grant, 0, 1).ok())
            .and_then(|parts| parts.into_iter().next())
            .and_then(|part| Uuid::parse_str(&part.asset).ok())
        else {
            s.notice = Some("This edition needs a different player.".into());
            return none();
        };
        Some(file)
    } else {
        None
    };
    let Some(authority) = s.authority.snapshot.clone() else {
        return none();
    };
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority,
        media_ids: vec![id],
    };
    let read = state.api_service.hydrate_media_references(request.clone());
    s.busy = true;
    s.nav.refresh();
    let token = s.token();
    done(Task::perform(
        async move { read.await.ok() },
        move |response| {
            msg(Message::Viewing(
                token,
                Box::new(Answer {
                    request: request.clone(),
                    response,
                    library,
                    file,
                }),
            ))
        },
    ))
}

pub(super) fn finish(state: &mut State, answer: Answer) -> DomainUpdateResult {
    if answer.file.is_some()
        && (!playback::can_start(state) || !playback::supported(state))
    {
        if let Some(s) = &mut state.catalog.surface {
            s.busy = false;
            s.notice = Some(
                "The player is no longer available. Try again when ready."
                    .into(),
            );
        }
        return none();
    }
    let Some(s) = state.catalog.surface.as_mut() else {
        return none();
    };
    s.busy = false;
    let Some(response) = answer.response else {
        s.notice = Some(
            "Could not load the title. Check your connection and try again."
                .into(),
        );
        return none();
    };
    if answer.request.validate_response(&response).is_err() {
        s.notice = Some(
            "The library changed. Refresh to load this title again.".into(),
        );
        return none();
    }
    s.notice = Some(
        "The title changed or is unavailable. Refresh and try again.".into(),
    );
    let Some(media) = response
        .items
        .into_iter()
        .next()
        .filter(|i| i.library_id == Some(answer.library))
        .and_then(|i| i.media)
    else {
        return none();
    };
    let (shell, file) = match &media {
        Media::Series(series) => (UiShellMessage::ViewTvShow(series.id), None),
        Media::Season(season) => (
            UiShellMessage::ViewSeason(season.series_id, season.id),
            None,
        ),
        Media::Movie(movie) => (
            UiShellMessage::ViewMovieDetails(movie.id),
            Some(movie.file.id),
        ),
        Media::Episode(episode) => (
            UiShellMessage::ViewEpisode(episode.id),
            Some(episode.file.id),
        ),
    };
    if answer.file.is_some() && file != answer.file {
        return none();
    }
    if state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(media, &answer.library)
        .is_err()
    {
        s.notice = Some("Could not prepare the library entry. Retry after the library loads.".into());
        return none();
    }
    state.catalog.surface = None;
    if answer.file.is_some() {
        playback_ui::update_playback_ui(
            state,
            PlaybackMessage::PlayMediaWithId(answer.request.media_ids[0]),
        )
    } else {
        shell_ui::update_shell_ui(state, shell)
    }
}
