use crate::{
    domains::{
        media::selectors,
        ui::{
            background_ui::BackgroundMessage,
            channels::{ChannelsMessage, authoring::personal},
            collection_save::CollectionSaveMessage,
            messages::UiMessage,
            playback_ui::PlaybackMessage,
            shell_ui::UiShellMessage,
            types::BackdropAspectMode,
            views::{
                detail::{
                    DetailAction, DetailActionMenuItem, DetailArtAspect,
                    DetailArtwork, DetailBackdropControl, DetailContentKind,
                    DetailEmptyState, DetailLayoutInput,
                    DetailMetadataImportance, DetailMetadataPill, DetailNotice,
                    DetailOverviewSection, DetailPageModel,
                    DetailRailActivationPolicy, DetailRailCardVariant,
                    DetailRailItem, DetailRailKind, DetailRelationshipRail,
                    DetailSection, DetailTone, model::DetailActionContext,
                    prioritize_metadata_items, registered_detail_rail_adapters,
                    solve_detail_layout_with_sizes,
                    view_detail_stage_with_registered_rails,
                },
                virtual_carousel::types::CarouselKey,
            },
        },
    },
    state::State,
};

use ferrex_core::player_prelude::{
    MediaIDLike, SeasonLike, SeriesDetailsLike, SeriesLike, UserWatchState,
};
use ferrex_model::{
    EpisodeID, EpisodeReference, MediaID, SeasonID, SeasonReference, SeriesID,
};
use iced::Element;
use lucide_icons::Icon;
use rkyv::option::ArchivedOption;
use uuid::Uuid;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_series_detail(
    state: &State,
    series_id: SeriesID,
) -> Element<'static, UiMessage> {
    let series_uuid = series_id.to_uuid();
    let series_yoke_arc = match state
        .domains
        .ui
        .state
        .series_yoke_cache
        .peek_ref(&series_uuid)
    {
        Some(arc) => arc,
        _ => match state
            .domains
            .ui
            .state
            .repo_accessor
            .get_series_yoke(&MediaID::Series(series_id))
        {
            Ok(yoke) => {
                let arc = std::sync::Arc::new(yoke);
                state
                    .domains
                    .ui
                    .state
                    .series_yoke_cache
                    .insert(series_uuid, arc.clone());
                arc
            }
            Err(error) => {
                log::warn!(
                    "[TV] Failed to fetch series yoke for {}: {:?}",
                    series_uuid,
                    error
                );
                return view_repository_unavailable(
                    state,
                    DetailContentKind::Series,
                    "Series unavailable",
                    format!(
                        "Series {series_uuid} is not available from the local repository. Use Back or Home, then retry after the library has refreshed."
                    ),
                );
            }
        },
    };

    let series = series_yoke_arc.get();
    let series_details = series.details();
    let media_uuid = series_id.to_uuid();
    let poster_iid = archived_uuid(&series_details.primary_poster_iid);

    let seasons_result = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_seasons(&series_id);
    let (seasons, seasons_error) = match seasons_result {
        Ok(seasons) => (seasons, None),
        Err(error) => {
            log::warn!(
                "[TV] Failed to fetch seasons for series {}: {:?}",
                series_id,
                error
            );
            (Vec::new(), Some(format!("{error:?}")))
        }
    };

    let next_episode =
        selectors::select_next_episode_for_series(state, series_id)
            .and_then(|episode_id| episode_playback_target(state, episode_id))
            .filter(|target| target.series_id == series_id);
    let genres = series_details.genres().join(", ");
    let subtitle = if genres.is_empty() {
        "Series".to_string()
    } else {
        format!("Series • {genres}")
    };

    let mut metadata = Vec::new();
    if let Some(first_air_date) = series_details.first_air_date()
        && let Some(year) = first_air_date.split('-').next()
        && !year.is_empty()
    {
        metadata.push(
            DetailMetadataPill::neutral(year.to_string())
                .with_importance(DetailMetadataImportance::Primary),
        );
    }
    if !seasons.is_empty() {
        metadata.push(DetailMetadataPill::neutral(plural_label(
            seasons.len(),
            "season",
            "seasons",
        )));
        let total_eps: u16 = seasons
            .iter()
            .map(|season| season.details.episode_count)
            .sum();
        if total_eps > 0 {
            metadata.push(DetailMetadataPill::neutral(plural_label(
                total_eps as usize,
                "episode",
                "episodes",
            )));
        }
    } else {
        if let Some(count) = series_details.num_seasons() {
            metadata.push(DetailMetadataPill::neutral(plural_label(
                count as usize,
                "season",
                "seasons",
            )));
        }
        if let Some(count) = series_details.num_episodes() {
            metadata.push(DetailMetadataPill::neutral(plural_label(
                count as usize,
                "episode",
                "episodes",
            )));
        }
    }
    if let Some(rating) = series_details.vote_average() {
        metadata.push(DetailMetadataPill::rating(format!("★ {:.1}", rating)));
    }
    prioritize_metadata_items(&mut metadata);

    let mut model = DetailPageModel::new(
        DetailContentKind::Series,
        series.title().to_string(),
    )
    .with_eyebrow("Series Details")
    .with_subtitle(subtitle)
    .with_hero_art(DetailArtwork::tv_poster(
        media_uuid,
        poster_iid,
        format!("{} poster", series.title()),
    ));
    model.metadata = metadata;
    model.actions = series_actions(series_id, next_episode.as_ref());
    model.actions.push(series_follow_action(
        &state.domains.ui.state.channels.personal,
        series_id,
    ));
    model.action_context = next_episode
        .as_ref()
        .map(|target| episode_action_context(target, &model.actions, true));

    if let Some(overview) = series_details.overview() {
        model.sections.push(DetailSection::Overview(
            DetailOverviewSection::new(overview.to_string()),
        ));
    }

    if let Some(error) = seasons_error {
        model.sections.push(warning_notice(
            "Season rows unavailable",
            format!(
                "Local season rows for series {series_uuid} could not be read ({error}). Use Back or Home, then retry after the repository recovers."
            ),
        ));
        ensure_recovery_actions(&mut model.actions);
    } else if seasons.is_empty() {
        model.sections.push(warning_notice(
            "No local seasons",
            format!(
                "No local season rows were found for series {series_uuid}. Use Back or Home, then refresh the library if this series should have playable seasons."
            ),
        ));
        ensure_recovery_actions(&mut model.actions);
    } else {
        model.sections.push(DetailSection::RelationshipRail(
            seasons_relationship_rail(series_id, &seasons),
        ));
    }

    if next_episode.is_none() {
        model.sections.push(warning_notice(
            "Playback unavailable",
            format!(
                "No local episode mapping is available for series {series_uuid}. The primary play action is disabled until an episode row exists."
            ),
        ));
    }

    view_adaptive_tv_detail(model, state)
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_season_detail(
    state: &State,
    series_id: &SeriesID,
    season_id: &SeasonID,
) -> Element<'static, UiMessage> {
    let season_uuid = season_id.to_uuid();
    let season_yoke_arc = match state
        .domains
        .ui
        .state
        .season_yoke_cache
        .peek_ref(&season_uuid)
    {
        Some(arc) => arc,
        _ => match state
            .domains
            .ui
            .state
            .repo_accessor
            .get_season_yoke(&MediaID::Season(*season_id))
        {
            Ok(yoke) => {
                let arc = std::sync::Arc::new(yoke);
                state
                    .domains
                    .ui
                    .state
                    .season_yoke_cache
                    .insert(season_uuid, arc.clone());
                arc
            }
            Err(error) => {
                log::warn!(
                    "[TV] Failed to fetch season yoke for {}: {:?}",
                    season_uuid,
                    error
                );
                return view_repository_unavailable(
                    state,
                    DetailContentKind::Season,
                    "Season unavailable",
                    format!(
                        "Season {season_uuid} is not available from the local repository. Use Back or Home, then retry after the library has refreshed."
                    ),
                );
            }
        },
    };

    let season = season_yoke_arc.get();
    let title = season_title(season.details.season_number.into());
    let poster_iid = archived_uuid(&season.details.primary_poster_iid);
    let next_episode =
        selectors::select_next_episode_for_season(state, *season_id)
            .and_then(|episode_id| episode_playback_target(state, episode_id))
            .filter(|target| target.season_id == *season_id);

    let episodes_result = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_season_episodes(season_id);
    let (episodes, episodes_error) = match episodes_result {
        Ok(episodes) => (episodes, None),
        Err(error) => {
            log::warn!(
                "[TV] Failed to fetch episodes for season {}: {:?}",
                season_id,
                error
            );
            (Vec::new(), Some(format!("{error:?}")))
        }
    };

    let mut metadata = vec![
        DetailMetadataPill::neutral(plural_label(
            season.num_episodes() as usize,
            "episode",
            "episodes",
        ))
        .with_importance(DetailMetadataImportance::Primary),
    ];
    if let Some(air_date) = season.details.air_date.as_ref()
        && let Some(year) = air_date.split('-').next()
        && !year.is_empty()
    {
        metadata.push(DetailMetadataPill::neutral(year.to_string()));
    }
    prioritize_metadata_items(&mut metadata);

    let mut model =
        DetailPageModel::new(DetailContentKind::Season, title.clone())
            .with_eyebrow("Season Details")
            .with_subtitle(series_detail_subtitle(state, series_id))
            .with_hero_art(DetailArtwork::tv_poster(
                season_uuid,
                poster_iid,
                format!("{title} poster"),
            ));
    model.metadata = metadata;
    model.actions = season_actions(*season_id, next_episode.as_ref());
    model.action_context = next_episode
        .as_ref()
        .map(|target| episode_action_context(target, &model.actions, true));

    if let Some(overview) = season.details.overview.as_ref() {
        model.sections.push(DetailSection::Overview(
            DetailOverviewSection::new(overview.to_string()),
        ));
    }

    if let Some(error) = episodes_error {
        model.sections.push(warning_notice(
            "Episode rows unavailable",
            format!(
                "Local episode rows for season {season_uuid} could not be read ({error}). Use Back or Home, then retry after the repository recovers."
            ),
        ));
        ensure_recovery_actions(&mut model.actions);
    } else if episodes.is_empty() {
        model.sections.push(warning_notice(
            "No local episodes",
            format!(
                "No local episode rows were found for season {season_uuid}. Use Back or Home, then refresh the library if this season should have playable episodes."
            ),
        ));
        ensure_recovery_actions(&mut model.actions);
    } else {
        model.sections.push(DetailSection::RelationshipRail(
            episodes_relationship_rail(*season_id, &episodes),
        ));
    }

    if next_episode.is_none() {
        model.sections.push(warning_notice(
            "Playback unavailable",
            format!(
                "No local episode rows were found for season {season_uuid}. The primary play action is disabled until episode rows exist."
            ),
        ));
    }

    view_adaptive_tv_detail(model, state)
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_episode_detail(
    state: &State,
    episode_id: &EpisodeID,
) -> Element<'static, UiMessage> {
    let episode_uuid = episode_id.to_uuid();
    let episode_yoke_arc = match state
        .domains
        .ui
        .state
        .episode_yoke_cache
        .peek_ref(&episode_uuid)
    {
        Some(arc) => arc,
        _ => match state
            .domains
            .ui
            .state
            .repo_accessor
            .get_episode_yoke(&MediaID::Episode(*episode_id))
        {
            Ok(yoke) => {
                let arc = std::sync::Arc::new(yoke);
                state
                    .domains
                    .ui
                    .state
                    .episode_yoke_cache
                    .insert(episode_uuid, arc.clone());
                arc
            }
            Err(error) => {
                log::warn!(
                    "[TV] Failed to fetch episode yoke for {}: {:?}",
                    episode_uuid,
                    error
                );
                return view_repository_unavailable(
                    state,
                    DetailContentKind::Episode,
                    "Episode unavailable",
                    format!(
                        "Episode {episode_uuid} is not available from the local repository. Use Back or Home, then retry after the library has refreshed."
                    ),
                );
            }
        },
    };

    let episode = episode_yoke_arc.get();
    let still_iid = archived_uuid(&episode.details.primary_still_iid);
    let episode_title = if episode.details.name.is_empty() {
        format!("Episode {}", episode.details.episode_number)
    } else {
        episode.details.name.to_string()
    };
    let episode_code = format!(
        "S{:02}E{:02}",
        episode.details.season_number, episode.details.episode_number
    );

    let mut metadata = vec![
        DetailMetadataPill::neutral(episode_code.clone())
            .with_importance(DetailMetadataImportance::Primary),
    ];
    if let Some(air_date) = episode.details.air_date.as_ref() {
        metadata.push(DetailMetadataPill::neutral(air_date.to_string()));
    }
    if let Some(runtime) = episode.details.runtime.as_ref() {
        metadata.push(DetailMetadataPill::neutral(format!("{} min", runtime)));
    }
    if let Some(rating) = episode.details.vote_average.as_ref() {
        metadata.push(DetailMetadataPill::rating(format!("★ {:.1}", rating)));
    }
    prioritize_metadata_items(&mut metadata);

    let mut model =
        DetailPageModel::new(DetailContentKind::Episode, episode_title.clone())
            .with_eyebrow("Episode Details")
            .with_subtitle(episode_code.clone())
            .with_hero_art(DetailArtwork::still(
                episode_uuid,
                still_iid,
                format!("{episode_title} still"),
            ));
    model.metadata = metadata;
    let playback_target = EpisodePlaybackTarget {
        id: *episode_id,
        series_id: SeriesID(episode.series_id.0),
        season_id: SeasonID(episode.season_id.0),
        label: format!("{episode_code} · {episode_title}"),
        watch: episode_watch_info(
            state.domains.media.state.user_watch_state.as_ref(),
            *episode_id,
        ),
    };
    model.actions = episode_actions(&playback_target);
    let media = MediaID::Episode(*episode_id);
    if let Some(item) =
        verified_watch_item(state, media).filter(|item| item.watched)
    {
        let label = if item.completion_count > 1 {
            format!("Watched {} times", item.completion_count)
        } else {
            "Watched".into()
        };
        model.metadata.push(
            DetailMetadataPill::playback_state(label, DetailTone::Success)
                .with_icon(Icon::Check),
        );
    }
    let items = watch_menu_items(state, media);
    if !items.is_empty() {
        model
            .actions
            .push(DetailAction::menu("episode-more", "More", items));
    }

    model.action_context = Some(episode_action_context(
        &playback_target,
        &model.actions,
        false,
    ));
    if let Some(context) = model.action_context.as_mut() {
        if context.status.as_deref() == Some("Watched") {
            context.status = None;
        }
    }

    if let Some(overview) = episode.details.overview.as_ref() {
        model.sections.push(DetailSection::Overview(
            DetailOverviewSection::new(overview.to_string()),
        ));
    } else {
        model.sections.push(warning_notice(
            "No overview available",
            "This episode has a local row, but no synopsis was available in the repository metadata.",
        ));
    }

    let season_id = SeasonID(episode.season_id.0);
    match state
        .domains
        .ui
        .state
        .repo_accessor
        .get_season_episodes(&season_id)
    {
        Ok(episodes) if episodes.is_empty() => {
            model.sections.push(episode_siblings_empty_state(season_id));
        }
        Ok(episodes) => {
            model.sections.push(DetailSection::RelationshipRail(
                episode_siblings_relationship_rail(
                    season_id,
                    *episode_id,
                    &episodes,
                ),
            ));
        }
        Err(error) => {
            log::warn!(
                "[TV] Failed to fetch sibling episodes for episode {} in season {}: {:?}",
                episode_uuid,
                season_id,
                error
            );
            model.sections.push(warning_notice(
                "Sibling episodes unavailable",
                format!(
                    "Local episode rows for season {} could not be read ({error:?}). Use Back or Home, then retry after the repository recovers.",
                    season_id.to_uuid()
                ),
            ));
            ensure_recovery_actions(&mut model.actions);
        }
    }

    view_adaptive_tv_detail(model, state)
}

fn view_adaptive_tv_detail(
    mut model: DetailPageModel,
    state: &State,
) -> Element<'static, UiMessage> {
    model.backdrop_controls.push(DetailBackdropControl {
        label: backdrop_control_label(state),
        on_press: BackgroundMessage::ToggleBackdropAspectMode.into(),
    });

    let sizes = &state.domains.ui.state.size_provider;
    let plan = detail_layout_for_model(&model, state);
    let registered_rails = registered_detail_rail_adapters(
        &model.sections,
        &state.domains.ui.state.carousel_registry,
    );

    view_detail_stage_with_registered_rails(
        &model,
        &plan,
        sizes,
        &registered_rails,
    )
}

fn detail_layout_for_model(
    model: &DetailPageModel,
    state: &State,
) -> crate::domains::ui::views::detail::DetailLayoutPlan {
    let aspect = match model.hero_art {
        DetailArtwork::Still { .. } => DetailArtAspect::Still,
        DetailArtwork::Poster { .. }
        | DetailArtwork::Profile { .. }
        | DetailArtwork::None { .. } => DetailArtAspect::Poster,
    };

    solve_detail_layout_with_sizes(
        DetailLayoutInput::from_runtime(
            state.window_size.width,
            state.window_size.height,
            state.domains.ui.state.view.header_height().unwrap_or(0.0),
            state.interface_mode,
            &state.domains.ui.state.size_provider,
            &state.domains.ui.state.scaled_layout,
        )
        .with_hero_art_aspect(aspect),
        &state.domains.ui.state.size_provider,
    )
}

fn view_repository_unavailable(
    state: &State,
    content_kind: DetailContentKind,
    title: impl Into<String>,
    message: impl Into<String>,
) -> Element<'static, UiMessage> {
    let mut model = DetailPageModel::new(content_kind, title.into())
        .with_eyebrow("Details unavailable")
        .with_subtitle("Local repository data is required for this route")
        .with_hero_art(DetailArtwork::None {
            label: "No local artwork".to_string(),
        });
    model.actions = vec![back_action(), home_action()];
    model
        .sections
        .push(danger_notice("Repository unavailable", message));
    view_adaptive_tv_detail(model, state)
}

fn seasons_relationship_rail(
    series_id: SeriesID,
    seasons: &[SeasonReference],
) -> DetailRelationshipRail {
    let key = CarouselKey::ShowSeasons(series_id.to_uuid());
    DetailRelationshipRail {
        id: carousel_key_id(&key),
        kind: DetailRailKind::Seasons,
        card_variant: DetailRailCardVariant::Poster,
        activation_policy: DetailRailActivationPolicy::Navigate,
        carousel_key: Some(key),
        title: "Seasons".to_string(),
        empty_message: Some(format!(
            "No local season rows were found for series {}.",
            series_id.to_uuid()
        )),
        items: seasons
            .iter()
            .map(|season| {
                let title = season_title(season.season_number.value());
                DetailRailItem {
                    id: season.id.to_uuid().to_string(),
                    title: title.clone(),
                    subtitle: Some(plural_label(
                        season.details.episode_count as usize,
                        "episode",
                        "episodes",
                    )),
                    artwork: DetailArtwork::tv_poster(
                        season.id.to_uuid(),
                        season.details.primary_poster_iid,
                        format!("{title} poster"),
                    ),
                    on_press: Some(
                        UiShellMessage::ViewSeason(season.series_id, season.id)
                            .into(),
                    ),
                }
            })
            .collect(),
    }
}

fn episodes_relationship_rail(
    season_id: SeasonID,
    episodes: &[EpisodeReference],
) -> DetailRelationshipRail {
    let key = CarouselKey::SeasonEpisodes(season_id.to_uuid());
    DetailRelationshipRail {
        id: carousel_key_id(&key),
        kind: DetailRailKind::Episodes,
        card_variant: DetailRailCardVariant::StillWide,
        activation_policy: DetailRailActivationPolicy::Navigate,
        carousel_key: Some(key),
        title: "Episodes".to_string(),
        empty_message: Some(format!(
            "No local episode rows were found for season {}.",
            season_id.to_uuid()
        )),
        items: episodes
            .iter()
            .map(|episode| {
                let title = episode_code(episode);
                DetailRailItem {
                    id: episode.id.to_uuid().to_string(),
                    title,
                    subtitle: Some(episode.details.name.clone()),
                    artwork: DetailArtwork::still(
                        episode.id.to_uuid(),
                        episode.details.primary_still_iid,
                        format!("{} still", episode.details.name),
                    ),
                    on_press: Some(
                        UiShellMessage::ViewEpisode(episode.id).into(),
                    ),
                }
            })
            .collect(),
    }
}

fn episode_siblings_relationship_rail(
    season_id: SeasonID,
    current_episode_id: EpisodeID,
    episodes: &[EpisodeReference],
) -> DetailRelationshipRail {
    let key = CarouselKey::DetailEpisodeSiblings(season_id.to_uuid());
    DetailRelationshipRail {
        id: carousel_key_id(&key),
        kind: DetailRailKind::EpisodeSiblings,
        card_variant: DetailRailCardVariant::StillWide,
        activation_policy: DetailRailActivationPolicy::Navigate,
        carousel_key: Some(key),
        title: "This Season".to_string(),
        empty_message: Some(format!(
            "No local sibling episode rows were found for season {}.",
            season_id.to_uuid()
        )),
        items: episodes
            .iter()
            .map(|episode| {
                let title = episode_sibling_title(episode);
                DetailRailItem {
                    id: episode.id.to_uuid().to_string(),
                    title: title.clone(),
                    subtitle: Some(episode_sibling_subtitle(
                        episode,
                        current_episode_id,
                    )),
                    artwork: DetailArtwork::still(
                        episode.id.to_uuid(),
                        episode.details.primary_still_iid,
                        format!("{title} still"),
                    ),
                    on_press: (episode.id != current_episode_id).then(|| {
                        UiShellMessage::ViewEpisode(episode.id).into()
                    }),
                }
            })
            .collect(),
    }
}

fn episode_siblings_empty_state(season_id: SeasonID) -> DetailSection {
    DetailSection::Empty(DetailEmptyState {
        title: "No sibling episodes".to_string(),
        message: format!(
            "No local episode rows were found for season {}. Playback can still be requested for this episode; file availability is checked when opening it.",
            season_id.to_uuid()
        ),
        icon: None,
    })
}

fn episode_sibling_title(episode: &EpisodeReference) -> String {
    if episode.details.name.trim().is_empty() {
        format!("Episode {}", episode.episode_number.value())
    } else {
        episode.details.name.clone()
    }
}

fn episode_sibling_subtitle(
    episode: &EpisodeReference,
    current_episode_id: EpisodeID,
) -> String {
    let mut parts = vec![episode_code(episode)];
    if episode.id == current_episode_id {
        parts.push("Current".to_string());
    } else if let Some(runtime) = episode.details.runtime {
        parts.push(format!("{runtime} min"));
    }
    parts.join(" • ")
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum EpisodeWatchInfo {
    Unknown,
    NoSavedPosition,
    Completed,
    Resume(f32),
}

fn episode_watch_info(
    watch_state: Option<&UserWatchState>,
    episode_id: EpisodeID,
) -> EpisodeWatchInfo {
    let Some(watch_state) = watch_state else {
        return EpisodeWatchInfo::Unknown;
    };
    let id = episode_id.to_uuid();
    if watch_state.completed.contains(&id) {
        return EpisodeWatchInfo::Completed;
    }
    match watch_state.get_by_media_id(&id) {
        // The shared rule (D2, D9, D16): the label and the start position
        // agree, and a position at or past the duration counts as watched.
        Some(item) if item.media_id == id => {
            use ferrex_presentation::play_intent::{
                EpisodeWatch, StartChoice, episode_watch, seconds_from_ms,
                start_choice,
            };
            let policy = crate::domains::ui::playback_ui::start::RESUME_POLICY;
            let progress =
                crate::domains::ui::playback_ui::start::progress_fact(
                    Some(watch_state),
                    MediaID::Episode(episode_id),
                );
            match (
                start_choice(&progress, &policy),
                episode_watch(&progress, &policy),
            ) {
                (StartChoice::Resume { position_ms }, _) => {
                    EpisodeWatchInfo::Resume(seconds_from_ms(position_ms) as f32)
                }
                (_, EpisodeWatch::Completed) => EpisodeWatchInfo::Completed,
                _ => EpisodeWatchInfo::Unknown,
            }
        }
        Some(_) => EpisodeWatchInfo::Unknown,
        None => EpisodeWatchInfo::NoSavedPosition,
    }
}

struct EpisodePlaybackTarget {
    id: EpisodeID,
    series_id: SeriesID,
    season_id: SeasonID,
    label: String,
    watch: EpisodeWatchInfo,
}

fn episode_playback_target(
    state: &State,
    episode_id: EpisodeID,
) -> Option<EpisodePlaybackTarget> {
    let ferrex_model::Media::Episode(episode) = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Episode(episode_id))
        .ok()?
    else {
        return None;
    };
    if episode.id != episode_id {
        return None;
    }
    Some(EpisodePlaybackTarget {
        id: episode_id,
        series_id: episode.series_id,
        season_id: episode.season_id,
        label: format!(
            "{} · {}",
            episode_code(&episode),
            episode_sibling_title(&episode),
        ),
        watch: episode_watch_info(
            state.domains.media.state.user_watch_state.as_ref(),
            episode_id,
        ),
    })
}

fn series_actions(
    series_id: SeriesID,
    next_episode: Option<&EpisodePlaybackTarget>,
) -> Vec<DetailAction> {
    let mut actions = if let Some(target) = next_episode {
        bound_episode_actions(target, "play-next", "play-next-mpv")
    } else {
        vec![
            DetailAction::disabled("play-next", "Play episode")
                .with_subtitle("No local episode rows available"),
            back_action(),
            home_action(),
        ]
    };
    actions.push(DetailAction::secondary(
        "save-to-collection",
        "Save to collection",
        CollectionSaveMessage::Open(MediaID::Series(series_id)).into(),
    ));
    actions
}

/// Standard Detail uses its existing secondary icon buttons. The both-mode
/// owner binds context; this leaf only projects the one canonical reducer.
fn series_follow_action(
    state: &personal::PersonalState,
    series: SeriesID,
) -> DetailAction {
    use personal::{Message, model::WritePhase};
    let action = |label, message| {
        DetailAction::secondary(
            "series-follow",
            label,
            ChannelsMessage::Personal(message).into(),
        )
        .with_icon(Icon::Plus)
    };
    if state
        .follow_context
        .as_ref()
        .map(|context| context.series_id)
        != Some(series)
    {
        return DetailAction::disabled("series-follow", "Checking Follow…")
            .with_icon(Icon::Plus);
    }
    if let Some(attempt) = state.pending_follow(series) {
        return if attempt.phase == WritePhase::Pending {
            DetailAction::disabled("series-follow", "Following…")
                .with_icon(Icon::Plus)
        } else {
            action("Retry Follow", Message::RetryWrite(attempt.command_id))
                .with_icon(Icon::RotateCcw)
                .with_subtitle("Follow isn’t confirmed")
        };
    }
    if let Some(error) = &state.following.error {
        return action("Check Follow status", Message::RefreshFollowing)
            .with_icon(Icon::RefreshCw)
            .with_subtitle(error.clone());
    }
    if !state.capability_checked
        || (!state.following.loaded && state.following.get(series).is_none())
    {
        return DetailAction::disabled("series-follow", "Checking Follow…")
            .with_icon(Icon::Plus);
    }
    if !state.limits.as_ref().is_some_and(|limits| limits.follow) {
        return DetailAction::disabled("series-follow", "Follow unavailable")
            .with_icon(Icon::Plus)
            .with_subtitle("Not available on this server");
    }
    if state.following.get(series).is_some() {
        return action(
            "Following · Open channel",
            Message::OpenFollowing(series),
        )
        .with_icon(Icon::Check);
    }
    let mut follow = action("Follow", Message::Follow(series));
    if let Some(error) = state.writes.values().find_map(|attempt| {
        (attempt.phase == WritePhase::Rejected
            && state.follow_attempt_matches(attempt, series))
        .then_some(attempt.failure.as_ref())
        .flatten()
    }) {
        follow = follow.with_subtitle(error.to_string());
    }
    follow
}

fn season_actions(
    season_id: SeasonID,
    next_episode: Option<&EpisodePlaybackTarget>,
) -> Vec<DetailAction> {
    if let Some(target) = next_episode {
        bound_episode_actions(target, "play-season", "play-season-mpv")
    } else {
        vec![
            DetailAction::disabled("play-season", "Play episode")
                .with_subtitle(format!(
                    "No local episode rows found for {}",
                    season_id.to_uuid()
                )),
            back_action(),
            home_action(),
        ]
    }
}

fn episode_actions(target: &EpisodePlaybackTarget) -> Vec<DetailAction> {
    bound_episode_actions(target, "play-episode", "play-episode-mpv")
}

fn episode_action_context(
    target: &EpisodePlaybackTarget,
    actions: &[DetailAction],
    show_target_label: bool,
) -> DetailActionContext {
    let media_id = MediaID::Episode(target.id);
    DetailActionContext {
        media_id,
        action_ids: actions
            .iter()
            .filter(|action| {
                matches!(
                    action.on_press.as_ref(),
                    Some(UiMessage::Playback(
                        PlaybackMessage::PlayMediaWithIdAt(id, _)
                        | PlaybackMessage::PlayMediaWithIdFromStart(id)
                        | PlaybackMessage::PlayMediaWithIdInMpv(id)
                    )) if *id == media_id
                )
            })
            .map(|action| action.id.clone())
            .collect(),
        label: show_target_label.then(|| target.label.clone()),
        status: match target.watch {
            EpisodeWatchInfo::Unknown => {
                Some("Saved position unavailable".into())
            }
            EpisodeWatchInfo::NoSavedPosition => {
                Some("No saved position".into())
            }
            EpisodeWatchInfo::Completed => Some("Watched".into()),
            EpisodeWatchInfo::Resume(_) => None,
        },
    }
}

fn bound_episode_actions(
    target: &EpisodePlaybackTarget,
    primary_id: &str,
    mpv_id: &str,
) -> Vec<DetailAction> {
    let media_id = MediaID::Episode(target.id);
    let mut actions = match target.watch {
        EpisodeWatchInfo::Resume(position) => vec![
            DetailAction::primary(
                primary_id,
                format!("Resume · {}", episode_position_label(position)),
                PlaybackMessage::PlayMediaWithIdAt(media_id, position).into(),
            ),
            DetailAction::secondary(
                format!("{primary_id}-from-start"),
                "Play from beginning",
                PlaybackMessage::PlayMediaWithIdFromStart(media_id).into(),
            ),
        ],
        _ => vec![DetailAction::primary(
            primary_id,
            "Play from beginning",
            PlaybackMessage::PlayMediaWithIdFromStart(media_id).into(),
        )],
    };
    actions.push(DetailAction::secondary(
        mpv_id,
        "Play in MPV",
        PlaybackMessage::PlayMediaWithIdInMpv(media_id).into(),
    ));
    actions
}

fn episode_position_label(position: f32) -> String {
    let seconds = position as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

fn ensure_recovery_actions(actions: &mut Vec<DetailAction>) {
    push_action_if_missing(actions, back_action());
    push_action_if_missing(actions, home_action());
}

fn push_action_if_missing(
    actions: &mut Vec<DetailAction>,
    action: DetailAction,
) {
    if !actions.iter().any(|existing| existing.id == action.id) {
        actions.push(action);
    }
}

fn back_action() -> DetailAction {
    DetailAction::secondary("back", "Back", UiShellMessage::NavigateBack.into())
}

fn home_action() -> DetailAction {
    DetailAction::secondary("home", "Home", UiShellMessage::NavigateHome.into())
}

fn warning_notice(
    title: impl Into<String>,
    message: impl Into<String>,
) -> DetailSection {
    DetailSection::Notice(DetailNotice {
        title: title.into(),
        message: message.into(),
        tone: DetailTone::Warning,
    })
}

fn danger_notice(
    title: impl Into<String>,
    message: impl Into<String>,
) -> DetailSection {
    DetailSection::Notice(DetailNotice {
        title: title.into(),
        message: message.into(),
        tone: DetailTone::Danger,
    })
}

fn archived_uuid(value: &ArchivedOption<Uuid>) -> Option<Uuid> {
    match value {
        ArchivedOption::Some(iid) => Some(*iid),
        ArchivedOption::None => None,
    }
}

fn season_title(season_number: u16) -> String {
    if season_number == 0 {
        "Specials".to_string()
    } else {
        format!("Season {season_number}")
    }
}

fn episode_code(episode: &EpisodeReference) -> String {
    format!(
        "S{:02}E{:02}",
        episode.season_number.value(),
        episode.episode_number.value()
    )
}

fn plural_label(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

fn carousel_key_id(key: &CarouselKey) -> String {
    format!("{key:?}")
}

fn series_detail_subtitle(state: &State, series_id: &SeriesID) -> String {
    match state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Series(*series_id))
    {
        Ok(ferrex_model::Media::Series(series)) => series.title().to_string(),
        Ok(_) | Err(_) => format!("Series {}", series_id.to_uuid()),
    }
}

fn backdrop_control_label(state: &State) -> String {
    match state
        .domains
        .ui
        .state
        .background_shader_state
        .backdrop_aspect_mode
    {
        BackdropAspectMode::Auto => "Backdrop: Auto".to_string(),
        BackdropAspectMode::Force21x9 => "Backdrop: 21:9".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::domains::ui::views::virtual_carousel::{
        CarouselConfig, CarouselRegistry,
    };

    #[test]
    fn standard_detail_follow_routes_original_series_and_uncertain_retry() {
        use ferrex_player_api::channels::{
            PersonalChannelError, PersonalDelivery,
        };
        use personal::{
            Effect, Message, WritePayload, WriteResponse, model::*,
        };
        let series = SeriesID(Uuid::new_v4());
        let authority = Authority {
            epoch: Uuid::new_v4(),
            account_id: Uuid::new_v4(),
            server: "http://fixture.invalid".into(),
            api_identity: 1,
        };
        let mut state = personal::PersonalState::default();
        state.authority = Some(authority.clone());
        state.scene = Uuid::new_v4();
        state.capability_checked = true;
        state.follow_context = Some(FollowContext {
            series_id: series,
            canonical_series_key: None,
        });
        state.limits = Some(Limits {
            max_sources: 50,
            max_turn_items: 50,
            max_forecast_items: 50,
            processing: vec![Processing::AfterEpisode],
            source_orders: vec![SourceOrder::ShuffledRounds],
            turn_kinds: vec![TurnKind::OneItem],
            caught_up: vec![CaughtUp::Wait],
            refresh_seconds: 30,
            manual_watch: false,
            undo: false,
            follow: true,
        });
        assert!(state.following.replace(vec![]));
        let extract = |action: DetailAction| match action.on_press {
            Some(UiMessage::Channels(ChannelsMessage::Personal(message))) => {
                message
            }
            _ => panic!("typed standard Detail caller"),
        };
        let follow = extract(series_follow_action(&state, series));
        let effects = personal::update(&mut state, follow);
        let [Effect::Write { command_id, .. }] = effects.as_slice() else {
            panic!("one canonical Follow write");
        };
        let command = *command_id;
        assert!(matches!(state.writes[&command].payload,
            WritePayload::Follow { series_id, expected_channel_revision: None } if series_id == series));
        assert!(series_follow_action(&state, series).on_press.is_none());
        personal::update(
            &mut state,
            Message::WriteCompleted {
                authority: authority.clone(),
                command_id: command,
                result: Err(PersonalChannelError::protocol(
                    PersonalDelivery::Uncertain,
                )),
            },
        );
        let retry = extract(series_follow_action(&state, series));
        assert!(matches!(retry, Message::RetryWrite(id) if id == command));
        let effects = personal::update(&mut state, retry);
        assert!(
            matches!(effects.as_slice(), [Effect::Write { command_id, .. }] if *command_id == command)
        );
        assert!(matches!(state.writes[&command].payload,
            WritePayload::Follow { series_id, .. } if series_id == series));
        let channel = Uuid::new_v4();
        let canonical_series_key = ferrex_model::channels::CanonicalSeriesKey {
            provider: ferrex_model::channels::CanonicalProvider::Tmdb,
            series_id: 42,
        };
        let source = Uuid::new_v4();
        let read = personal::update(
            &mut state,
            Message::WriteCompleted {
                authority,
                command_id: command,
                result: Ok(WriteResponse::Followed {
                    series_id: series,
                    canonical_series_key,
                    channel_id: channel,
                    source_id: source,
                    definition_revision: 1,
                }),
            },
        );
        // A receipt must not manufacture current membership after removal. Wait
        // for the canonical read required by this existing reducer before Open.
        assert!(series_follow_action(&state, series).on_press.is_none());
        let key = read
            .iter()
            .find_map(|effect| match effect {
                Effect::Read { key, .. }
                    if key.target == ReadTarget::Following =>
                {
                    Some(key.clone())
                }
                _ => None,
            })
            .expect("factual membership read");
        let limits = state.limits.clone();
        personal::update(
            &mut state,
            Message::ReadCompleted {
                key,
                result: Ok(personal::ReadResponse::Following {
                    limits,
                    members: vec![FollowMembership {
                        canonical_series_key,
                        channel_id: channel,
                        source_id: source,
                    }],
                }),
            },
        );
        let open = extract(series_follow_action(&state, series));
        assert!(matches!(personal::update(&mut state, open).as_slice(),
            [Effect::OpenPersonal(id)] if *id == channel));
        // An unrelated Series cannot render the earlier context's active control.
        assert!(
            series_follow_action(&state, SeriesID(Uuid::new_v4()))
                .on_press
                .is_none()
        );
        state.follow_context = None;
        assert!(series_follow_action(&state, series).on_press.is_none());
    }

    #[test]
    fn season_title_names_specials_without_numeric_prefix() {
        assert_eq!(season_title(0), "Specials");
        assert_eq!(season_title(2), "Season 2");
    }

    #[test]
    fn plural_label_uses_singular_only_for_one() {
        assert_eq!(plural_label(0, "episode", "episodes"), "0 episodes");
        assert_eq!(plural_label(1, "episode", "episodes"), "1 episode");
        assert_eq!(plural_label(7, "episode", "episodes"), "7 episodes");
    }

    #[test]
    fn relationship_rails_keep_typed_carousel_keys() {
        let series_id = SeriesID(Uuid::nil());
        let season_id = SeasonID(Uuid::nil());

        let episode_id = EpisodeID(Uuid::nil());
        let seasons = seasons_relationship_rail(series_id, &[]);
        let episodes = episodes_relationship_rail(season_id, &[]);
        let siblings =
            episode_siblings_relationship_rail(season_id, episode_id, &[]);

        assert_eq!(
            seasons.carousel_key,
            Some(CarouselKey::ShowSeasons(series_id.to_uuid()))
        );
        assert_eq!(
            episodes.carousel_key,
            Some(CarouselKey::SeasonEpisodes(season_id.to_uuid()))
        );
        assert_eq!(
            siblings.carousel_key,
            Some(CarouselKey::DetailEpisodeSiblings(season_id.to_uuid()))
        );
        assert!(seasons.id.starts_with("ShowSeasons"));
        assert!(episodes.id.starts_with("SeasonEpisodes"));
        assert!(siblings.id.starts_with("DetailEpisodeSiblings"));
    }

    #[test]
    fn tv_detail_stage_adapters_keep_registered_carousel_state() {
        let series_id = SeriesID(Uuid::from_u128(11));
        let season_id = SeasonID(Uuid::from_u128(12));
        let registered_key = CarouselKey::ShowSeasons(series_id.to_uuid());
        let missing_key = CarouselKey::SeasonEpisodes(season_id.to_uuid());
        let sections = vec![
            DetailSection::Overview(DetailOverviewSection::new(
                "Overview copy stays in the shared stage hero.",
            )),
            DetailSection::RelationshipRail(DetailRelationshipRail {
                id: "registered-seasons".to_string(),
                kind: DetailRailKind::Seasons,
                card_variant: DetailRailCardVariant::Poster,
                activation_policy: DetailRailActivationPolicy::Navigate,
                carousel_key: Some(registered_key.clone()),
                title: "Seasons".to_string(),
                items: Vec::new(),
                empty_message: None,
            }),
            DetailSection::RelationshipRail(DetailRelationshipRail {
                id: "missing-episodes".to_string(),
                kind: DetailRailKind::Episodes,
                card_variant: DetailRailCardVariant::StillWide,
                activation_policy: DetailRailActivationPolicy::Play,
                carousel_key: Some(missing_key),
                title: "Episodes".to_string(),
                items: Vec::new(),
                empty_message: None,
            }),
            DetailSection::RelationshipRail(DetailRelationshipRail {
                id: "anonymous".to_string(),
                kind: DetailRailKind::Related,
                card_variant: DetailRailCardVariant::StillWide,
                activation_policy: DetailRailActivationPolicy::ActivateItem,
                carousel_key: None,
                title: "Related".to_string(),
                items: Vec::new(),
                empty_message: None,
            }),
        ];
        let mut registry = CarouselRegistry::new();
        registry.ensure_default(
            registered_key.clone(),
            6,
            960.0,
            CarouselConfig::poster_defaults(),
            1.0,
        );

        let adapters = registered_detail_rail_adapters(&sections, &registry);

        assert_eq!(adapters.len(), 1);
        assert_eq!(adapters[0].key, &registered_key);
        assert_eq!(adapters[0].carousel_state.total_items, 6);
    }

    #[test]
    fn missing_row_recovery_actions_include_back_and_home() {
        let series_id = SeriesID(Uuid::from_u128(1));
        let episode_id = EpisodeID(Uuid::from_u128(2));
        let target = test_target(episode_id, EpisodeWatchInfo::NoSavedPosition);
        let mut actions = series_actions(series_id, Some(&target));

        ensure_recovery_actions(&mut actions);
        ensure_recovery_actions(&mut actions);

        assert_eq!(
            actions.iter().filter(|action| action.id == "back").count(),
            1
        );
        assert_eq!(
            actions.iter().filter(|action| action.id == "home").count(),
            1
        );
    }

    #[test]
    fn series_mpv_action_selects_the_explicit_mpv_route() {
        let series_id = SeriesID(Uuid::from_u128(1));
        let episode_id = EpisodeID(Uuid::from_u128(2));
        let target = test_target(episode_id, EpisodeWatchInfo::NoSavedPosition);
        let actions = series_actions(series_id, Some(&target));

        let mpv_action = actions
            .iter()
            .find(|action| action.id == "play-next-mpv")
            .expect("series actions should expose an MPV action");

        assert_eq!(mpv_action.label, "Play in MPV");
        match mpv_action.on_press.as_ref() {
            Some(UiMessage::Playback(
                PlaybackMessage::PlayMediaWithIdInMpv(MediaID::Episode(
                    actual_episode_id,
                )),
            )) => assert_eq!(actual_episode_id, &episode_id),
            other => {
                panic!("expected MPV episode playback action, got {other:?}")
            }
        }
    }

    fn test_target(
        id: EpisodeID,
        watch: EpisodeWatchInfo,
    ) -> EpisodePlaybackTarget {
        EpisodePlaybackTarget {
            id,
            series_id: SeriesID(Uuid::from_u128(10)),
            season_id: SeasonID(Uuid::from_u128(20)),
            label: "S02E03 · The Relay".to_string(),
            watch,
        }
    }

    #[test]
    fn episode_rail_opens_the_selected_episode_without_playback() {
        let id = EpisodeID(Uuid::from_u128(30));
        let target = test_target(id, EpisodeWatchInfo::NoSavedPosition);
        let episode: EpisodeReference = serde_json::from_value(serde_json::json!({
            "id": id,
            "library_id": Uuid::from_u128(40),
            "episode_number": 3,
            "season_number": 2,
            "season_id": target.season_id,
            "series_id": target.series_id,
            "tmdb_series_id": 50,
            "details": {"id": 60, "episode_number": 3, "season_number": 2, "name": "The Relay"},
            "endpoint": "/fixture/episode",
            "file": {
                "id": Uuid::from_u128(70),
                "media_id": MediaID::Episode(id),
                "path": "/fixture/not-playable.mkv",
                "filename": "not-playable.mkv",
                "size": 0,
                "discovered_at": "2026-10-02T00:00:00Z",
                "created_at": "2026-10-02T00:00:00Z",
                "library_id": Uuid::from_u128(40)
            }
        })).unwrap();
        let rail = episodes_relationship_rail(target.season_id, &[episode]);
        assert_eq!(
            rail.activation_policy,
            DetailRailActivationPolicy::Navigate
        );
        assert_eq!(rail.items[0].title, "S02E03");
        assert!(matches!(
            rail.items[0].on_press,
            Some(UiMessage::Shell(UiShellMessage::ViewEpisode(actual))) if actual == id
        ));
    }

    #[test]
    fn all_tv_resume_controls_bind_the_displayed_episode_and_position() {
        let id = EpisodeID(Uuid::from_u128(30));
        let target = test_target(id, EpisodeWatchInfo::Resume(522.0));
        for (actions, show_target_label) in [
            (series_actions(target.series_id, Some(&target)), true),
            (season_actions(target.season_id, Some(&target)), true),
            (episode_actions(&target), false),
        ] {
            let context =
                episode_action_context(&target, &actions, show_target_label);
            assert_eq!(context.media_id, MediaID::Episode(id));
            assert_eq!(
                context.label.as_deref(),
                show_target_label.then_some("S02E03 · The Relay")
            );
            assert!(context.status.is_none());
            assert_eq!(context.action_ids.len(), 3);
            assert!(
                !context
                    .action_ids
                    .iter()
                    .any(|id| id == "save-to-collection")
            );
            let resume = &actions[0];
            assert_eq!(resume.label, "Resume · 08:42");
            assert!(resume.subtitle.is_none());
            assert!(context.action_ids.contains(&resume.id));
            assert!(matches!(
                resume.on_press,
                Some(UiMessage::Playback(PlaybackMessage::PlayMediaWithIdAt(MediaID::Episode(actual), position)))
                    if actual == id && position == 522.0
            ));
            let start = actions
                .iter()
                .find(|a| a.label == "Play from beginning")
                .unwrap();
            assert!(start.subtitle.is_none());
            assert!(context.action_ids.contains(&start.id));
            assert!(matches!(
                start.on_press,
                Some(UiMessage::Playback(PlaybackMessage::PlayMediaWithIdFromStart(MediaID::Episode(actual))))
                    if actual == id
            ));
            assert!(!actions.iter().any(|a| matches!(
                a.on_press,
                Some(UiMessage::Playback(
                    PlaybackMessage::PlaySeriesNextEpisode(_)
                ))
            )));
        }
    }

    #[test]
    fn unavailable_invalid_or_completed_watch_state_never_invents_resume() {
        use ferrex_core::player_prelude::InProgressItem;
        let id = EpisodeID(Uuid::from_u128(30));
        let mut watch = UserWatchState {
            in_progress: Default::default(),
            completed: Default::default(),
        };
        assert_eq!(episode_watch_info(None, id), EpisodeWatchInfo::Unknown);
        assert_eq!(
            episode_watch_info(Some(&watch), id),
            EpisodeWatchInfo::NoSavedPosition
        );
        // D2: an unknown duration resumes at the recorded position. D9: a
        // position under the server's thresholds does not resume. D16: at or
        // past the known duration the episode counts as watched and restarts.
        for (position, duration, item_id, expected) in [
            (0.0, 1440.0, id.to_uuid(), EpisodeWatchInfo::Unknown),
            (522.0, 0.0, id.to_uuid(), EpisodeWatchInfo::Resume(522.0)),
            (10.0, 1440.0, id.to_uuid(), EpisodeWatchInfo::Unknown),
            (10.0, 0.0, id.to_uuid(), EpisodeWatchInfo::Unknown),
            (1440.0, 1440.0, id.to_uuid(), EpisodeWatchInfo::Completed),
            (1500.0, 1440.0, id.to_uuid(), EpisodeWatchInfo::Completed),
            (f32::NAN, 1440.0, id.to_uuid(), EpisodeWatchInfo::Unknown),
            (
                522.0,
                f32::INFINITY,
                id.to_uuid(),
                EpisodeWatchInfo::Resume(522.0),
            ),
            (
                522.0,
                1440.0,
                Uuid::from_u128(31),
                EpisodeWatchInfo::Unknown,
            ),
        ] {
            watch.in_progress.insert(
                id.to_uuid(),
                InProgressItem {
                    media_id: item_id,
                    position,
                    duration,
                    last_watched: 0,
                },
            );
            assert_eq!(episode_watch_info(Some(&watch), id), expected);
        }
        watch.in_progress.insert(
            id.to_uuid(),
            InProgressItem {
                media_id: id.to_uuid(),
                position: 522.0,
                duration: 1440.0,
                last_watched: 0,
            },
        );
        assert_eq!(
            episode_watch_info(Some(&watch), id),
            EpisodeWatchInfo::Resume(522.0)
        );
        watch.completed.insert(id.to_uuid());
        assert_eq!(
            episode_watch_info(Some(&watch), id),
            EpisodeWatchInfo::Completed
        );
        for status in [
            EpisodeWatchInfo::Unknown,
            EpisodeWatchInfo::NoSavedPosition,
            EpisodeWatchInfo::Completed,
        ] {
            let target = test_target(id, status);
            let actions = episode_actions(&target);
            let context = episode_action_context(&target, &actions, false);
            assert_eq!(context.media_id, MediaID::Episode(id));
            assert!(context.label.is_none());
            assert_eq!(context.action_ids.len(), 2);
            assert_eq!(
                context.status.as_deref(),
                Some(match status {
                    EpisodeWatchInfo::Unknown => "Saved position unavailable",
                    EpisodeWatchInfo::NoSavedPosition => "No saved position",
                    EpisodeWatchInfo::Completed => "Watched",
                    EpisodeWatchInfo::Resume(_) => unreachable!(),
                })
            );
            assert_eq!(actions[0].label, "Play from beginning");
            assert!(actions.iter().all(|action| action.subtitle.is_none()));
            assert!(!actions.iter().any(|a| a.label.starts_with("Resume")));
            assert!(matches!(
                actions[0].on_press,
                Some(UiMessage::Playback(PlaybackMessage::PlayMediaWithIdFromStart(MediaID::Episode(actual))))
                    if actual == id
            ));
        }
    }
}

fn verified_watch_item(
    state: &State,
    media: MediaID,
) -> Option<&personal::model::GlobalItem> {
    let p = &state.domains.ui.state.channels.personal;
    let authority = p.authority.as_ref()?;
    if !state.is_authenticated
        || !state.domains.auth.state.is_authenticated
        || p.watch_error.is_some()
        || p.manual_needs_refresh(media)
        || p.pending_manual(media).is_some()
        || authority.epoch != state.domains.ui.state.channels.epoch
        || authority.server != state.server_url
        || authority.api_identity
            != std::sync::Arc::as_ptr(&state.api_service) as *const () as usize
        || crate::common::messages::ContentTaskAuthority::capture(state)
            .is_none_or(|current| !current.is_current(state))
        || p.watch_context != Some(media)
        || state
            .content_access
            .as_ref()
            .is_none_or(|grant| grant.account_id != authority.account_id)
    {
        return None;
    }
    p.global.get(&media)
}
fn watch_menu_items(
    state: &State,
    media: MediaID,
) -> Vec<DetailActionMenuItem> {
    use personal::{Message, model::WritePhase};
    let p = &state.domains.ui.state.channels.personal;
    if p.watch_context != Some(media) || p.authority.is_none() {
        return vec![];
    }
    let item = |label, message| {
        DetailActionMenuItem::new(
            label,
            ChannelsMessage::Personal(message).into(),
        )
    };
    if let Some(pending) = p.pending_manual(media) {
        return if pending.phase == WritePhase::Pending {
            vec![]
        } else {
            vec![item(
                "Retry watch action",
                Message::RetryWrite(pending.command_id),
            )]
        };
    }
    let Some(global) = verified_watch_item(state, media) else {
        return vec![item("Reload watch record", Message::RefreshWatch(media))];
    };
    if p.watch_error.is_some() || p.manual_needs_refresh(media) {
        return vec![item("Reload watch record", Message::RefreshWatch(media))];
    }
    let Some(limits) = p.limits.as_ref().filter(|l| l.manual_watch) else {
        return vec![];
    };
    let mut items = vec![item(
        if global.watched {
            "Mark unwatched"
        } else {
            "Mark watched"
        },
        Message::Mark(media, !global.watched),
    )];
    if limits.undo && p.manual_receipt(media).is_some() {
        items.push(item("Undo last watch action", Message::Undo(media)))
    }
    items
}
