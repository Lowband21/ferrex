use crate::{
    domains::{
        library::series::{self, SeriesStatus},
        media::selectors,
        ui::{
            background_ui::BackgroundMessage,
            channels::{ChannelsMessage, authoring::personal},
            messages::UiMessage,
            playback_ui::start::resume_policy,
            shell_ui::UiShellMessage,
            types::BackdropAspectMode,
            views::{
                detail::{
                    DetailAction, DetailActionMenuItem, DetailArtAspect,
                    DetailArtwork, DetailBackdropControl, DetailContentKind,
                    DetailEmptyState, DetailMetadataImportance,
                    DetailMetadataPill, DetailOverviewSection, DetailPageModel,
                    DetailRailCardVariant, DetailRailItem, DetailRailKind,
                    DetailRelationshipRail, DetailSection, DetailTone,
                    layout_for_state, model::DetailActionContext,
                    prioritize_metadata_items, registered_detail_rail_adapters,
                    view_detail_stage_with_registered_rails,
                },
                virtual_carousel::types::CarouselKey,
            },
        },
    },
    state::State,
};

use crate::domains::ui::views::detail::{model::DetailSeasonSelector, page};
use ferrex_core::player_prelude::{
    MediaIDLike, SeasonLike, SeriesDetailsLike, SeriesLike,
};
use ferrex_model::{
    EpisodeID, EpisodeReference, MediaID, SeasonID, SeasonReference, SeriesID,
};
use ferrex_presentation::Availability;
use ferrex_presentation::detail_page::{
    self, ActionRole, DetailEffect, DetailFacts, DetailKind, DetailPageView,
    EpisodeProgress, PlaybackFacts, SaveFacts, SectionKind,
};
use ferrex_presentation::play_intent::{self, ProgressFact, Readiness};
use ferrex_presentation::watch_bar::{BarControl, BarScope};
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
    let Some(model) = series_detail_model(state, series_id) else {
        return crate::domains::ui::views::detail::absent(
            state,
            Some(series::status(state, series_id)),
            "Series unavailable",
        );
    };
    view_adaptive_tv_detail(model, state)
}

fn series_detail_model(
    state: &State,
    series_id: SeriesID,
) -> Option<DetailPageModel> {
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
                log::debug!(
                    "[TV] Failed to fetch series yoke for {}: {:?}",
                    series_uuid,
                    error
                );
                return None;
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
    let (mut seasons, seasons_error) = match seasons_result {
        Ok(seasons) => (seasons, false),
        Err(error) => {
            log::debug!(
                "[TV] Failed to fetch seasons for series {}: {:?}",
                series_id,
                error
            );
            (Vec::new(), true)
        }
    };

    seasons.sort_by_key(|season| {
        detail_page::season_order(u32::from(season.season_number.value()))
    });
    let selected_season =
        crate::domains::ui::shell_ui::navigation::selected_season(
            state, series_id,
        );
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
    metadata.extend(page::source(state, MediaID::Series(series_id)));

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
    let mut input = TvActionInput::new(
        state,
        DetailKind::Series,
        next_episode.as_ref(),
        selectors::select_first_episode_for_series(state, series_id),
    );
    input.save = Some(MediaID::Series(series_id));
    // D11: the series' watch actions, through the server's series route.
    input.watch = page::series_watch(state, series_id);
    input.watch_target = Some(MediaID::Series(series_id));
    input.extras = vec![(
        BarControl::Follow,
        series_follow_action(
            &state.domains.ui.state.channels.personal,
            series_id,
        ),
    )];
    let (actions, context) = tv_actions(input);
    model.actions = actions;
    model.action_context = context;

    if let Some(overview) = series_details.overview() {
        model.sections.push(DetailSection::Overview(
            DetailOverviewSection::new(overview.to_string()),
        ));
    }

    if seasons_error {
        model
            .sections
            .push(missing_rail(state, series_id, "seasons"));
    } else if seasons.is_empty() {
        model.sections.push(empty_rail(
            "No seasons yet",
            "New seasons will appear here when they’re added to your library.",
        ));
    } else if let Some(selected) = seasons
        .iter()
        .find(|season| Some(season.id) == selected_season)
    {
        let season_id = selected.id;
        let entries = seasons
            .iter()
            .map(|season| {
                let mut label = season_title(season.season_number.value());
                if let Some(badge) = season_entry_badge(state, season.id) {
                    label.push_str(" · ");
                    label.push_str(&badge);
                }
                DetailAction::secondary(
                    format!("season-{}", season.id),
                    label,
                    UiShellMessage::ViewSeason(series_id, season.id).into(),
                )
            })
            .collect();
        let mut episodes = state
            .domains
            .ui
            .state
            .repo_accessor
            .get_season_episodes(&season_id)
            .unwrap_or_default();
        episodes.sort_by_key(|episode| episode.episode_number.value());
        let mut rail = episodes_relationship_rail(season_id, &episodes);
        decorate_episode_rail(state, &mut rail, &episodes);
        let first = episodes.first().map(|episode| episode.id);
        let target =
            selectors::select_next_episode_for_season(state, season_id)
                .or_else(|| {
                    episodes
                        .first()
                        .filter(|episode| episode.season_number.value() == 0)
                        .map(|episode| episode.id)
                })
                .and_then(|id| episode_playback_target(state, id))
                .filter(|target| target.season_id == season_id);
        let mut input = TvActionInput::new(
            state,
            DetailKind::Season,
            target.as_ref(),
            first,
        );
        input.watch = page::season_watch(state, season_id);
        input.watch_target = Some(MediaID::Season(season_id));
        let menu = season_menu(&input, selected, &model);
        model.season_selector = Some(DetailSeasonSelector {
            selected_season_id: season_id,
            entries,
            menu,
        });

        model
            .sections
            .insert(0, DetailSection::RelationshipRail(rail));
    }

    Some(model)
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
                log::debug!(
                    "[TV] Failed to fetch season yoke for {}: {:?}",
                    season_uuid,
                    error
                );
                return crate::domains::ui::views::detail::absent(
                    state,
                    Some(series::status(state, *series_id)),
                    "Season unavailable",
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
        Ok(episodes) => (episodes, false),
        Err(error) => {
            log::debug!(
                "[TV] Failed to fetch episodes for season {}: {:?}",
                season_id,
                error
            );
            (Vec::new(), true)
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
    let parents = detail_page::DetailParents {
        series: play_intent::MediaKey(series_id.to_uuid()),
        series_title: series_detail_subtitle(state, series_id),
        season: play_intent::MediaKey(season_uuid),
        season_number: u32::from(u16::from(season.details.season_number)),
        episode: None,
    };
    model.parent_links = detail_page::parent_actions(&parents)
        .into_iter()
        .take(1)
        .map(|action| {
            DetailAction::secondary(
                "parent-series",
                action.label.en,
                UiShellMessage::ViewTvShow(*series_id).into(),
            )
        })
        .collect();

    let mut input = TvActionInput::new(
        state,
        DetailKind::Season,
        next_episode.as_ref(),
        selectors::select_first_episode_for_season(state, *season_id),
    );
    input.watch = page::season_watch(state, *season_id);
    input.watch_target = Some(MediaID::Season(*season_id));
    let (actions, context) = tv_actions(input);
    model.actions = actions;
    model.action_context = context;

    if let Some(overview) = season.details.overview.as_ref() {
        model.sections.push(DetailSection::Overview(
            DetailOverviewSection::new(overview.to_string()),
        ));
    }

    if episodes_error {
        model
            .sections
            .push(missing_rail(state, *series_id, "episodes"));
    } else if episodes.is_empty() {
        model.sections.push(empty_rail(
            "No episodes yet",
            "New episodes will appear here when they’re added to your library.",
        ));
    } else {
        model.sections.push(DetailSection::RelationshipRail(
            episodes_relationship_rail(*season_id, &episodes),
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
                log::debug!(
                    "[TV] Failed to fetch episode yoke for {}: {:?}",
                    episode_uuid,
                    error
                );
                return crate::domains::ui::views::detail::absent(
                    state,
                    Some(series::status_of_episode(state, *episode_id)),
                    "Episode unavailable",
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

    let parent_series = SeriesID(episode.series_id.0);
    let parent_season = SeasonID(episode.season_id.0);
    let series_title = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_yoke(&MediaID::Series(parent_series))
        .ok()
        .map(|series| series.get().title.to_string())
        .unwrap_or_else(|| "Series".into());
    let (heading, subtitle) = if state.interface_mode.is_tenfoot() {
        (
            episode_title.clone(),
            format!("{series_title} · {episode_code}"),
        )
    } else {
        // The episode code already leads the metadata row on desktop.
        (episode_heading(&episode_title), series_title.clone())
    };
    let mut model = DetailPageModel::new(DetailContentKind::Episode, heading)
        .with_eyebrow("Episode Details")
        .with_subtitle(subtitle)
        .with_hero_art(DetailArtwork::still(
            episode_uuid,
            still_iid,
            format!("{episode_title} still"),
        ));
    model.metadata = metadata;
    let parents = detail_page::DetailParents {
        series: play_intent::MediaKey(parent_series.to_uuid()),
        series_title,
        season: play_intent::MediaKey(parent_season.to_uuid()),
        season_number: u32::from(u16::from(episode.details.season_number)),
        episode: Some(play_intent::MediaKey(episode_uuid)),
    };
    model.parent_links = detail_page::parent_actions(&parents)
        .into_iter()
        .enumerate()
        .map(|(index, action)| {
            DetailAction::secondary(
                format!("parent-{index}"),
                action.label.en,
                if index == 0 {
                    UiShellMessage::ViewTvShow(parent_series).into()
                } else {
                    UiShellMessage::ViewSeason(parent_series, parent_season)
                        .into()
                },
            )
        })
        .collect();
    let playback_target = EpisodePlaybackTarget {
        id: *episode_id,
        series_id: parent_series,
        season_id: parent_season,
        label: format!("{episode_code} · {episode_title}"),
    };
    let (actions, context) = tv_actions(TvActionInput::new(
        state,
        DetailKind::Episode,
        Some(&playback_target),
        None,
    ));
    model.actions = actions;
    let media = MediaID::Episode(*episode_id);
    crate::domains::ui::playback_ui::ordinary::cues::append_actions(
        state,
        media,
        &mut model.actions,
    );
    if let Some(item) =
        page::verified_watch_item(state, media).filter(|item| item.watched)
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
    model.metadata.extend(page::source(state, media));
    model.action_context = context;
    // The Watched pill already says so; the context keeps other notes.
    if let Some(context) = model.action_context.as_mut() {
        if context.status.as_deref() == Some("Watched") {
            context.status = None;
        }
    }

    if let Some(overview) = episode.details.overview.as_ref() {
        model.sections.push(DetailSection::Overview(
            DetailOverviewSection::new(overview.to_string()),
        ));
    }

    match state
        .domains
        .ui
        .state
        .repo_accessor
        .get_season_episodes(&parent_season)
    {
        Ok(episodes) if episodes.is_empty() => {
            model.sections.push(episode_siblings_empty_state());
        }
        Ok(episodes) => {
            let mut rail = episode_siblings_relationship_rail(
                parent_season,
                *episode_id,
                &episodes,
            );
            decorate_episode_rail(state, &mut rail, &episodes);
            model
                .sections
                .insert(0, DetailSection::RelationshipRail(rail));
        }
        Err(error) => {
            log::debug!(
                "[TV] Failed to fetch sibling episodes for episode {} in season {}: {:?}",
                episode_uuid,
                parent_season,
                error
            );
            model.sections.push(missing_rail(
                state,
                parent_series,
                "other episodes",
            ));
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
    model.show_watch_menu(state.domains.ui.state.navigation.watch_menu());
    if let Some(row) = crate::domains::ui::connections::credits::row(state) {
        row.attach(state, &mut model);
    }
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
        | DetailArtwork::Cover { .. }
        | DetailArtwork::None { .. } => DetailArtAspect::Poster,
    };

    layout_for_state(state, aspect)
}

fn season_entry_badge(state: &State, season: SeasonID) -> Option<String> {
    let episodes = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_season_episodes(&season)
        .unwrap_or_default();
    let mut watched = 0;
    let mut in_progress = 0;
    let policy = resume_policy(state);
    for episode in &episodes {
        let fact = page::progress(state, MediaID::Episode(episode.id));
        let completed = page::verified_watch_item(
            state,
            MediaID::Episode(episode.id),
        )
        .map_or_else(
            || {
                matches!(fact, play_intent::ProgressFact::Recorded { row }
                if play_intent::counts_as_watched(&row, &policy))
            },
            |item| item.watched,
        );
        watched += u32::from(completed);
        in_progress += u32::from(matches!(
            play_intent::start_choice(&fact, &policy),
            play_intent::StartChoice::Resume { .. }
        ));
    }
    ferrex_presentation::watch_actions::watch_badge(
        watched,
        episodes.len() as u32,
        in_progress,
    )
}

fn decorate_episode_rail(
    state: &State,
    rail: &mut DetailRelationshipRail,
    episodes: &[EpisodeReference],
) {
    let selected = ferrex_presentation::navigation::series_selection(
        &state.domains.ui.state.navigation.view().top,
    )
    .and_then(|selection| selection.episode)
    .or_else(|| {
        match state.domains.ui.state.navigation.view().top.surface {
            ferrex_presentation::navigation::Surface::Detail { item }
                if item.kind
                    == ferrex_presentation::navigation::ItemKind::Episode =>
            {
                Some(item.media)
            }
            _ => None,
        }
    });
    let policy = resume_policy(state);
    for (item, episode) in rail.items.iter_mut().zip(episodes) {
        let fact = page::progress(state, MediaID::Episode(episode.id));
        let (watched, progress, position) = match fact {
            play_intent::ProgressFact::Recorded { row } => (
                play_intent::counts_as_watched(&row, &policy),
                row.duration_ms
                    .filter(|d| *d > 0)
                    .map(|d| row.position_ms as f32 / d as f32),
                Some(row.position_ms),
            ),
            _ => (false, None, None),
        };
        let badge_watched =
            page::verified_watch_item(state, MediaID::Episode(episode.id))
                .map(|item| item.watched)
                .unwrap_or(watched);
        item.badge = ferrex_presentation::watch_actions::watch_badge(
            u32::from(badge_watched),
            1,
            u32::from(!watched && position.unwrap_or(0) > 0),
        );
        item.progress = progress;
        item.selected =
            selected == Some(play_intent::MediaKey(episode.id.to_uuid()));
        if crate::domains::ui::bulk_watch::is_selected(
            state,
            MediaID::Episode(episode.id),
        ) {
            item.selected = true;
            item.badge = Some(match item.badge.take() {
                Some(watch) => format!("Selected · {watch}"),
                None => "Selected".into(),
            });
        }
        item.on_play = Some((
            detail_page::episode_play_label(
                matches!(
                    play_intent::start_choice(&fact, &policy),
                    play_intent::StartChoice::Resume { .. }
                ),
                u32::from(episode.season_number.value()),
                u32::from(episode.episode_number.value()),
                position,
            ),
            crate::domains::ui::playback_ui::PlaybackMessage::PlayMediaWithId(
                MediaID::Episode(episode.id),
            )
            .into(),
        ));
    }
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
        activation_policy: page::rail_policy(SectionKind::Seasons),
        carousel_key: Some(key),
        title: "Seasons".to_string(),
        empty_message: Some("No seasons yet".into()),
        items: seasons
            .iter()
            .map(|season| {
                let title = season_title(season.season_number.value());
                DetailRailItem {
                    on_play: None,
                    badge: None,
                    progress: None,
                    selected: false,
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
        activation_policy: page::rail_policy(SectionKind::Episodes),
        carousel_key: Some(key),
        title: "Episodes".to_string(),
        empty_message: Some("No episodes yet".into()),
        items: episodes
            .iter()
            .map(|episode| {
                let title = episode_code(episode);
                DetailRailItem {
                    on_play: None,
                    badge: None,
                    progress: None,
                    selected: false,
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
        activation_policy: page::rail_policy(SectionKind::SiblingEpisodes),
        carousel_key: Some(key),
        title: "This Season".to_string(),
        empty_message: Some("No other episodes in this season".into()),
        items: episodes
            .iter()
            .map(|episode| {
                let title = episode_sibling_title(episode);
                DetailRailItem {
                    on_play: None,
                    badge: None,
                    progress: None,
                    selected: false,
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

fn episode_siblings_empty_state() -> DetailSection {
    DetailSection::Empty(DetailEmptyState {
        title: "No other episodes".into(),
        message:
            "Other episodes will appear here when they’re added to this season."
                .into(),
        icon: None,
    })
}

// Keep a short episode or part number with the preceding word when the
// heading wraps. Preserve the original title for navigation and playback.
fn episode_heading(title: &str) -> String {
    match title.rsplit_once(' ') {
        Some((prefix, number))
            if !prefix.is_empty()
                && (1..=3).contains(&number.len())
                && number.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            format!("{prefix}\u{a0}{number}")
        }
        _ => title.to_owned(),
    }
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

struct EpisodePlaybackTarget {
    id: EpisodeID,
    series_id: SeriesID,
    season_id: SeasonID,
    label: String,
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
    })
}

/// Standard Detail uses its existing secondary icon buttons. The both-mode
/// owner binds context; this leaf only projects the one canonical reducer.
pub(crate) fn series_follow_action(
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
        return DetailAction::disabled("series-follow", "Follow")
            .with_icon(Icon::Plus)
            .with_subtitle("Checking status…");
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
        return DetailAction::disabled("series-follow", "Follow")
            .with_icon(Icon::Plus)
            .with_subtitle("Checking status…");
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

/// What one standard TV detail's actions are built from.
struct TvActionInput<'a> {
    kind: DetailKind,
    /// The page's episode, or the series' or season's next episode.
    target: Option<&'a EpisodePlaybackTarget>,
    target_progress: ProgressFact,
    first: Option<EpisodeID>,
    progress: EpisodeProgress,
    readiness: Readiness,
    watch: Option<page::PersonalWatch>,
    /// The episode, season or series that watch actions act on.
    watch_target: Option<MediaID>,
    save: Option<MediaID>,
    /// The host's own controls in the bar.
    extras: Vec<(BarControl, DetailAction)>,
    /// The state whose frame on top owns the page's DetailPage controller;
    /// none in projection tests.
    state: Option<&'a State>,
}

impl<'a> TvActionInput<'a> {
    fn new(
        state: &'a State,
        kind: DetailKind,
        target: Option<&'a EpisodePlaybackTarget>,
        first: Option<EpisodeID>,
    ) -> Self {
        let target_media = target.map(|target| MediaID::Episode(target.id));
        Self {
            kind,
            target,
            target_progress: target_media
                .map_or(ProgressFact::Unread, |media| {
                    page::progress(state, media)
                }),
            first,
            // D12 waits for progress on a season; a series start does not.
            progress: if kind == DetailKind::Season {
                page::episode_progress(state)
            } else {
                EpisodeProgress::Ready
            },
            readiness: page::readiness(state),
            watch: (kind == DetailKind::Episode)
                .then_some(target_media)
                .flatten()
                .and_then(|media| page::personal_watch(state, media)),
            watch_target: (kind == DetailKind::Episode)
                .then_some(target_media)
                .flatten(),
            save: None,
            extras: Vec::new(),
            state: Some(state),
        }
    }
}

/// The page and selected season each have their own controller and targets.
fn tv_action_view(
    input: &TvActionInput<'_>,
    site: page::DetailSite,
) -> (DetailPageView, page::Targets, Option<page::Gate>) {
    let policy = input.state.map(resume_policy).unwrap_or_default();
    let target_media = input.target.map(|target| MediaID::Episode(target.id));
    let playback = match input.kind {
        DetailKind::Episode => PlaybackFacts::Item {
            progress: input.target_progress,
            playable: input.target.is_some(),
        },
        _ => {
            let next_is_first = input
                .target
                .is_some_and(|target| Some(target.id) == input.first);
            // D7 falls back to the first episode only when every episode
            // counts as watched.
            let completed = next_is_first
                && play_intent::episode_watch(&input.target_progress, &policy)
                    == play_intent::EpisodeWatch::Completed;
            PlaybackFacts::Episodes {
                next: input.target.map(|_| input.target_progress),
                next_is_first,
                has_first: input.first.is_some(),
                server_resume: false,
                completed,
                progress: input.progress.clone(),
            }
        }
    };
    let facts = DetailFacts {
        kind: input.kind,
        playback,
        watch: input.watch.as_ref().map(|watch| watch.facts),
        save: input.save.map(|_| SaveFacts {
            network_gated: false,
        }),
        readiness: input.readiness.clone(),
        policy,
        mpv: false,
        recovery: Vec::new(),
        sections: Vec::new(),
    };
    // The page's controller shows these facts; a press steps it (I2).
    let (mut view, gate) = match input.state {
        Some(state) => {
            let (view, gate) = page::shown(state, site, &facts);
            (view, Some(gate))
        }
        None => (detail_page::project(&facts), None),
    };
    let targets = page::Targets {
        item: target_media,
        next: target_media,
        first: input.first.map(MediaID::Episode),
        save: input.save,
        watch: input.watch_target,
        series: None,
    };
    // Play names its episode before the row is measured.
    if let (Some(state), Some(target)) = (input.state, input.target)
        && matches!(input.progress, EpisodeProgress::Ready)
        && let Some(play) = view
            .actions
            .first_mut()
            .filter(|action| action.role == detail_page::ActionRole::Primary)
        && let Ok(ferrex_model::Media::Episode(episode)) = state
            .domains
            .ui
            .state
            .repo_accessor
            .get(&MediaID::Episode(target.id))
    {
        let position =
            match play_intent::start_choice(&input.target_progress, &policy) {
                play_intent::StartChoice::Resume { position_ms } => {
                    Some(position_ms)
                }
                _ => None,
            };
        play.label.en = detail_page::episode_play_label(
            play.kind == detail_page::DetailActionKind::Resume,
            u32::from(episode.season_number.value()),
            u32::from(episode.episode_number.value()),
            position,
        );
    }
    (view, targets, gate)
}

/// The episode the series can already play, including its requested position.
fn primary_start(
    view: &DetailPageView,
    targets: &page::Targets,
) -> Option<(MediaID, play_intent::StartRequest)> {
    let primary = view.actions.iter().find(|action| {
        action.role == ActionRole::Primary
            && action.availability == Availability::Enabled
    })?;
    let DetailEffect::Play { subject, start, .. } = primary.effect else {
        return None;
    };
    Some((targets.subject(subject)?, start))
}

/// The selected season's choices in presentation order, with no nested More.
fn season_menu(
    input: &TvActionInput<'_>,
    season: &SeasonReference,
    series: &DetailPageModel,
) -> Option<DetailAction> {
    let (view, targets, gate) =
        tv_action_view(input, page::DetailSite::SeasonSelector(season.id));
    let promoted = series
        .action_context
        .as_ref()
        .and_then(|context| Some((context.media_id, context.start?)));
    let same_start =
        promoted.is_some() && promoted == primary_start(&view, &targets);
    let retry_visible =
        series.actions.iter().any(|a| a.id == page::RETRY_WATCH_ID);
    let items: Vec<_> = view
        .actions
        .iter()
        .filter_map(|action| {
            if (retry_visible
                && action.kind == detail_page::DetailActionKind::RetryWatch)
                || (same_start && action.role == ActionRole::Primary)
            {
                return None;
            }
            let label = action.label.en.clone();
            Some(match &action.availability {
                Availability::Enabled => {
                    let message = page::message(
                        action.effect,
                        &targets,
                        input.watch.as_ref(),
                    )?;
                    DetailActionMenuItem::new(
                        label,
                        page::gated(gate, action.kind, Some(message))?,
                    )
                }
                Availability::Disabled { reason } => {
                    DetailActionMenuItem::disabled(label, reason.en.clone())
                }
            })
        })
        .collect();
    (!items.is_empty()).then(|| {
        DetailAction::menu(
            format!("season-more-{}", season.id),
            season_title(season.season_number.value()),
            items,
        )
    })
}

/// Shared playback and watch actions for series, seasons and episodes.
fn tv_actions(
    input: TvActionInput<'_>,
) -> (Vec<DetailAction>, Option<DetailActionContext>) {
    let (view, targets, gate) =
        tv_action_view(&input, page::DetailSite::Episodes);
    let mut actions = page::standard_actions(
        &view,
        &targets,
        input.watch.as_ref(),
        &page::ActionRow {
            find: input.state.and_then(|state| {
                if matches!(
                    input.kind,
                    DetailKind::Series | DetailKind::Episode
                ) {
                    page::find_place(state, &view, &targets, gate)
                } else {
                    None
                }
            }),
            catch_up: input.state.and_then(|state| {
                if matches!(
                    input.kind,
                    DetailKind::Series | DetailKind::Episode
                ) {
                    page::catch_up(state, &view, &targets, gate)
                } else {
                    None
                }
            }),
            trailer: input
                .state
                .zip(input.save)
                .and_then(|(state, title)| page::trailer(state, title)),
            primary: match input.kind {
                DetailKind::Series => "play-next",
                DetailKind::Season => "play-season",
                _ => "play-episode",
            },
            more: "episode-more",
            scoped: input.kind == DetailKind::Series,
            room: input.state.map(|state| match input.kind {
                DetailKind::Episode => {
                    page::RowRoom::page(state, DetailArtAspect::Still)
                }
                _ => page::RowRoom::page(state, DetailArtAspect::Poster),
            }),
        },
        if input.kind == DetailKind::Episode {
            BarScope::Title
        } else {
            BarScope::Episodes
        },
        input.extras,
        gate,
    );
    if let Some(state) = input.state
        && let Some(id) = input.watch_target.or(input.save).or(targets.item)
    {
        crate::domains::ui::playback_ui::orders::detail_actions(
            state,
            id,
            &mut actions,
        );
    }
    let context = input.target.map(|target| DetailActionContext {
        media_id: MediaID::Episode(target.id),
        start: primary_start(&view, &targets)
            .filter(|(media, _)| *media == MediaID::Episode(target.id))
            .map(|(_, start)| start),
        label: (input.kind != DetailKind::Episode)
            .then(|| target.label.clone()),
        status: view.status.as_ref().map(|status| status.en.clone()),
    });
    (actions, context)
}

/// What a page shows in place of the seasons or episodes it does not have.
fn missing_rail(
    state: &State,
    series_id: SeriesID,
    what: &'static str,
) -> DetailSection {
    match series::status(state, series_id) {
        SeriesStatus::Loading | SeriesStatus::NotLoaded => {
            DetailSection::Empty(DetailEmptyState {
                title: format!("Loading {what}…"),
                message: "They appear here as soon as they arrive.".into(),
                icon: None,
            })
        }
        SeriesStatus::Loaded | SeriesStatus::Failed => empty_rail(
            format!("Couldn’t load {what}"),
            "Ferrex keeps trying while this page is open.",
        ),
    }
}

fn empty_rail(
    title: impl Into<String>,
    message: impl Into<String>,
) -> DetailSection {
    DetailSection::Empty(DetailEmptyState {
        title: title.into(),
        message: message.into(),
        icon: None,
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
    use crate::domains::ui::{
        playback_ui::PlaybackMessage, views::detail::DetailRailActivationPolicy,
    };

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
        let actions = page::recovery_actions();
        let ids: Vec<_> = actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["back", "home"]);
        assert_eq!(actions[0].label, "Back");
        assert!(matches!(
            actions[1].on_press,
            Some(UiMessage::Shell(UiShellMessage::NavigateHome))
        ));
    }

    fn test_target(id: EpisodeID) -> EpisodePlaybackTarget {
        EpisodePlaybackTarget {
            id,
            series_id: SeriesID(Uuid::from_u128(10)),
            season_id: SeasonID(Uuid::from_u128(20)),
            label: "S02E03 · The Relay".to_string(),
        }
    }

    fn recorded(position: f64, duration: f64, completed: bool) -> ProgressFact {
        ProgressFact::Recorded {
            row: ferrex_presentation::play_intent::ProgressRow::from_seconds(
                position, duration, completed, false,
            ),
        }
    }

    fn input<'a>(
        kind: DetailKind,
        target: &'a EpisodePlaybackTarget,
        progress: ProgressFact,
        first: Option<EpisodeID>,
    ) -> TvActionInput<'a> {
        TvActionInput {
            kind,
            target: Some(target),
            target_progress: progress,
            first,
            progress: EpisodeProgress::Ready,
            readiness: Readiness {
                network_actions: true,
                network_message: None,
                substrate: true,
            },
            watch: None,
            watch_target: None,
            save: None,
            extras: Vec::new(),
            state: None,
        }
    }

    fn playback(action: &DetailAction) -> Option<&PlaybackMessage> {
        match action.on_press.as_ref() {
            Some(UiMessage::Playback(message)) => Some(message),
            _ => None,
        }
    }

    fn activated(press: &Option<UiMessage>) -> &UiMessage {
        let Some(UiMessage::DetailActivate(tap)) = press else {
            panic!("expected a controller-gated press, got {press:?}")
        };
        tap.then()
    }

    #[tokio::test]
    async fn the_menu_follows_the_season_and_the_bar_keeps_its_start() {
        use crate::domains::ui::{
            bulk_watch, shell_ui::navigation, types::ViewState,
            views::tenfoot::detail::tests::story_details_with_seasons,
        };
        use ferrex_core::{
            domain::watch::BulkWatchScope,
            player_prelude::{InProgressItem, UserWatchState},
        };
        let (mut state, series_id, episodes) =
            story_details_with_seasons(&[1, 2, 0], 3).await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        state.window_size = iced::Size::new(1920., 1080.);
        let mut watch = UserWatchState::new();
        watch.completed.insert(episodes[0].0);
        watch.in_progress.insert(
            episodes[1].0,
            InProgressItem {
                ending_file_id: None,
                media_id: episodes[1].0,
                position: 624.,
                duration: 1_200.,
                last_watched: 1,
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
        let mut previous = None;
        for (first, title, play) in [
            (0, "Season 1", "Start season over"),
            (3, "Season 2", "Play S2 E1"),
            (6, "Specials", "Play S0 E1"),
        ] {
            let season_id = episode_playback_target(&state, episodes[first])
                .unwrap()
                .season_id;
            if first != 0 {
                drop(navigation::open(
                    &mut state,
                    ViewState::SeasonDetail {
                        series_id,
                        season_id,
                    },
                    None,
                ));
                assert!(
                    state.domains.ui.state.navigation.watch_menu().is_none()
                );
            }
            let model = series_detail_model(&state, series_id).unwrap();
            assert_eq!(model.actions[0].label, "Resume S1 E2 · 10:24");
            let series_watch = model
                .actions
                .iter()
                .find(|a| a.label == "Mark series watched")
                .unwrap_or_else(|| {
                    panic!("missing scoped series toggle: {:?}", model.actions)
                });
            assert!(matches!(
                activated(&series_watch.on_press),
                UiMessage::BulkWatch(bulk_watch::Message::Open(
                    BulkWatchScope::Series { id }, true
                )) if *id == series_id.0
            ));
            let menu = model.season_selector.unwrap().menu.unwrap();
            assert_eq!(menu.label, title);
            let items = &menu.menu_items;
            assert_eq!(
                items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
                [play, "Mark season watched", "Mark season unwatched"]
            );
            let UiMessage::Playback(start) = activated(&items[0].on_press)
            else {
                panic!("missing season playback");
            };
            let media = match start {
                PlaybackMessage::PlayMediaWithIdFromStart(id) if first == 0 => {
                    id
                }
                PlaybackMessage::PlayMediaWithId(id) if first != 0 => id,
                _ => panic!("unexpected start for {title}"),
            };
            assert_eq!(*media, MediaID::Episode(episodes[first]));
            for (item, watched) in [(&items[1], true), (&items[2], false)] {
                assert!(matches!(
                    activated(&item.on_press),
                    UiMessage::BulkWatch(bulk_watch::Message::Open(
                        BulkWatchScope::Season { id }, mark
                    )) if *id == season_id.0 && *mark == watched
                ));
            }
            // Season 2 and Specials even project the same controller facts.
            let action = Some(detail_page::DetailActionKind::MarkWatched);
            assert!(!page::pressed(&state, previous, action));
            previous = page::shown_gate(
                &state,
                page::DetailSite::SeasonSelector(season_id),
            );
            assert!(page::pressed(&state, previous, action));
            state.domains.ui.state.navigation.detail_menu = Some(menu.id);
        }
    }

    #[tokio::test]
    async fn one_season_retains_options_and_shares_the_watch_retry() {
        use crate::domains::ui::{
            playback_ui::ordinary, views::tenfoot::detail::tests::story_details,
        };
        let (mut state, series_id, _) = story_details().await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        state.domains.media.state.user_watch_state = None;
        state.domains.ui.state.watch_status_unavailable = false;
        let loading = series_detail_model(&state, series_id).unwrap();
        let menu = loading.season_selector.unwrap().menu.unwrap();
        assert_eq!(menu.menu_items.len(), 1);
        assert!(menu.menu_items[0].on_press.is_none());
        assert!(menu.menu_items[0].reason.is_some());
        state.domains.ui.state.watch_status_unavailable = true;
        let unavailable = series_detail_model(&state, series_id).unwrap();
        let retry = unavailable
            .actions
            .iter()
            .find(|a| a.id == page::RETRY_WATCH_ID)
            .unwrap();
        assert!(matches!(
            activated(&retry.on_press),
            UiMessage::Playback(PlaybackMessage::Ordinary(
                ordinary::Message::RefreshWatch
            ))
        ));
        let items = unavailable
            .season_selector
            .unwrap()
            .menu
            .unwrap()
            .menu_items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, detail_page::copy::PLAY_FROM_BEGINNING.1);
    }

    #[tokio::test]
    async fn season_options_stay_beside_the_tabs_and_dismiss_on_escape() {
        use crate::{
            domains::ui::{
                interaction_ui::{InteractionMessage, update_interaction_ui},
                views::tenfoot::detail::tests::story_details_with_seasons,
            },
            testing::stage::Stage,
        };
        use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
        use iced::{
            keyboard::{Modifiers, key::Named},
            widget::Id,
        };
        let (mut state, series_id, episodes) =
            story_details_with_seasons(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 0], 3)
                .await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        let mut watch = UserWatchState::new();
        watch.in_progress.insert(
            episodes[0].0,
            InProgressItem {
                ending_file_id: None,
                media_id: episodes[0].0,
                position: 624.,
                duration: 1200.,
                last_watched: 1,
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
        let season = episode_playback_target(&state, episodes[0])
            .unwrap()
            .season_id;
        let mut stage = Stage::new(1440., 900.);
        for width in [1440, 720] {
            state.window_size = iced::Size::new(width as f32, 900.);
            stage.reset(state.window_size);
            let view = |state: &State| view_series_detail(state, series_id);
            let capture = |stage: &mut Stage, state: &State, name: &str| {
                if let Some(dir) = std::env::var_os("FERREX_DETAIL_CAPTURE") {
                    let frame = stage.draw(view(state));
                    ::image::save_buffer_with_format(
                        std::path::PathBuf::from(dir)
                            .join(format!("series-{width}-{name}.png")),
                        &frame,
                        width,
                        900,
                        ::image::ColorType::Rgba8,
                        ::image::ImageFormat::Png,
                    )
                    .unwrap();
                }
            };
            stage.wait(view(&state), 16);
            capture(&mut stage, &state, "closed");
            let resume = stage
                .find(view(&state), Id::new("detail-action-play-next"))
                .unwrap();
            for control in [
                "detail-action-play-next-markwatched",
                "detail-menu-episode-more",
            ] {
                let button =
                    stage.find(view(&state), Id::new(control)).unwrap_or_else(
                        || panic!("missing {control} at {width}px"),
                    );
                assert!((button.center().y - resume.center().y).abs() < 1.);
            }
            let tab = stage
                .find(view(&state), Id::from(format!("detail-season-{season}")))
                .unwrap();
            let dots = stage
                .find(
                    view(&state),
                    Id::from(format!("detail-menu-season-more-{season}")),
                )
                .unwrap();
            assert!(
                resume.y < tab.y
                    && tab.x < dots.x
                    && dots.x + dots.width <= width as f32
            );
            assert!((tab.center().y - dots.center().y).abs() < 4.);
            let point = dots.center();
            stage.point(view(&state), point.x, point.y);
            stage.press(view(&state));
            for message in stage.release(view(&state)) {
                if let UiMessage::Interaction(message) = message {
                    drop(update_interaction_ui(&mut state, message));
                }
            }
            assert!(state.domains.ui.state.navigation.watch_menu().is_some());
            stage.wait(view(&state), 250);
            capture(&mut stage, &state, "open");
            let said =
                stage.key(view(&state), Named::Escape, Modifiers::empty());
            assert!(
                said.iter().any(|m| matches!(
                    m,
                    UiMessage::Interaction(InteractionMessage::DetailMenu(
                        None
                    ))
                )),
                "{said:?}"
            );
            for message in said {
                if let UiMessage::Interaction(message) = message {
                    drop(update_interaction_ui(&mut state, message));
                }
            }
        }
    }

    #[tokio::test]
    async fn desktop_catch_up_targets_the_same_series_or_episode_as_play() {
        use crate::domains::ui::{
            shell_ui::navigation, types::ViewState,
            views::tenfoot::detail::tests::story_details,
        };
        use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
        let (mut state, series_id, episodes) = story_details().await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        let episode_id = episodes[1];
        let target = episode_playback_target(&state, episode_id).unwrap();
        let mut watch = UserWatchState::new();
        watch.completed.insert(episodes[0].0);
        for kind in [DetailKind::Series, DetailKind::Episode] {
            // The fixture already visited this series. Reopening the
            // same frame after overwriting the view with Library would
            // leave the visual route and the controller out of sync.
            let first = match kind {
                DetailKind::Series => {
                    assert!(matches!(state.domains.ui.state.view,
                        ViewState::SeriesDetail { series_id: shown } if shown == series_id));
                    Some(episodes[0])
                }
                DetailKind::Episode => {
                    drop(navigation::open(
                        &mut state,
                        ViewState::EpisodeDetail { episode_id },
                        None,
                    ));
                    assert!(matches!(state.domains.ui.state.view,
                        ViewState::EpisodeDetail { episode_id: shown } if shown == episode_id));
                    None
                }
                _ => unreachable!(),
            };
            for position in [0.0, 361.25] {
                watch.in_progress.remove(&episode_id.0);
                if position > 0.0 {
                    watch.in_progress.insert(
                        episode_id.0,
                        InProgressItem {
                            ending_file_id: None,
                            media_id: episode_id.0,
                            position,
                            duration: 1_200.0,
                            last_watched: 1,
                        },
                    );
                }
                state.domains.media.state.user_watch_state =
                    Some(watch.clone());
                if kind == DetailKind::Series {
                    assert_eq!(
                        selectors::select_next_episode_for_series(
                            &state, series_id
                        ),
                        Some(episode_id)
                    );
                }
                let (actions, context) = tv_actions(TvActionInput::new(
                    &state,
                    kind,
                    Some(&target),
                    first,
                ));
                assert_eq!(
                    context.unwrap().media_id,
                    MediaID::Episode(episode_id)
                );
                assert_eq!(
                    actions.get(1).map(|a| a.label.as_str()),
                    Some("Catch me up"),
                    "{kind:?} at {position} drew {:?}",
                    actions.iter().map(|a| &a.label).collect::<Vec<_>>()
                );
                assert_eq!(
                    actions.iter().filter(|a| a.id == "catch-up").count(),
                    1
                );
                let Some(UiMessage::DetailActivate(tap)) = &actions[1].on_press
                else {
                    panic!("missing controller gate")
                };
                let UiMessage::Playback(PlaybackMessage::CatchUp(request)) =
                    tap.then()
                else {
                    panic!("missing catch-up intent")
                };
                assert!(matches!(
                    request.activation(&state),
                    Some(PlaybackMessage::PlayMediaWithIdAt(
                        MediaID::Episode(id), start
                    )) if id == episode_id && start == position
                ));
            }
        }
    }

    /// A trailer is the series', so its episodes do not repeat it.
    #[tokio::test]
    async fn only_the_page_of_a_series_offers_its_trailer() {
        use crate::domains::ui::{
            playback_ui::trailers::tests::known,
            views::tenfoot::detail::tests::story_details,
        };
        let (mut state, series_id, episodes) = story_details().await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        let offers = |page: Element<'static, UiMessage>| {
            iced_test::Simulator::new(page).find("Trailer").is_ok()
        };
        assert!(!offers(view_series_detail(&state, series_id)));
        known(&mut state, 1);
        assert!(offers(view_series_detail(&state, series_id)));
        assert!(!offers(view_episode_detail(&state, &episodes[0])));
    }

    #[test]
    fn series_has_one_start_for_the_next_episode() {
        let episode_id = EpisodeID(Uuid::from_u128(2));
        let target = test_target(episode_id);
        let (actions, _) = tv_actions(input(
            DetailKind::Series,
            &target,
            ProgressFact::Absent,
            None,
        ));
        let starts: Vec<_> = actions
            .iter()
            .filter(|action| playback(action).is_some())
            .collect();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].id, "play-next");
        assert!(matches!(
            playback(starts[0]),
            Some(PlaybackMessage::PlayMediaWithId(MediaID::Episode(actual)))
                if *actual == episode_id
        ));
    }

    #[test]
    fn episode_rail_opens_the_selected_episode_without_playback() {
        let id = EpisodeID(Uuid::from_u128(30));
        let target = test_target(id);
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

    /// D10: every standard TV Resume binds the displayed episode and
    /// position, and Start over restarts the page's scope.
    #[test]
    fn all_tv_resume_controls_bind_the_displayed_episode_and_position() {
        let id = EpisodeID(Uuid::from_u128(30));
        let first = EpisodeID(Uuid::from_u128(29));
        let target = test_target(id);
        for (kind, start_over) in [
            (DetailKind::Series, first),
            (DetailKind::Season, first),
            (DetailKind::Episode, id),
        ] {
            let scope_first = (kind != DetailKind::Episode).then_some(first);
            let (actions, context) = tv_actions(input(
                kind,
                &target,
                recorded(522.0, 1440.0, false),
                scope_first,
            ));
            let context = context.unwrap();
            assert_eq!(context.media_id, MediaID::Episode(id));
            assert_eq!(
                context.label.as_deref(),
                (kind != DetailKind::Episode).then_some("S02E03 · The Relay")
            );
            assert!(context.status.is_none());
            let resume = &actions[0];
            assert_eq!(resume.label, "Resume · 08:42");
            assert!(matches!(
                playback(resume),
                Some(PlaybackMessage::PlayMediaWithIdAt(MediaID::Episode(actual), position))
                    if *actual == id && *position == 522.0
            ));
            // Beside Resume on an episode. A series' or season's own goes
            // back to its first episode, so it says so behind the menu.
            let over = actions
                .iter()
                .find(|a| a.label == "Start over")
                .and_then(|a| a.on_press.as_ref());
            let behind = actions
                .iter()
                .flat_map(|a| &a.menu_items)
                .find(|item| item.label.starts_with("Start s"))
                .and_then(|item| item.on_press.as_ref());
            assert_eq!(over.is_some(), kind == DetailKind::Episode);
            assert_eq!(behind.is_some(), kind != DetailKind::Episode);
            assert!(matches!(
                over.or(behind),
                Some(UiMessage::Playback(PlaybackMessage::PlayMediaWithIdFromStart(MediaID::Episode(actual))))
                    if *actual == start_over
            ));
            assert!(!actions.iter().any(|a| matches!(
                playback(a),
                Some(PlaybackMessage::PlaySeriesNextEpisode(_))
            )));
        }
    }

    /// D10 labels, the status note and D12's season gate on the standard TV
    /// detail; no start is invented from unusable progress.
    #[test]
    fn standard_tv_starts_follow_the_shared_rules() {
        let id = EpisodeID(Uuid::from_u128(30));
        let target = test_target(id);
        for (progress, label, status) in [
            (ProgressFact::Absent, "Play", Some("No saved position")),
            (
                ProgressFact::Unread,
                "Play",
                Some("Saved position unavailable"),
            ),
            (
                recorded(10.0, 1440.0, false),
                "Play",
                Some("Saved position unavailable"),
            ),
            (
                recorded(1440.0, 1440.0, false),
                "Play again",
                Some("Watched"),
            ),
            (recorded(0.0, 0.0, true), "Play again", Some("Watched")),
        ] {
            let (actions, context) =
                tv_actions(input(DetailKind::Episode, &target, progress, None));
            assert_eq!(actions[0].label, label, "{progress:?}");
            assert_eq!(context.unwrap().status.as_deref(), status);
            assert!(!actions.iter().any(|a| a.label.starts_with("Resume")));
        }

        let first = EpisodeID(Uuid::from_u128(1));
        let mut series = input(
            DetailKind::Series,
            &target,
            ProgressFact::Absent,
            Some(first),
        );
        series.progress = EpisodeProgress::Ready;
        assert_eq!(tv_actions(series).0[0].label, "Play next");

        let mut season = input(
            DetailKind::Season,
            &target,
            ProgressFact::Unread,
            Some(first),
        );
        season.progress = EpisodeProgress::Loading;
        let (actions, _) = tv_actions(season);
        assert_eq!(actions[0].label, "Checking watch progress…");
        assert!(actions[0].on_press.is_none());
        assert_eq!(
            actions[0].subtitle.as_deref(),
            Some("Season progress has not been confirmed yet.")
        );

        let mut season = input(
            DetailKind::Season,
            &target,
            ProgressFact::Unread,
            Some(first),
        );
        season.progress = EpisodeProgress::Unavailable { message: None };
        let (actions, context) = tv_actions(season);
        assert_eq!(actions[0].label, "Play from beginning");
        assert!(matches!(
            playback(&actions[0]),
            Some(PlaybackMessage::PlayMediaWithIdFromStart(MediaID::Episode(actual)))
                if *actual == first
        ));
        let retry = actions.iter().find(|a| a.id == "retry-watch").unwrap();
        assert!(matches!(
            playback(retry),
            Some(PlaybackMessage::Ordinary(crate::domains::ui::playback_ui::ordinary::Message::RefreshWatch))
        ));
        assert_eq!(
            context.unwrap().status.as_deref(),
            Some("Saved position unavailable")
        );

        let mut offline = input(
            DetailKind::Episode,
            &target,
            recorded(522.0, 1440.0, false),
            None,
        );
        offline.readiness.network_actions = false;
        let (actions, _) = tv_actions(offline);
        assert!(actions[0].on_press.is_none());
        assert_eq!(
            actions[0].subtitle.as_deref(),
            Some("Reconnect before starting playback.")
        );
    }
}
