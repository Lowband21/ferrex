//! Read-only pictures for disclosed programmes. Keep only presentation data
//! for the current guide, turn or lineup, separate from playback tickets.
use super::{
    ChannelsMessage, ChannelsState, State, ViewState, authoring::personal,
};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        artwork::{Entity, Variant, landscape::Picture},
        views::library_surface::wide_images,
    },
};
use ferrex_model::{ImageSize, LibraryId, Media, MediaID, SeriesID};
use ferrex_player_api::media_references::{
    MAX_REFERENCE_HYDRATION, ReferenceHydrationRequest,
    ReferenceHydrationResponse,
};
use ferrex_player_repository::{
    QualifiedMedia, QualifiedMediaQuery, QualifiedMediaRecord,
};
use iced::Task;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(crate) enum ArtworkMetadata {
    DisclosedEpisode {
        code: String,
    },
    Movie {
        poster: Option<Uuid>,
        backdrop: Option<Uuid>,
    },
    Episode {
        library: LibraryId,
        series: SeriesID,
        code: String,
        still: Option<Uuid>,
    },
    Series {
        library: LibraryId,
        title: String,
        poster: Option<Uuid>,
        backdrop: Option<Uuid>,
    },
    Unavailable,
}

impl From<Option<Media>> for ArtworkMetadata {
    fn from(media: Option<Media>) -> Self {
        match media {
            Some(Media::Movie(movie)) => ArtworkMetadata::Movie {
                poster: movie.details.primary_poster_iid,
                backdrop: movie.details.primary_backdrop_iid,
            },
            Some(Media::Episode(episode)) => ArtworkMetadata::Episode {
                library: episode.library_id,
                series: episode.series_id,
                still: episode.details.primary_still_iid,
                code: format!(
                    "S{:02} E{:02}",
                    episode.season_number.value(),
                    episode.episode_number.value()
                ),
            },
            Some(Media::Series(series)) => ArtworkMetadata::Series {
                library: series.library_id,
                title: series.title.to_string(),
                poster: series.details.primary_poster_iid,
                backdrop: series.details.primary_backdrop_iid,
            },
            _ => ArtworkMetadata::Unavailable,
        }
    }
}

impl From<QualifiedMediaRecord> for ArtworkMetadata {
    fn from(row: QualifiedMediaRecord) -> Self {
        match row.media {
            QualifiedMedia::Movie(m) => Self::Movie {
                poster: m.get().details.primary_poster_iid.as_ref().copied(),
                backdrop: m
                    .get()
                    .details
                    .primary_backdrop_iid
                    .as_ref()
                    .copied(),
            },
            QualifiedMedia::Episode(e) => Self::Episode {
                library: row.key.library_id,
                series: SeriesID(e.get().series_id.0),
                code: format!(
                    "S{:02} E{:02}",
                    e.get().details.season_number,
                    e.get().details.episode_number
                ),
                still: e.get().details.primary_still_iid.as_ref().copied(),
            },
            QualifiedMedia::Series(s) => Self::Series {
                library: row.key.library_id,
                title: s.get().title.to_string(),
                poster: s.get().details.primary_poster_iid.as_ref().copied(),
                backdrop: s
                    .get()
                    .details
                    .primary_backdrop_iid
                    .as_ref()
                    .copied(),
            },
            _ => Self::Unavailable,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Cache {
    scene: Option<(Uuid, Vec<MediaID>)>,
    entries: HashMap<MediaID, ArtworkMetadata>,
    pending: Option<ReferenceHydrationRequest>,
}

fn admitted(state: &State) -> bool {
    matches!(state.domains.ui.state.view, ViewState::Channels)
        && crate::domains::ui::artwork::channel_content_current(state)
}

pub(crate) fn refresh(state: &mut State) {
    state.domains.ui.state.channels.programme_art = Cache::default();
}

fn scene(s: &ChannelsState) -> Option<(Uuid, Vec<MediaID>)> {
    use personal::{model::Route, programme::Section};
    let p = &s.personal;
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let key = if s.personal_finite {
        if s.upcoming.is_some() {
            return None;
        }
        let preview = s.review_preview();
        let selection = s
            .definitions
            .iter()
            .find(|d| Some(d.id) == s.selected && !d.archived);
        let (key, entries, session) = if let Some(preview) = preview {
            (preview.preview_id, &preview.entries, None)
        } else {
            let d = selection?;
            if s.draft.is_some()
                || d.collection_source_state
                    == Some(super::CollectionSourceState::Unavailable)
            {
                return None;
            }
            match s.displayed_session() {
                Some(run) => (run.lineup.id, &run.lineup.entries, Some(run)),
                None => (d.preview.preview_id, &d.preview.entries, None),
            }
        };
        // Follow the displayed order. The current title can be hundreds of
        // positions into a saved lineup.
        ids.extend(
            super::lineup::display_order(session, entries.len())
                .into_iter()
                .map(|(index, _)| entries[index].media_id)
                .filter(|id| seen.insert(*id))
                .take(MAX_REFERENCE_HYDRATION),
        );
        key
    } else {
        match p.presentation.route {
            Route::Directory => {
                ids.extend(
                    p.guide
                        .rows(&p.channels)
                        .into_iter()
                        .filter(|row| !row.archived)
                        .filter_map(|row| {
                            p.guide.facts.get(&row.id)?.current_media
                        })
                        .filter(|id| seen.insert(*id))
                        .take(MAX_REFERENCE_HYDRATION),
                );
            }
            Route::Board(id)
                if !p.guide.shared(id) && p.section == Section::Programme =>
            {
                let board = p.current_board()?;
                if let Some(current) = &board.current {
                    let (previous, next) = current
                        .items
                        .split_at(board.item_index.min(current.items.len()));
                    ids.extend(
                        next.iter()
                            .chain(previous)
                            .filter(|item| item.occurrence_id.is_some())
                            .map(|item| item.media_id)
                            .filter(|id| seen.insert(*id))
                            .take(MAX_REFERENCE_HYDRATION),
                    );
                }
                if let Some((_, future)) = personal::visible_forecast(p) {
                    ids.extend(
                        future
                            .turns
                            .iter()
                            .take(p.forecast_groups.max(3))
                            .flat_map(|turn| turn.items.iter())
                            .map(|item| item.media_id)
                            .filter(|id| seen.insert(*id))
                            .take(
                                MAX_REFERENCE_HYDRATION
                                    .saturating_sub(ids.len()),
                            ),
                    );
                }
            }
            _ => return None,
        }
        p.scene
    };
    Some((key, ids))
}

fn local(state: &State, ids: &[MediaID]) -> HashMap<MediaID, ArtworkMetadata> {
    let Some(grant) = state.content_access.as_ref() else {
        return HashMap::new();
    };
    let query = ids
        .iter()
        .map(|id| QualifiedMediaQuery {
            media_id: *id,
            expected_library: None,
        })
        .collect::<Vec<_>>();
    let repo = &state.domains.ui.state.repo_accessor;
    repo.qualified_media(grant, None, &query)
        .ok()
        .into_iter()
        .flat_map(|lookup| lookup.records)
        .flatten()
        .map(|record| (record.key.media_id, record.into()))
        .collect()
}

/// Look up local artwork first. Only one batch may be pending at once.
/// When it lands, a second pass can include the disclosed parent series.
pub(crate) fn synchronize(
    state: &mut State,
    changed: bool,
) -> Task<DomainMessage> {
    if !admitted(state) {
        if state
            .domains
            .ui
            .state
            .channels
            .programme_art
            .scene
            .is_some()
        {
            state.domains.ui.state.channels.programme_art = Cache::default();
        }
        return Task::none();
    }
    let s = &state.domains.ui.state.channels;
    if !changed && s.programme_art.scene.is_some() {
        return Task::none();
    }
    let active = scene(s);
    if active != s.programme_art.scene {
        state.domains.ui.state.channels.programme_art = Cache {
            scene: active,
            ..Default::default()
        };
    }
    loop {
        let cache = &state.domains.ui.state.channels.programme_art;
        let Some((_, roots)) = &cache.scene else {
            return Task::none();
        };
        if cache.pending.is_some() {
            return Task::none();
        }
        let mut seen = HashSet::new();
        let mut ids = roots
            .iter()
            .copied()
            .chain(roots.iter().filter_map(|id| match cache.entries.get(id) {
                Some(ArtworkMetadata::Episode { series, .. }) => {
                    Some(MediaID::Series(*series))
                }
                _ => None,
            }))
            .filter(|id| !cache.entries.contains_key(id) && seen.insert(*id))
            .take(MAX_REFERENCE_HYDRATION)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Task::none();
        }
        let mut found = local(state, &ids);
        let cache = &mut state.domains.ui.state.channels.programme_art;
        ids.retain(|id| {
            let value = found.remove(id);
            let missing = value.is_none();
            cache
                .entries
                .insert(*id, value.unwrap_or(ArtworkMetadata::Unavailable));
            missing
        });
        if ids.is_empty() {
            continue;
        }
        let Some(authority) = state.content_access.clone() else {
            return Task::none();
        };
        let request = ReferenceHydrationRequest {
            request_id: Uuid::new_v4(),
            authority,
            media_ids: ids,
        };
        if request.validate().is_err() {
            return Task::none();
        }
        let id = request.request_id;
        let read = state.api_service.hydrate_media_references(request.clone());
        cache.pending = Some(request);
        return Task::perform(async move { read.await.ok() }, move |result| {
            DomainMessage::Ui(
                ChannelsMessage::ProgrammeArtwork(id, result.map(Box::new))
                    .into(),
            )
        });
    }
}

pub(super) fn loaded(
    state: &mut State,
    id: Uuid,
    result: Option<Box<ReferenceHydrationResponse>>,
) {
    let s = &state.domains.ui.state.channels;
    if !admitted(state)
        || s.programme_art.scene != scene(s)
        || s.programme_art
            .pending
            .as_ref()
            .is_none_or(|pending| pending.request_id != id)
    {
        return;
    }
    let cache = &mut state.domains.ui.state.channels.programme_art;
    if let (Some(request), Some(response)) = (cache.pending.take(), result)
        && response.session_fence.is_some()
        && request.validate_response(&response).is_ok()
    {
        for item in response.items {
            cache
                .entries
                .insert(item.media_id, ArtworkMetadata::from(item.media));
        }
    }
}

/// The episode still is specific to this turn. Series artwork is eligible
/// only when the episode and its parent are in the same authorized library.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Images {
    pub still: Option<Uuid>,
    pub backdrop: Option<Uuid>,
    pub poster: Option<Uuid>,
    pub episode: Option<String>,
    series_title: Option<String>,
}

fn pictures(
    root: ArtworkMetadata,
    lookup: impl FnOnce(MediaID) -> Option<ArtworkMetadata>,
) -> Images {
    match root {
        ArtworkMetadata::Movie { poster, backdrop }
        | ArtworkMetadata::Series {
            poster, backdrop, ..
        } => Images {
            poster,
            backdrop,
            ..Default::default()
        },
        ArtworkMetadata::Episode {
            library,
            series,
            code,
            still,
        } => {
            let mut images = Images {
                still,
                episode: Some(code),
                ..Default::default()
            };
            if let Some(ArtworkMetadata::Series {
                library: owner,
                title,
                poster,
                backdrop,
            }) = lookup(MediaID::Series(series))
                && owner == library
            {
                images.series_title = Some(title);
                images.poster = poster;
                images.backdrop = backdrop;
            }
            images
        }
        _ => Images::default(),
    }
}

pub(crate) fn programme(state: &State, media: MediaID) -> Images {
    if !admitted(state) {
        return Images::default();
    }
    let entries = &state.domains.ui.state.channels.programme_art.entries;
    let lookup = |id| {
        entries
            .get(&id)
            .cloned()
            .or_else(|| local(state, &[id]).remove(&id))
    };
    lookup(media)
        .map(|root| pictures(root, lookup))
        .unwrap_or_default()
}

impl Images {
    /// Some lineups already include the series and episode number in the
    /// title. Move that prefix to the facts only on an exact catalogue match.
    pub(super) fn lineup_title<'a>(
        &self,
        title: &'a str,
    ) -> (&'a str, Option<String>) {
        let Some(code) = self.episode.as_deref() else {
            return (title, None);
        };
        let Some(series) =
            self.series_title.as_deref().filter(|s| !s.is_empty())
        else {
            return (title, Some(code.to_owned()));
        };
        let subtitle = format!("{series} · {code}");
        if let Some(suffix) = title
            .strip_prefix(series)
            .and_then(|s| s.strip_prefix(" · "))
        {
            if let Some((item, name)) = suffix.split_once(" · ")
                && (item == code || item == code.replace(' ', ""))
                && !name.trim().is_empty()
            {
                return (name, Some(subtitle));
            }
            return (title, Some(code.to_owned()));
        }
        (title, Some(subtitle))
    }

    pub(super) fn tile<'a>(
        &self,
        state: &State,
        key: impl std::hash::Hash,
        title: &str,
        size: iced::Size,
    ) -> iced::Element<'a, crate::domains::ui::messages::UiMessage> {
        if let Some(art) = self.wide(state, size.width) {
            return art.image(size);
        }
        if let Some(art) = self.portrait(state) {
            return art.framed(key, size);
        }
        super::mark::mark(title, size, ferrex_player_kit::picture::corner(size))
    }

    pub(super) fn backdrop(
        &self,
        state: &State,
        id: Option<Uuid>,
        width: f32,
    ) -> Option<Picture> {
        self.wide(state, width).or_else(|| {
            channel(state, id?, &[Variant::Backdrop, Variant::Thumbnail])
        })
    }

    pub(crate) fn wide(&self, state: &State, width: f32) -> Option<Picture> {
        self.still
            .and_then(|iid| Picture::load(state, iid, ImageSize::thumbnail()))
            .or_else(|| {
                let iid = self.backdrop?;
                let size = wide_images::backdrop_size(state, iid, width);
                Picture::load(state, iid, ImageSize::Backdrop(size))
            })
    }
    pub(crate) fn portrait(&self, state: &State) -> Option<Picture> {
        Picture::load(
            state,
            self.poster?,
            ImageSize::Poster(
                state.domains.settings.display.library_poster_quality,
            ),
        )
    }
}

pub(crate) fn channel(
    state: &State,
    id: Uuid,
    slots: &[Variant],
) -> Option<Picture> {
    let art = state
        .domains
        .ui
        .state
        .artwork
        .presentations
        .get(&Entity::Channel(id))?;
    slots
        .iter()
        .find_map(|slot| Picture::slot(state, art, *slot))
}

/// Prefer a viewer-selected channel cover for its identity. On the
/// programme itself use a still from that title, then the series backdrop.
pub(crate) fn tile<'a>(
    state: &State,
    id: Option<Uuid>,
    media: Option<MediaID>,
    title: &str,
    size: iced::Size,
) -> iced::Element<'a, crate::domains::ui::messages::UiMessage> {
    let key = ("channel-tile", id, media);
    if let Some(channel_id) = id {
        if let Some(art) =
            channel(state, channel_id, &[Variant::Thumbnail, Variant::Backdrop])
        {
            return art.image(size);
        }
        if let Some(art) = channel(state, channel_id, &[Variant::Poster]) {
            return art.framed(key, size);
        }
    }
    media
        .map(|m| programme(state, m))
        .unwrap_or_default()
        .tile(state, key, title, size)
}

pub(crate) fn backdrop(
    state: &State,
    id: Option<Uuid>,
    media: Option<MediaID>,
    width: f32,
) -> Option<Picture> {
    media
        .map(|m| programme(state, m))
        .unwrap_or_default()
        .backdrop(state, id, width)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        common::messages::ContentTaskAuthority, domains::ui::collections,
    };
    use personal::{guide::Facts, model::ChannelRow};

    #[test]
    fn a_still_survives_a_missing_or_ambiguous_parent() {
        let library = LibraryId(Uuid::new_v4());
        let series = SeriesID(Uuid::new_v4());
        let still = Some(Uuid::new_v4());
        let backdrop = Some(Uuid::new_v4());
        let poster = Some(Uuid::new_v4());
        let item = ArtworkMetadata::Episode {
            library,
            series,
            still,
            code: "S03 E02".into(),
        };
        let resolve = |owner| {
            pictures(item.clone(), |media| {
                assert_eq!(media, MediaID::Series(series));
                Some(ArtworkMetadata::Series {
                    library: owner,
                    title: "Show".into(),
                    poster,
                    backdrop,
                })
            })
        };
        assert_eq!(
            resolve(library),
            Images {
                still,
                backdrop,
                poster,
                episode: Some("S03 E02".into()),
                series_title: Some("Show".into()),
            }
        );
        let episode = resolve(library);
        for title in [
            "Show · S03E02 · A visit",
            "Show · S03 E02 · A visit",
            "A visit",
        ] {
            assert_eq!(
                episode.lineup_title(title),
                ("A visit", Some("Show · S03 E02".into()))
            );
        }
        let distinct = "Show · S04E06 · A visit";
        assert_eq!(
            episode.lineup_title(distinct),
            (distinct, Some("S03 E02".into()))
        );
        let mismatched = resolve(LibraryId(Uuid::new_v4()));
        assert!(mismatched.series_title.is_none());
        assert_eq!(mismatched.still, still);
        assert_eq!((mismatched.backdrop, mismatched.poster), (None, None));
    }

    #[tokio::test]
    async fn a_cached_episode_requests_its_still_and_hides_it_on_access_change()
    {
        use crate::domains::ui::home_rows::runtime::layout::tests::episode_reference;
        let (mut state, _, media) =
            collections::hydration::tests::fixture(1).await;
        let Media::Movie(movie) = &media[0] else {
            unreachable!()
        };
        let Media::Episode(mut episode) = episode_reference(20) else {
            unreachable!()
        };
        let still = Uuid::new_v4();
        episode.library_id = movie.library_id;
        episode.details.primary_still_iid = Some(still);
        let root = MediaID::Episode(episode.id);
        let parent = MediaID::Series(episode.series_id);
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(Media::Episode(episode), &movie.library_id)
            .unwrap();
        state.domains.ui.state.view = ViewState::Channels;
        state.domains.ui.state.channels.personal_content =
            ContentTaskAuthority::capture(&state);
        let p = &mut state.domains.ui.state.channels.personal;
        let id = Uuid::new_v4();
        p.channels.push(ChannelRow {
            id,
            title: "Evening".into(),
            personal: true,
            archived: false,
        });
        p.guide.facts.insert(
            id,
            Facts {
                current_media: Some(root),
                ..Facts::default()
            },
        );
        drop(synchronize(&mut state, true));
        let cache = &state.domains.ui.state.channels.programme_art;
        assert_eq!(cache.pending.as_ref().unwrap().media_ids, [parent]);
        let images = programme(&state, root);
        assert_eq!(images.still, Some(still));
        assert!(images.wide(&state, 520.).is_none());
        assert_eq!(
            state.image_service.get_next_request(),
            Some(ferrex_model::ImageRequest::new(
                still,
                ImageSize::thumbnail()
            ))
        );
        state.content_access = None;
        assert_eq!(programme(&state, root), Images::default());
        drop(synchronize(&mut state, false));
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .programme_art
                .entries
                .is_empty()
        );
    }

    #[tokio::test]
    async fn cold_programme_uses_one_read_and_a_retired_session_cannot_supply_its_images()
     {
        use crate::domains::ui::{
            collections::hydration::tests::{card_http_fixture, next_output},
            messages::UiMessage,
        };
        use std::sync::Arc;
        for sign_out in [false, true] {
            let (mut state, _, mut media) =
                collections::hydration::tests::fixture(1).await;
            let Media::Movie(movie) = &mut media[0] else {
                unreachable!()
            };
            let root = MediaID::Movie(movie.id);
            let back = Uuid::new_v4();
            movie.details.primary_backdrop_iid = Some(back);
            let (url, server) = card_http_fixture(
                state.content_access.as_ref().unwrap().snapshot().clone(),
                media,
                1,
            );
            let client =
                Arc::new(ferrex_player_api::ApiClient::new(url.clone()));
            client
                .set_token(Some(ferrex_core::player_prelude::AuthToken {
                    access_token: "artwork-fixture".into(),
                    refresh_token: "fixture".into(),
                    expires_in: 900,
                    session_id: None,
                    device_session_id: None,
                    user_id: None,
                    scope: Default::default(),
                }))
                .await;
            state.server_url = url;
            state.api_service=Arc::new(ferrex_player_api::adapters::api_client_adapter::ApiClientAdapter::new(client.clone()));
            state.domains.ui.state.view = ViewState::Channels;
            state.domains.ui.state.channels.personal_content =
                ContentTaskAuthority::capture(&state);
            let p = &mut state.domains.ui.state.channels.personal;
            let id = Uuid::new_v4();
            p.channels.push(ChannelRow {
                id,
                title: "Film night".into(),
                personal: true,
                archived: false,
            });
            p.guide.facts.insert(
                id,
                Facts {
                    current_media: Some(root),
                    ..Facts::default()
                },
            );
            let result = next_output(synchronize(&mut state, true)).await;
            let DomainMessage::Ui(UiMessage::Channels(
                ChannelsMessage::ProgrammeArtwork(id, Some(response)),
            )) = result
            else {
                panic!("expected a programme image response")
            };
            let journal = server.join().unwrap();
            assert_eq!(journal.len(), 1);
            assert!(journal[0].0.ends_with("references:resolve"));
            if sign_out {
                client.set_token(None).await;
            }
            loaded(&mut state, id, Some(response));
            assert_eq!(
                programme(&state, root).backdrop,
                (!sign_out).then_some(back)
            );
            assert!(
                local(&state, &[root]).is_empty(),
                "artwork never installs a playable reference"
            );
        }
    }

    #[tokio::test]
    async fn only_disclosed_distinct_programmes_request_art_and_stale_work_cannot_return()
     {
        let (mut state, _, _) = collections::hydration::tests::fixture(1).await;
        state.domains.ui.state.view = ViewState::Channels;
        state.domains.ui.state.channels.personal_content =
            ContentTaskAuthority::capture(&state);
        let root = MediaID::default();
        let p = &mut state.domains.ui.state.channels.personal;
        for archived in [true, false, false] {
            let id = Uuid::new_v4();
            p.channels.push(ChannelRow {
                id,
                title: "Films".into(),
                personal: true,
                archived,
            });
            p.guide.facts.insert(
                id,
                Facts {
                    current_media: Some(if archived {
                        MediaID::default()
                    } else {
                        root
                    }),
                    ..Facts::default()
                },
            );
        }
        drop(synchronize(&mut state, true));
        let cache = &state.domains.ui.state.channels.programme_art;
        let request = cache.pending.clone().expect("one cold batch");
        assert_eq!(request.media_ids, vec![root]);
        drop(synchronize(&mut state, true));
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .programme_art
                .pending
                .as_ref()
                .unwrap()
                .request_id,
            request.request_id
        );
        let p = &mut state.domains.ui.state.channels.personal;
        p.guide.query = "unrelated".into();
        drop(synchronize(&mut state, true));
        loaded(&mut state, request.request_id, None);
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .programme_art
                .entries
                .is_empty()
        );
        state.domains.ui.state.channels.personal.guide.query.clear();
        drop(synchronize(&mut state, true));
        let next = state
            .domains
            .ui
            .state
            .channels
            .programme_art
            .pending
            .as_ref()
            .unwrap()
            .request_id;
        assert_ne!(next, request.request_id);
        loaded(&mut state, next, None);
        drop(synchronize(&mut state, true));
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .programme_art
                .pending
                .is_none(),
            "a failed read cannot cause a request loop"
        );
        state.server_url.push_str("/other");
        drop(synchronize(&mut state, true));
        assert!(
            state
                .domains
                .ui
                .state
                .channels
                .programme_art
                .scene
                .is_none()
        );
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
    }
}
