//! Unified media card system using macros for consistent UI components
//!
//! This module provides a macro-based approach to creating media cards for
//! movies, TV shows, seasons, and episodes with consistent styling, animations,
//! and loading states.

use crate::{
    domains::ui::{
        bulk_watch::is_selected,
        interaction_ui::InteractionMessage,
        messages::UiMessage,
        playback_ui::PlaybackMessage,
        shell_ui::UiShellMessage,
        views::{
            grid::macros::parse_hex_color, virtual_carousel::types::CarouselKey,
        },
        widgets::{image_for::ImageFor, keyboard_action::Ring},
    },
    infra::shader_widgets::poster::{
        PosterInstanceKey, PosterOwner, animation::AnimationBehavior,
    },
    state::State,
};
use ferrex_player_repository::MaybeYoked;

use ferrex_core::player_prelude::{
    ImageSize, MediaID, MediaIDLike, MediaOps, MovieID, MovieLike, Priority,
    SeriesID, SeriesLike, WatchProgress,
};

use ferrex_player_kit::framed;
use iced::{
    Element,
    widget::{container, mouse_area},
};

/// What callers adapt. Poster rendering, hover/menu identity and actions stay
/// on the same production path. Adjacent title layouts may omit duplicate
/// captions without changing flip behavior.
#[derive(Debug, Clone, Copy)]
pub struct PosterCardLayout {
    pub geometry: crate::infra::constants::layout::calculations::ScaledLayout,
    pub caption: bool,
    /// Whether it is one of the titles that are chosen together. In a grid
    /// its cover has a frame then.
    pub chosen: bool,
}

use rkyv::option::ArchivedOption;
use std::sync::Arc;
use uuid::Uuid;

/// The card, its loading state and the hover target use one identity.
fn reference_key(
    media: Uuid,
    carousel: Option<&CarouselKey>,
) -> PosterInstanceKey {
    match carousel {
        Some(key) => PosterInstanceKey::new(media, Some(key.clone())),
        None => PosterInstanceKey::library_grid(media),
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
pub fn create_movie_card<'a>(
    movie_id: Uuid,
    hovered_media_id: &Option<PosterInstanceKey>,
    is_visible: bool,
    watch_progress: Option<WatchProgress>,
    carousel_key: Option<&CarouselKey>,
    state: &'a State,
) -> Element<'a, UiMessage> {
    let instance_key = reference_key(movie_id, carousel_key);
    let is_hovered = hovered_media_id
        .as_ref()
        .map(|key| key == &instance_key)
        .unwrap_or(false);

    let movie_id = MovieID(movie_id);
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
            chosen: is_selected(state, MediaID::Movie(movie_id)),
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
pub fn create_series_card<'a>(
    series_id: Uuid,
    hovered_media_id: &Option<PosterInstanceKey>,
    is_visible: bool,
    watch_progress: Option<WatchProgress>,
    carousel_key: Option<&CarouselKey>,
    state: &'a State,
) -> Element<'a, UiMessage> {
    let instance_key = reference_key(series_id, carousel_key);
    let is_hovered = hovered_media_id
        .as_ref()
        .map(|key| key == &instance_key)
        .unwrap_or(false);

    let series_id = SeriesID(series_id);
    series_reference_card_with_layout(
        state,
        series_id,
        is_hovered,
        is_visible,
        watch_progress,
        carousel_key,
        PosterCardLayout {
            geometry: state.domains.ui.state.scaled_layout,
            caption: true,
            chosen: is_selected(state, MediaID::Series(series_id)),
        },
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
            chosen: false,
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
    let yoke_arc: Arc<ferrex_player_repository::MovieYoke> =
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
                        let placeholder_widget = ImageFor::for_instance(
                            reference_key(movie_id.to_uuid(), carousel_key),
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
                        return poster_card(
                            state,
                            None,
                            layout,
                            placeholder_widget,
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
    let mut img =
        ImageFor::for_instance(reference_key(media_id.to_uuid(), carousel_key))
            .iid(poster_iid)
            .skip_request(poster_iid.is_none())
            .request_size(poster_request_size)
            .display_size(
                scaled_layout.poster_width,
                scaled_layout.poster_height,
            )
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

    poster_card(
        state,
        None,
        layout,
        img,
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
    let yoke_arc: Arc<ferrex_player_repository::SeriesYoke> =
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
                        let placeholder_widget = ImageFor::for_instance(
                            reference_key(series_id.to_uuid(), carousel_key),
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
                        return poster_card(
                            state,
                            None,
                            layout,
                            placeholder_widget,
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
    let mut img = ImageFor::for_instance(reference_key(
        series_id.to_uuid(),
        carousel_key,
    ))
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

    poster_card(
        state,
        None,
        layout,
        img,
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

/// An indexed poster needs only the authorized card. Clicks and the menu
/// carry a qualified identity into the same preparation path as Wide cards.
pub(crate) fn summary_poster<'a>(
    state: &'a State,
    media: crate::domains::ui::views::library_surface::MediaKey,
    summary: ferrex_core::api::types::media_cards::MediaCardSummary,
    caption: String,
    priority: Priority,
    sweep: Option<super::super::library_surface::cursor::Sweep>,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::library_ui::{
        LibraryUiMessage,
        browse_actions::{Action, Message, poster_key},
    };
    let action = |kind| {
        UiMessage::from(LibraryUiMessage::BrowseAction(Message::Start(
            media, kind,
        )))
    };
    bound_summary_poster(
        state,
        media.media_id,
        summary,
        priority,
        sweep,
        SummaryActions {
            instance: poster_key(media),
            play: action(Action::Play),
            details: action(Action::Details),
            selected: is_selected(state, media.media_id),
            subtitle: Some(caption),
        },
    )
}

/// Browse and Collections draw the same poster. The owner supplies the
/// identity and actions so a repeated title can return to the right card.
pub(crate) struct SummaryActions {
    pub instance: PosterInstanceKey,
    pub play: UiMessage,
    pub details: UiMessage,
    pub selected: bool,
    pub subtitle: Option<String>,
}

pub(crate) fn bound_summary_poster<'a>(
    state: &'a State,
    media: MediaID,
    summary: ferrex_core::api::types::media_cards::MediaCardSummary,
    priority: Priority,
    sweep: Option<super::super::library_surface::cursor::Sweep>,
    actions: SummaryActions,
) -> Element<'a, UiMessage> {
    let key = actions.instance;
    let icon = match media {
        MediaID::Movie(_) => lucide_icons::Icon::Film,
        MediaID::Series(_) => lucide_icons::Icon::Tv,
        _ => return iced::widget::text("Title unavailable").into(),
    };
    let metadata = actions.subtitle.unwrap_or_else(|| {
        if matches!(media, MediaID::Movie(_)) {
            summary
                .year
                .map(|year| year.to_string())
                .unwrap_or_default()
        } else {
            match (summary.available_seasons, summary.number_of_seasons) {
                (Some(available), Some(total)) if available != total => {
                    format!("{available} of {total} seasons")
                }
                (_, Some(1)) => "1 season".into(),
                (_, Some(total)) if total > 0 => format!("{total} seasons"),
                _ => "Series".into(),
            }
        }
    });
    let ui = &state.domains.ui.state;
    let grid = ui.scaled_layout;
    let mut image = ImageFor::for_instance(key.clone())
        .iid(summary.poster_iid)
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
        .on_play(actions.play)
        .on_click(actions.details.clone());
    // Only Browse supplies a replaceable poster window to the image service.
    if key.owner == PosterOwner::Browse {
        image = image.browse_poster();
    }
    if let Some(color) = summary
        .theme_color
        .as_deref()
        .and_then(|v| parse_hex_color(v).ok())
    {
        image = image.theme_color(color).progress_color(color);
    }
    if matches!(media, MediaID::Movie(_))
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
    poster_card(
        state,
        sweep,
        PosterCardLayout {
            geometry: grid,
            caption: true,
            chosen: actions.selected,
        },
        image,
        actions.details,
        || (summary.title, metadata),
    )
}

/// The virtual grid owns a fixed stride. The native caption remains
/// actionable even while the poster image is still loading.
pub(in crate::domains::ui) fn poster_card<'a>(
    state: &'a State,
    sweep: Option<super::super::library_surface::cursor::Sweep>,
    layout: PosterCardLayout,
    image: ImageFor,
    open: UiMessage,
    copy: impl FnOnce() -> (String, String),
) -> Element<'a, UiMessage> {
    use crate::domains::ui::views::library_surface::card_text;
    let instance = image.instance().clone();
    let image_with_hover = |image: ImageFor| {
        mouse_area(image.artwork(!state.interface_mode.is_tenfoot()))
            .on_enter(InteractionMessage::MediaHovered(instance.clone()).into())
            .on_exit(
                InteractionMessage::MediaUnhovered(instance.clone()).into(),
            )
    };
    if !layout.caption {
        return image_with_hover(image.pointer_menu(state)).into();
    }
    let (title, metadata) = copy();
    if state.interface_mode.is_tenfoot() {
        return image_with_hover(
            image.pointer_menu(state).title(title).meta(metadata),
        )
        .into();
    }
    let (image, menu) = image.desktop_poster(state);
    let grid = layout.geometry;
    let art = image_with_hover(
        image
            .tight_bounds()
            .with_animation_config(&state.runtime_config.animation_config())
            .reduce_motion(state.domains.settings.display.reduce_poster_motion),
    );
    let kit = &state.domains.ui.state.size_provider.kit();
    let art = super::super::library_surface::cursor::artwork(
        art.into(),
        sweep,
        grid.corner_radius,
    );
    let art = framed(kit, layout.chosen, grid.corner_radius, art);
    // Movie and series IDs can coincide on an All grid. Indexed cards
    // already carry the library and typed media ID used for menu actions.
    let target =
        iced::widget::Id::from(match instance.item_identity.as_deref() {
            Some(id) if instance.owner == PosterOwner::Collection => {
                format!("collection-focus-{id}")
            }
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
        if instance.owner == PosterOwner::Catalog
            && grid.corner_radius
                >= grid.poster_width.min(grid.poster_height) * 0.5
        {
            card_text::Treatment::PersonRole
        } else if instance.owner == PosterOwner::Browse {
            card_text::Treatment::Facts
        } else {
            card_text::Treatment::Label
        },
    );
    let ring = Ring::Around {
        corner: ferrex_player_kit::picture::corner(iced::Size::new(
            grid.poster_width,
            grid.poster_height,
        )),
    };
    container(card_text::poster(
        art,
        label,
        grid.poster_width,
        grid.scale,
        Some((target, open, menu, ring)),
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
