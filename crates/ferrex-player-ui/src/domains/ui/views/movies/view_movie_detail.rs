use crate::{
    domains::ui::{
        background_ui::BackgroundMessage,
        channels::{ChannelsMessage, authoring::personal},
        collection_save::CollectionSaveMessage,
        messages::UiMessage,
        playback_ui::PlaybackMessage,
        theme,
        views::{
            detail::{
                DetailAction, DetailActionMenuItem, DetailArtwork,
                DetailBackdropControl, DetailCastMember, DetailCastSection,
                DetailContentKind, DetailFact, DetailFactPanel,
                DetailLayoutPlan, DetailMetadataImportance, DetailMetadataPill,
                DetailOverviewSection, DetailPageModel, DetailSection,
                DetailTechnicalItem, DetailTechnicalSection, DetailTone,
                prioritize_metadata_items, registered_detail_rail_adapters,
                solve_detail_layout_from_runtime,
                view_detail_stage_with_registered_rails,
            },
            grid::macros::parse_hex_color,
            virtual_carousel::{CarouselKey, DetailCarouselOwnerKind},
        },
    },
    infra::{
        constants::layout::header,
        shader_widgets::poster::{
            PosterFace, PosterInstanceKey, animation::AnimationBehavior,
        },
    },
    state::State,
};

use ferrex_contracts::prelude::MovieLike;
use ferrex_core::{traits::id::MediaIDLike, types::ids::MovieID};
use ferrex_model::{
    EnhancedMovieDetails, ImageSize, media::ArchivedMovieReference,
};
use iced::{
    Element, Length,
    widget::{Space, column, container, text},
};
use lucide_icons::Icon;
use rkyv::{deserialize, option::ArchivedOption, rancor::Error};
use uuid::Uuid;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_movie_detail<'a>(
    state: &'a State,
    movie_id: MovieID,
) -> Element<'a, UiMessage> {
    let movie_uuid = movie_id.to_uuid();
    let Some(yoke_arc) =
        state.domains.ui.state.movie_yoke_cache.peek(&movie_uuid)
    else {
        return media_error_view(
            state,
            "Media Not Found",
            "Repository error: yoke not loaded.",
        );
    };

    let movie = *yoke_arc.get();
    let movie_details =
        match deserialize::<EnhancedMovieDetails, Error>(&movie.details) {
            Ok(details) => details,
            Err(error) => {
                log::warn!(
                    "[MovieDetail] Failed to decode movie details for {}: {:?}",
                    movie_uuid,
                    error
                );
                return media_error_view(
                    state,
                    "Media Details Unavailable",
                    "Repository error: movie details could not be decoded.",
                );
            }
        };

    let theme_color = deserialize::<Option<String>, Error>(&movie.theme_color)
        .ok()
        .flatten()
        .and_then(|hex| parse_hex_color(&hex).ok());
    let (face, rotation_y) = poster_menu_face(state, movie_uuid);

    let model = build_movie_detail_model(
        state,
        movie_id,
        movie,
        &movie_details,
        theme_color,
        face,
        rotation_y,
    );
    let plan = movie_detail_layout_plan(state);
    view_movie_detail_model(state, &model, &plan)
}

fn view_movie_detail_model(
    state: &State,
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
) -> Element<'static, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let registered_rails = registered_detail_rail_adapters(
        &model.sections,
        &state.domains.ui.state.carousel_registry,
    );
    view_detail_stage_with_registered_rails(
        model,
        plan,
        sizes,
        &registered_rails,
    )
}

fn movie_detail_layout_plan(state: &State) -> DetailLayoutPlan {
    solve_detail_layout_from_runtime(
        state.window_size.width,
        state.window_size.height,
        state
            .domains
            .ui
            .state
            .view
            .header_height()
            .unwrap_or(header::HEIGHT),
        state.interface_mode,
        &state.domains.ui.state.size_provider,
        &state.domains.ui.state.scaled_layout,
    )
}

fn build_movie_detail_model(
    state: &State,
    movie_id: MovieID,
    movie: &ArchivedMovieReference,
    movie_details: &EnhancedMovieDetails,
    theme_color: Option<iced::Color>,
    face: PosterFace,
    rotation_y: Option<f32>,
) -> DetailPageModel {
    let media_id = movie_id.to_media_id();
    let media_uuid = media_id.to_uuid();
    let title = movie.title.to_string();
    let poster_quality = state.domains.settings.display.detail_poster_quality;

    let mut hero_art = DetailArtwork::poster(
        media_uuid,
        movie_details.primary_poster_iid,
        format!("{title} poster"),
    )
    .with_request_size(ImageSize::Poster(poster_quality))
    .with_animation(AnimationBehavior::flip_then_fade())
    .with_face(face);

    if let Some(color) = theme_color {
        hero_art = hero_art.with_theme_color(color);
    }
    if let Some(rotation_y) = rotation_y {
        hero_art = hero_art.with_rotation_y(rotation_y);
    }

    let mut model =
        DetailPageModel::new(DetailContentKind::Movie, title.clone())
            .with_hero_art(hero_art);

    let directors = movie_details
        .crew
        .iter()
        .filter(|crew| crew.job == "Director")
        .map(|director| director.name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    if !directors.is_empty() {
        model =
            model.with_eyebrow(format!("Directed by {}", directors.join(", ")));
    }

    let genres = movie_details
        .genres
        .iter()
        .map(|genre| genre.name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !genres.is_empty() {
        model = model.with_subtitle(genres.clone());
    }

    model.metadata =
        movie_metadata_pills(state, media_id, movie, movie_details);
    model.actions = movie_actions(state, media_id);
    if let Some(item) =
        verified_watch_item(state, media_id).filter(|item| item.watched)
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

    model.backdrop_controls.push(DetailBackdropControl {
        label: backdrop_aspect_label(state),
        on_press: BackgroundMessage::ToggleBackdropAspectMode.into(),
    });

    if let Some(overview) = movie_details
        .overview
        .as_deref()
        .map(str::trim)
        .filter(|overview| !overview.is_empty())
    {
        model
            .sections
            .push(DetailSection::Overview(DetailOverviewSection {
                title: "Synopsis".to_string(),
                body: overview.to_string(),
            }));
    }

    if let Some(facts) = movie_fact_panel(movie_details, &genres) {
        model.sections.push(DetailSection::Facts(facts));
    }

    if let Some(technical) = movie_technical_section(movie) {
        model.sections.push(DetailSection::Technical(technical));
    }

    let cast = movie_cast_members(movie_details);
    if !cast.is_empty() {
        model.sections.push(DetailSection::Cast(DetailCastSection {
            title: "Cast".to_string(),
            carousel_key: Some(CarouselKey::DetailCast {
                owner_kind: DetailCarouselOwnerKind::Movie,
                owner_id: media_uuid,
            }),
            members: cast,
            empty_message: None,
        }));
    }

    model
}

fn movie_metadata_pills(
    state: &State,
    media_id: ferrex_model::media_id::MediaID,
    movie: &ArchivedMovieReference,
    movie_details: &EnhancedMovieDetails,
) -> Vec<DetailMetadataPill> {
    let mut metadata = Vec::new();

    if let Some(year) = movie
        .release_year()
        .map(str::trim)
        .filter(|year| !year.is_empty())
    {
        metadata.push(
            DetailMetadataPill::neutral(year.to_string())
                .with_importance(DetailMetadataImportance::Primary),
        );
    }

    if let Some(runtime) = movie_details
        .runtime
        .map(format_runtime_minutes)
        .or_else(|| file_duration_label(movie))
    {
        metadata.push(
            DetailMetadataPill::neutral(runtime)
                .with_importance(DetailMetadataImportance::Primary),
        );
    }

    if let Some(content_rating) = movie_details
        .content_rating
        .as_deref()
        .map(str::trim)
        .filter(|rating| !rating.is_empty())
    {
        metadata.push(DetailMetadataPill::neutral(content_rating.to_string()));
    }

    if let Some(progress) =
        state.domains.media.state.get_media_progress(&media_id)
    {
        if state.domains.media.state.is_watched(&media_id) {
            // Canonical global Watched/count is projected separately above.
        } else {
            metadata.push(DetailMetadataPill::playback_state(
                format!("{}% watched", (progress * 100.0) as u32),
                DetailTone::Accent,
            ));
        }
    }

    if let Some(rating) = movie_details.vote_average {
        let mut label = format!("★ {:.1}", rating);
        if let Some(votes) = movie_details.vote_count {
            label.push_str(&format!(" ({} votes)", votes));
        }
        metadata.push(DetailMetadataPill::rating(label));
    }

    prioritize_metadata_items(&mut metadata);
    metadata
}

fn movie_actions(
    state: &State,
    media_id: ferrex_model::media_id::MediaID,
) -> Vec<DetailAction> {
    vec![
        DetailAction::primary(
            "play",
            "Play",
            PlaybackMessage::PlayMediaWithId(media_id).into(),
        ),
        DetailAction::secondary(
            "save-to-collection",
            "Save to collection",
            CollectionSaveMessage::Open(media_id).into(),
        ),
        DetailAction::menu("more", "More", {
            let mut items = vec![DetailActionMenuItem::new(
                "Play in MPV",
                PlaybackMessage::PlayMediaWithIdInMpv(media_id).into(),
            )];
            items.extend(watch_menu_items(state, media_id));
            items
        })
        .with_icon(Icon::Ellipsis),
    ]
}

fn movie_fact_panel(
    movie_details: &EnhancedMovieDetails,
    genres: &str,
) -> Option<DetailFactPanel> {
    let mut facts = Vec::new();

    if let Some(release_date) = movie_details
        .release_date
        .as_deref()
        .map(str::trim)
        .filter(|date| !date.is_empty())
    {
        facts.push(DetailFact::neutral("Release Date", release_date));
    }

    if !genres.is_empty() {
        facts.push(DetailFact::neutral("Genres", genres.to_string()));
    }

    let production = movie_details
        .production_companies
        .iter()
        .map(|company| company.name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !production.is_empty() {
        facts.push(DetailFact::neutral("Production", production));
    }

    if let Some(status) = movie_details
        .status
        .as_deref()
        .map(str::trim)
        .filter(|status| !status.is_empty())
    {
        facts.push(DetailFact::neutral("Status", status));
    }

    if facts.is_empty() {
        None
    } else {
        Some(DetailFactPanel {
            title: "Details".to_string(),
            facts,
        })
    }
}

fn movie_technical_section(
    movie: &ArchivedMovieReference,
) -> Option<DetailTechnicalSection> {
    let ArchivedOption::Some(metadata) = &movie.file.media_file_metadata else {
        return None;
    };

    let mut items = Vec::new();

    if let ArchivedOption::Some(width) = metadata.width
        && let ArchivedOption::Some(height) = metadata.height
    {
        items.push(technical_item(
            "Resolution",
            format!("{}×{}", width, height),
            None,
            DetailTone::Neutral,
        ));
    }

    if let ArchivedOption::Some(codec) = &metadata.video_codec {
        push_nonempty_technical_item(
            &mut items,
            "Video",
            codec.to_string(),
            Some(Icon::Film),
            DetailTone::Neutral,
        );
    }

    if let ArchivedOption::Some(codec) = &metadata.audio_codec {
        push_nonempty_technical_item(
            &mut items,
            "Audio",
            codec.to_string(),
            Some(Icon::Volume2),
            DetailTone::Neutral,
        );
    }

    if let ArchivedOption::Some(bitrate) = metadata.bitrate {
        let mbps = bitrate.to_native() as f64 / 1_000_000.0;
        items.push(technical_item(
            "Bitrate",
            format!("{:.1} Mbps", mbps),
            None,
            DetailTone::Neutral,
        ));
    }

    if let ArchivedOption::Some(framerate) = metadata.framerate {
        items.push(technical_item(
            "Frame Rate",
            format!("{:.2} fps", framerate),
            None,
            DetailTone::Neutral,
        ));
    }

    let size_gb =
        movie.file.size.to_native() as f64 / (1024.0 * 1024.0 * 1024.0);
    items.push(technical_item(
        "Size",
        format!("{:.2} GB", size_gb),
        None,
        DetailTone::Neutral,
    ));

    let mut hdr_label = None;
    if let ArchivedOption::Some(transfer) = &metadata.color_transfer {
        let transfer = transfer.to_string().to_ascii_lowercase();
        if transfer.contains("2084") {
            hdr_label = Some("HDR10".to_string());
        } else if transfer.contains("hlg") {
            hdr_label = Some("HLG".to_string());
        }
    }

    if let Some(mut hdr) = hdr_label {
        if let ArchivedOption::Some(bit_depth) = metadata.bit_depth {
            hdr.push_str(&format!(" {}bit", bit_depth));
        }
        items.push(technical_item("HDR", hdr, None, DetailTone::Accent));
    } else if let ArchivedOption::Some(bit_depth) = metadata.bit_depth {
        items.push(technical_item(
            "Bit Depth",
            format!("{}bit", bit_depth),
            None,
            DetailTone::Neutral,
        ));
    }

    if items.is_empty() {
        None
    } else {
        Some(DetailTechnicalSection {
            title: "Technical Details".to_string(),
            items,
            empty_message: None,
        })
    }
}

fn movie_cast_members(
    movie_details: &EnhancedMovieDetails,
) -> Vec<DetailCastMember> {
    movie_details
        .cast
        .iter()
        .filter(|actor| actor.image_id.is_some())
        .chain(
            movie_details
                .cast
                .iter()
                .filter(|actor| actor.image_id.is_none()),
        )
        .map(|actor| {
            let name = if actor.name.trim().is_empty() {
                "Unknown Cast Member".to_string()
            } else {
                actor.name.clone()
            };
            let role = if actor.character.trim().is_empty() {
                None
            } else {
                Some(actor.character.clone())
            };
            let media_uuid = actor
                .image_id
                .or(actor.person_id)
                .unwrap_or_else(|| Uuid::from_u128(actor.id as u128));
            let artwork = DetailArtwork::Profile {
                media_uuid,
                image_id: actor.image_id,
                alt: format!("{} profile", name),
            };

            DetailCastMember {
                id: actor
                    .person_id
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| actor.id.to_string()),
                name,
                role,
                artwork,
            }
        })
        .collect()
}

fn push_nonempty_technical_item(
    items: &mut Vec<DetailTechnicalItem>,
    label: &str,
    value: String,
    icon: Option<Icon>,
    tone: DetailTone,
) {
    let value = value.trim();
    if !value.is_empty() {
        items.push(technical_item(label, value.to_string(), icon, tone));
    }
}

fn technical_item(
    label: impl Into<String>,
    value: impl Into<String>,
    icon: Option<Icon>,
    tone: DetailTone,
) -> DetailTechnicalItem {
    DetailTechnicalItem {
        label: label.into(),
        value: value.into(),
        icon,
        tone,
    }
}

fn file_duration_label(movie: &ArchivedMovieReference) -> Option<String> {
    let ArchivedOption::Some(metadata) = &movie.file.media_file_metadata else {
        return None;
    };
    let ArchivedOption::Some(duration) = metadata.duration else {
        return None;
    };
    let seconds = duration.to_native();
    if seconds <= 0.0 {
        return None;
    }
    let minutes = (seconds / 60.0).round().max(1.0) as u32;
    Some(format_runtime_minutes(minutes))
}

fn format_runtime_minutes(runtime: u32) -> String {
    let hours = runtime / 60;
    let minutes = runtime % 60;
    if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m", minutes)
    }
}

fn backdrop_aspect_label(state: &State) -> String {
    match state
        .domains
        .ui
        .state
        .background_shader_state
        .backdrop_aspect_mode
    {
        crate::domains::ui::types::BackdropAspectMode::Auto => "Auto",
        crate::domains::ui::types::BackdropAspectMode::Force21x9 => "21:9",
    }
    .to_string()
}

fn poster_menu_face(
    state: &State,
    poster_id: Uuid,
) -> (PosterFace, Option<f32>) {
    let instance_key = PosterInstanceKey::standalone(poster_id);
    if let Some(menu_state) =
        state.domains.ui.state.poster_menu_states.get(&instance_key)
    {
        (menu_state.face_from_angle(), Some(menu_state.angle))
    } else if state.domains.ui.state.poster_menu_open.as_ref()
        == Some(&instance_key)
    {
        (PosterFace::Back, Some(std::f32::consts::PI))
    } else {
        (PosterFace::Front, None)
    }
}

fn media_error_view<'a>(
    state: &'a State,
    title: &str,
    message: &str,
) -> Element<'a, UiMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    container(
        column![
            text(title.to_string())
                .size(fonts.title)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
            Space::new().height(10),
            text(message.to_string())
                .size(fonts.body)
                .color(theme::MediaServerTheme::TEXT_SUBDUED),
        ]
        .spacing(10)
        .align_x(iced::Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

fn verified_watch_item(
    state: &State,
    media: ferrex_model::MediaID,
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
    media: ferrex_model::MediaID,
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
