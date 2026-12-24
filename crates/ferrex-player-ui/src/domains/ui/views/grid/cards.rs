//! Unified media card system using macros for consistent UI components
//!
//! This module provides a macro-based approach to creating media cards for
//! movies, TV shows, seasons, and episodes with consistent styling, animations,
//! and loading states.

use crate::{
    domains::ui::{
        interaction_ui::InteractionMessage,
        messages::UiMessage,
        playback_ui::PlaybackMessage,
        shell_ui::UiShellMessage,
        views::{
            grid::macros::parse_hex_color, virtual_carousel::types::CarouselKey,
        },
        widgets::{image_for, image_for::ImageFor},
    },
    infra::{
        repository::MaybeYoked,
        shader_widgets::poster::{
            PosterFace, PosterInstanceKey, animation::AnimationBehavior,
        },
    },
    state::State,
};

use ferrex_core::player_prelude::{
    ImageSize, MediaID, MediaIDLike, MediaOps, MovieID, MovieLike, Priority,
    SeriesID, SeriesLike, WatchProgress,
};

use iced::{
    Element,
    widget::{container, mouse_area},
};

/// Layout-only caller adaptation. Poster rendering, hover/menu identity and
/// actions stay on the same production path. Adjacent title layouts may omit
/// duplicate captions without changing flip behavior.
#[derive(Debug, Clone, Copy)]
pub struct PosterCardLayout {
    pub geometry: crate::infra::constants::layout::calculations::ScaledLayout,
    pub caption: bool,
}

use rkyv::option::ArchivedOption;
use std::sync::Arc;
use uuid::Uuid;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn create_movie_card<'a>(
    movie_id: Uuid,
    hovered_media_id: &Option<PosterInstanceKey>,
    is_visible: bool,
    watch_progress: Option<WatchProgress>,
    carousel_key: Option<&CarouselKey>,
    state: &'a State,
) -> Element<'a, UiMessage> {
    let instance_key = PosterInstanceKey::new(movie_id, carousel_key.cloned());
    let is_hovered = hovered_media_id
        .as_ref()
        .map(|key| key == &instance_key)
        .unwrap_or(false);

    let content = movie_reference_card_with_state(
        state,
        MovieID(movie_id),
        is_hovered,
        is_visible,
        watch_progress,
        carousel_key,
    );
    crate::domains::ui::bulk_watch::selected_border(
        state,
        MediaID::Movie(MovieID(movie_id)),
        content,
    )
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn create_series_card<'a>(
    series_id: Uuid,
    hovered_media_id: &Option<PosterInstanceKey>,
    is_visible: bool,
    watch_progress: Option<WatchProgress>,
    carousel_key: Option<&CarouselKey>,
    state: &'a State,
) -> Element<'a, UiMessage> {
    let instance_key = PosterInstanceKey::new(series_id, carousel_key.cloned());
    let is_hovered = hovered_media_id
        .as_ref()
        .map(|key| key == &instance_key)
        .unwrap_or(false);

    let content = series_reference_card_with_state(
        state,
        SeriesID(series_id),
        is_hovered,
        is_visible,
        watch_progress,
        carousel_key,
    );
    crate::domains::ui::bulk_watch::selected_border(
        state,
        MediaID::Series(SeriesID(series_id)),
        content,
    )
}

fn poster_card_priority(
    is_hovered: bool,
    is_visible: bool,
    carousel_key: Option<&CarouselKey>,
) -> Priority {
    // Virtual carousels only instantiate the current render window. Treat those
    // poster cards as immediately visible so shader restores do not regress
    // carousel image demand while grid callers continue to pass explicit
    // visibility with no carousel key.
    if is_hovered || is_visible || carousel_key.is_some() {
        Priority::Visible
    } else {
        Priority::Preload
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn movie_reference_card_with_state<'a>(
    state: &'a State,
    movie_id: MovieID,
    is_hovered: bool,
    is_visible: bool,
    watch_progress: Option<WatchProgress>,
    carousel_key: Option<&CarouselKey>,
) -> Element<'a, UiMessage> {
    movie_reference_card_with_layout(
        state,
        movie_id,
        is_hovered,
        is_visible,
        watch_progress,
        carousel_key,
        PosterCardLayout {
            geometry: state.domains.ui.state.scaled_layout,
            caption: true,
        },
    )
}

pub fn movie_reference_card_with_layout<'a>(
    state: &'a State,
    movie_id: MovieID,
    is_hovered: bool,
    is_visible: bool,
    watch_progress: Option<WatchProgress>,
    carousel_key: Option<&CarouselKey>,
    layout: PosterCardLayout,
) -> Element<'a, UiMessage> {
    // Get scaled layout for dynamic poster dimensions
    let scaled_layout = &layout.geometry;
    let poster_quality = state.domains.settings.display.library_poster_quality;
    let poster_request_size = ImageSize::Poster(poster_quality);

    // Try from UI yoke cache first
    let uuid = movie_id.to_uuid();
    let yoke_arc: Arc<crate::infra::repository::MovieYoke> =
        match state.domains.ui.state.movie_yoke_cache.peek_ref(&uuid) {
            Some(arc) => arc.clone(),
            _ => {
                // Lazily fetch from repo and insert into cache
                match state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get_movie_yoke(&MediaID::Movie(movie_id))
                {
                    Ok(yoke) => {
                        let arc = Arc::new(yoke);
                        state
                            .domains
                            .ui
                            .state
                            .movie_yoke_cache
                            .insert(uuid, arc.clone());
                        arc
                    }
                    Err(e) => {
                        // If this UUID actually belongs to a Series, gracefully fall back
                        // to the series card builder to avoid a dangling placeholder and
                        // to ensure images/types flow correctly without panics.
                        if state
                            .domains
                            .ui
                            .state
                            .repo_accessor
                            .get_series_yoke(&MediaID::Series(SeriesID(uuid)))
                            .is_ok()
                        {
                            return series_reference_card_with_layout(
                                state,
                                SeriesID(uuid),
                                is_hovered,
                                is_visible,
                                watch_progress,
                                carousel_key,
                                layout,
                            );
                        }

                        log::warn!(
                            "Failed to fetch movie yoke for {}: {:?}",
                            uuid,
                            e
                        );
                        let instance_key =
                            PosterInstanceKey::new(uuid, carousel_key.cloned());
                        let mut placeholder_widget = image_for(
                            movie_id.to_uuid(),
                        )
                        .request_size(poster_request_size)
                        .display_size(
                            scaled_layout.poster_width,
                            scaled_layout.poster_height,
                        )
                        .radius(scaled_layout.corner_radius)
                        .animation_behavior(AnimationBehavior::default())
                        .placeholder(lucide_icons::Icon::Film)
                        .priority(poster_card_priority(
                            is_hovered,
                            is_visible,
                            carousel_key,
                        ))
                        .is_hovered(is_hovered)
                        .hover_scale_enabled(false)
                        .on_click(
                            UiShellMessage::ViewMovieDetails(movie_id).into(),
                        );
                        if let Some(key) = carousel_key {
                            placeholder_widget =
                                placeholder_widget.carousel_key(key.clone());
                        }
                        return poster_card(
                            state,
                            layout,
                            placeholder_widget,
                            instance_key,
                            UiShellMessage::ViewMovieDetails(movie_id).into(),
                            || ("Loading movie…".into(), String::new()),
                        );
                    }
                }
            }
        };
    let movie = yoke_arc.get();

    let media_id = movie.media_id();
    let movie_id = movie.id();
    //let release_data = movie.release_date();
    //let year = movie.release_year();
    let theme_color = movie.theme_color();
    let poster_iid = match &movie.details.primary_poster_iid {
        ArchivedOption::Some(iid) => Some(*iid),
        ArchivedOption::None => None,
    };

    // Determine priority based on visibility, hover, and carousel windowing.
    let priority = poster_card_priority(is_hovered, is_visible, carousel_key);

    // Create image with watch progress and scroll tier
    let mut img = image_for(media_id.to_uuid())
        .iid(poster_iid)
        .skip_request(poster_iid.is_none())
        .request_size(poster_request_size)
        .display_size(scaled_layout.poster_width, scaled_layout.poster_height)
        .radius(scaled_layout.corner_radius)
        .animation_behavior(AnimationBehavior::default())
        .placeholder(lucide_icons::Icon::Film)
        .priority(priority)
        .is_hovered(is_hovered)
        .hover_scale_enabled(false)
        .on_play(PlaybackMessage::PlayMediaWithId(media_id).into())
        .on_click(UiShellMessage::ViewMovieDetails(movie_id).into());

    // Add theme color if available
    if let Some(theme_color_str) = theme_color {
        // Try cached color first
        let uuid_key = movie_id.to_uuid();
        let cached = state
            .domains
            .ui
            .state
            .theme_color_cache
            .read()
            .get(&uuid_key)
            .cloned();
        let color_opt = if let Some(c) = cached {
            Some(c)
        } else if let Ok(color) = parse_hex_color(theme_color_str) {
            // Insert parsed color into cache
            state
                .domains
                .ui
                .state
                .theme_color_cache
                .write()
                .insert(uuid_key, color);
            Some(color)
        } else {
            None
        };
        if let Some(color) = color_opt {
            img = img.theme_color(color);
            img = img.progress_color(color);
        }
    }

    if let Some(progress) = watch_progress {
        img = img.progress(progress.as_percentage());
    }

    // Set carousel key for unique instance identification
    if let Some(key) = carousel_key {
        img = img.carousel_key(key.clone());
    }

    // Create instance key for menu state lookup
    let instance_key =
        PosterInstanceKey::new(movie_id.to_uuid(), carousel_key.cloned());
    img = menu_face(state, &instance_key, img);

    poster_card(
        state,
        layout,
        img,
        instance_key,
        UiShellMessage::ViewMovieDetails(movie_id).into(),
        || {
            (
                movie.title().to_string(),
                movie
                    .release_year()
                    .map_or_else(String::new, |year| year.to_string()),
            )
        },
    )
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn series_reference_card_with_state<'a>(
    state: &'a State,
    series_id: SeriesID,
    is_hovered: bool,
    is_visible: bool,
    _watch_status: Option<WatchProgress>, // Number of remaining episodes equal to integer from watch_status, individual episode watch progress can be passed with the decimal part
    carousel_key: Option<&CarouselKey>,
) -> Element<'a, UiMessage> {
    series_reference_card_with_layout(
        state,
        series_id,
        is_hovered,
        is_visible,
        _watch_status,
        carousel_key,
        PosterCardLayout {
            geometry: state.domains.ui.state.scaled_layout,
            caption: true,
        },
    )
}

pub fn series_reference_card_with_layout<'a>(
    state: &'a State,
    series_id: SeriesID,
    is_hovered: bool,
    is_visible: bool,
    _watch_status: Option<WatchProgress>, // Number of remaining episodes equal to integer from watch_status, individual episode watch progress can be passed with the decimal part
    carousel_key: Option<&CarouselKey>,
    layout: PosterCardLayout,
) -> Element<'a, UiMessage> {
    // Get scaled layout for dynamic poster dimensions
    let scaled_layout = &layout.geometry;
    let poster_quality = state.domains.settings.display.library_poster_quality;
    let poster_request_size = ImageSize::Poster(poster_quality);

    // Try from UI yoke cache first
    let uuid = series_id.to_uuid();
    let yoke_arc: Arc<crate::infra::repository::SeriesYoke> =
        match state.domains.ui.state.series_yoke_cache.peek_ref(&uuid) {
            Some(arc) => arc.clone(),
            _ => {
                // Lazily fetch from repo and insert into cache
                match state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get_series_yoke(&MediaID::Series(series_id))
                {
                    Ok(yoke) => {
                        let arc = Arc::new(yoke);
                        state
                            .domains
                            .ui
                            .state
                            .series_yoke_cache
                            .insert(uuid, arc.clone());
                        arc
                    }
                    Err(e) => {
                        // If this UUID actually belongs to a Movie, gracefully fall back
                        // to the movie card builder.
                        if state
                            .domains
                            .ui
                            .state
                            .repo_accessor
                            .get_movie_yoke(&MediaID::Movie(MovieID(uuid)))
                            .is_ok()
                        {
                            return movie_reference_card_with_layout(
                                state,
                                MovieID(uuid),
                                is_hovered,
                                is_visible,
                                _watch_status,
                                carousel_key,
                                layout,
                            );
                        }

                        log::warn!(
                            "Failed to fetch series yoke for {}: {:?}",
                            uuid,
                            e
                        );
                        // Fallback placeholder card preserving mouse handlers
                        let instance_key =
                            PosterInstanceKey::new(uuid, carousel_key.cloned());
                        let mut placeholder_widget = image_for(
                            series_id.to_uuid(),
                        )
                        .request_size(poster_request_size)
                        .display_size(
                            scaled_layout.poster_width,
                            scaled_layout.poster_height,
                        )
                        .radius(scaled_layout.corner_radius)
                        .animation_behavior(AnimationBehavior::default())
                        .placeholder(lucide_icons::Icon::Tv)
                        .priority(poster_card_priority(
                            is_hovered,
                            is_visible,
                            carousel_key,
                        ))
                        .is_hovered(is_hovered)
                        .hover_scale_enabled(false)
                        .on_click(UiShellMessage::ViewTvShow(series_id).into());
                        if let Some(key) = carousel_key {
                            placeholder_widget =
                                placeholder_widget.carousel_key(key.clone());
                        }
                        return poster_card(
                            state,
                            layout,
                            placeholder_widget,
                            instance_key,
                            UiShellMessage::ViewTvShow(series_id).into(),
                            || ("Loading series…".into(), String::new()),
                        );
                    }
                }
            }
        };
    let series = yoke_arc.get();

    let series_id = series.id();
    let theme_color = series.theme_color();
    let poster_iid = match &series.details.primary_poster_iid {
        ArchivedOption::Some(iid) => Some(*iid),
        ArchivedOption::None => None,
    };

    // Determine priority based on visibility, hover, and carousel windowing.
    let priority = poster_card_priority(is_hovered, is_visible, carousel_key);

    // Create image with scroll tier
    let mut img = image_for(series_id.to_uuid())
        .iid(poster_iid)
        .skip_request(poster_iid.is_none())
        .request_size(poster_request_size)
        .display_size(scaled_layout.poster_width, scaled_layout.poster_height)
        .radius(scaled_layout.corner_radius)
        .animation_behavior(AnimationBehavior::default())
        .placeholder(lucide_icons::Icon::Tv)
        .priority(priority)
        .is_hovered(is_hovered)
        .hover_scale_enabled(false)
        .on_play(PlaybackMessage::PlaySeriesNextEpisode(series_id).into())
        .on_click(UiShellMessage::ViewTvShow(series_id).into());

    // Add theme color if available
    if let Some(theme_color_str) = &theme_color {
        let uuid_key = series_id.to_uuid();
        let cached = state
            .domains
            .ui
            .state
            .theme_color_cache
            .read()
            .get(&uuid_key)
            .cloned();
        let color_opt = if let Some(c) = cached {
            Some(c)
        } else if let Ok(color) = parse_hex_color(theme_color_str) {
            state
                .domains
                .ui
                .state
                .theme_color_cache
                .write()
                .insert(uuid_key, color);
            Some(color)
        } else {
            None
        };
        if let Some(color) = color_opt {
            img = img.theme_color(color);
        }
    }

    // Set carousel key for unique instance identification
    if let Some(key) = carousel_key {
        img = img.carousel_key(key.clone());
    }

    // Create instance key for menu state lookup
    let instance_key =
        PosterInstanceKey::new(series_id.to_uuid(), carousel_key.cloned());
    img = menu_face(state, &instance_key, img);

    poster_card(
        state,
        layout,
        img,
        instance_key,
        UiShellMessage::ViewTvShow(series_id).into(),
        || {
            let meta = match (
                series.details.available_seasons.as_ref(),
                series.details.number_of_seasons.as_ref(),
            ) {
                (Some(available), Some(total)) if available != total => {
                    format!("{available} of {total} seasons")
                }
                (_, Some(total)) if total.to_native() == 1 => "1 season".into(),
                (_, Some(total)) if total.to_native() > 0 => {
                    format!("{total} seasons")
                }
                _ => "Series".into(),
            };
            (series.title().to_string(), meta)
        },
    )
}

/*
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn season_reference_card_with_state<'a, Season: MaybeYoked>(
    season: Season,
    is_hovered: bool,
    state: Option<&'a crate::state::State>,
    _watch_status: Option<WatchProgress>, // Number of remaining episodes equal to integer from watch_status, individual episode watch progress can be passed with the decimal part
)where
        Season::InnerRef: SeasonLike,
        <Season as MaybeYoked>::InnerRef: MediaOps<Id = SeasonID>{
    let season_id = season.id.as_uuid();

    // Extract season name from details if available
    let season_name = if let Some(details) = season.details.as_season() {
        if details.name.is_empty() {
            if season.season_number.value() == 0 {
                "Specials"
            } else {
                "Season"
            }
        } else {
            details.name.as_str()
        }
    } else if season.season_number.value() == 0 {
        "Specials"
    } else {
        "Season"
    };

    /*
       // Get episode count from state if available, otherwise show loading
       let episode_count = state
           .map(|s| {
               s.domains
                   .ui
                   .state
                   .repo_accessor
                   .get_season_episode_count(&season_id)
           })
           .unwrap_or(0);

       let subtitle = if episode_count > 0 {
           if season.season_number.value() == 0 {
               format!("{} episodes", episode_count)
           } else {
               format!(
                   "Season {} • {} episodes",
                   season.season_number.value(),
                   episode_count
               )
           }
       } else {
           // No episode count available yet
           if season.season_number.value() == 0 {
               "Specials".to_string()
           } else {
               format!("Season {}", season.season_number.value())
           }
       };
    */
    // Use the media_card! macro for consistent card creation
    let season_id = SeasonID(season.id().to_uuid());
    media_card! {
        type: Season,
        data: season,
        {
            id: MediaID::Season(season_id),
            title: season_name,
            //subtitle: &subtitle,
            subtitle: "Blank",
            image: {
                key: season_id.to_uuid(),
                type: poster,
                fallback: "📺",
            },
            size: Medium,
            on_click: UiShellMessage::ViewSeason(season_id, season_id).into(),
            on_play: UiShellMessage::ViewSeason(season_id, season_id).into(),
            hover_icon: lucide_icons::Icon::List,
            is_hovered: is_hovered,
        }
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
// NOTE: Removed stale episode card builder that used an outdated image_for API
*/

fn menu_face(
    state: &State,
    instance_key: &PosterInstanceKey,
    mut img: ImageFor,
) -> ImageFor {
    let (face, rotation_override) = if let Some(menu_state) =
        state.domains.ui.state.poster_menu_states.get(instance_key)
    {
        (menu_state.face_from_angle(), Some(menu_state.angle))
    } else if state.domains.ui.state.poster_menu_open.as_ref()
        == Some(instance_key)
    {
        (PosterFace::Back, Some(std::f32::consts::PI))
    } else {
        (PosterFace::Front, None)
    };
    img = img.face(face);
    if let Some(rot) = rotation_override {
        img = img.rotation_y(rot);
    }
    img
}

/// An indexed poster needs only the authorized card. Clicks and the menu
/// carry a qualified identity into the same preparation path as Wide cards.
pub(crate) fn summary_poster<'a>(
    state: &'a State,
    media: crate::domains::ui::views::library_surface::MediaKey,
    summary: ferrex_core::api::types::media_cards::MediaCardSummary,
    priority: Priority,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::{
        bulk_watch,
        library_ui::{
            LibraryUiMessage,
            browse_actions::{Action, Message},
        },
        views::tenfoot::browse,
    };
    let key = browse::poster_key(media);
    let (icon, metadata) = match media.media_id {
        MediaID::Movie(_) => (
            lucide_icons::Icon::Film,
            summary
                .year
                .map(|year| year.to_string())
                .unwrap_or_default(),
        ),
        MediaID::Series(_) => (
            lucide_icons::Icon::Tv,
            match (summary.available_seasons, summary.number_of_seasons) {
                (Some(available), Some(total)) if available != total => {
                    format!("{available} of {total} seasons")
                }
                (_, Some(1)) => "1 season".into(),
                (_, Some(total)) if total > 0 => format!("{total} seasons"),
                _ => "Series".into(),
            },
        ),
        _ => return iced::widget::text("Title unavailable").into(),
    };
    let ui = &state.domains.ui.state;
    let grid = ui.scaled_layout;
    let action = |kind| {
        UiMessage::from(LibraryUiMessage::BrowseAction(Message::Start(
            media, kind,
        )))
    };
    let mut image = image_for(key.media_id)
        .item_identity(
            key.item_identity.clone().expect("qualified Browse poster"),
        )
        .iid(summary.poster_iid)
        .browse_poster()
        .request_size(ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ))
        .display_size(grid.poster_width, grid.poster_height)
        .radius(grid.corner_radius)
        .animation_behavior(AnimationBehavior::default())
        .placeholder(icon)
        .priority(priority)
        .is_hovered(ui.hovered_media_id.as_ref() == Some(&key))
        .hover_scale_enabled(false)
        .on_play(action(Action::Play))
        .on_click(action(Action::Details));
    if let Some(color) = summary
        .theme_color
        .as_deref()
        .and_then(|v| parse_hex_color(v).ok())
    {
        image = image.theme_color(color).progress_color(color);
    }
    if matches!(media.media_id, MediaID::Movie(_))
        && let Some(progress) = state
            .domains
            .media
            .state
            .get_watch_state()
            .as_ref()
            .and_then(|watch| watch.get_watch_progress(&key.media_id))
    {
        image = image.progress(progress.as_percentage());
    }
    let content = poster_card(
        state,
        PosterCardLayout {
            geometry: grid,
            caption: true,
        },
        menu_face(state, &key, image),
        key,
        action(Action::Details),
        || (summary.title, metadata),
    );
    bulk_watch::selected_border(state, media.media_id, content)
}

/// The virtual grid owns a fixed stride. The native caption remains
/// actionable even while the poster image is still loading.
fn poster_card<'a>(
    state: &'a State,
    layout: PosterCardLayout,
    image: ImageFor,
    instance: PosterInstanceKey,
    open: UiMessage,
    copy: impl FnOnce() -> (String, String),
) -> Element<'a, UiMessage> {
    use crate::domains::ui::views::library_surface::card_text;
    let image_with_hover = |image: ImageFor| {
        mouse_area(image.artwork(!state.interface_mode.is_tenfoot()))
            .on_enter(InteractionMessage::MediaHovered(instance.clone()).into())
            .on_exit(
                InteractionMessage::MediaUnhovered(instance.clone()).into(),
            )
    };
    if !layout.caption {
        return image_with_hover(image).into();
    }
    let (title, metadata) = copy();
    if state.interface_mode.is_tenfoot() {
        return image_with_hover(image.title(title).meta(metadata)).into();
    }
    let menu =
        crate::domains::ui::menu::DesktopMenu::new(state, instance.clone());
    let image = image.desktop_menu(menu.selected);
    let grid = layout.geometry;
    let art = image_with_hover(
        image
            .tight_bounds()
            .with_animation_config(&state.runtime_config.animation_config())
            .reduce_motion(state.domains.settings.display.reduce_poster_motion),
    );
    // Movie and series IDs can coincide on an All grid. Indexed cards
    // already carry the library and typed media ID used for menu actions.
    let target =
        iced::widget::Id::from(match instance.item_identity.as_deref() {
            Some(id) => format!("poster-details-{id}"),
            None => format!(
                "poster-details-{}-{:?}",
                instance.media_id, instance.carousel_key
            ),
        });
    let caption_space = (card_text::CAPTION_HEIGHT + 8.) * grid.scale;
    let top = grid
        .v_animation_padding
        .min((grid.row_height - grid.poster_height - caption_space).max(0.));
    let label = card_text::caption(
        Some(card_text::cache(state)),
        title,
        metadata,
        grid.scale,
    );
    container(card_text::poster(
        art,
        label,
        grid.poster_width,
        grid.scale,
        Some((target, open, menu)),
    ))
    .padding(iced::Padding::ZERO.top(top))
    .center_x(grid.container_width)
    .height(grid.row_height)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poster_card_priority_keeps_carousel_window_visible() {
        let carousel_key = CarouselKey::LibraryMovies(Uuid::from_u128(7));

        assert_eq!(
            poster_card_priority(false, false, Some(&carousel_key)),
            Priority::Visible
        );
        assert_eq!(poster_card_priority(false, true, None), Priority::Visible);
        assert_eq!(poster_card_priority(true, false, None), Priority::Visible);
        assert_eq!(poster_card_priority(false, false, None), Priority::Preload);
    }
}
