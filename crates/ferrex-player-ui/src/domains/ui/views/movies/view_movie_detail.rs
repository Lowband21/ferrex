use crate::{
    domains::ui::{
        background_ui::BackgroundMessage,
        messages::UiMessage,
        views::{
            detail::{
                DetailAction, DetailArtAspect, DetailArtwork,
                DetailBackdropControl, DetailCastMember, DetailCastSection,
                DetailContentKind, DetailFact, DetailFactPanel,
                DetailLayoutPlan, DetailMetadataImportance, DetailMetadataPill,
                DetailOverviewSection, DetailPageModel, DetailSection,
                DetailTechnicalItem, DetailTechnicalSection, DetailTone,
                layout_for_state, prioritize_metadata_items,
                registered_detail_rail_adapters,
                view_detail_stage_with_registered_rails,
            },
            grid::macros::parse_hex_color,
            virtual_carousel::{CarouselKey, DetailCarouselOwnerKind},
        },
    },
    infra::shader_widgets::poster::{
        PosterFace, PosterInstanceKey, animation::AnimationBehavior,
    },
    state::State,
};

use ferrex_contracts::prelude::MovieLike;
use ferrex_core::{traits::id::MediaIDLike, types::ids::MovieID};
use ferrex_model::{
    EnhancedMovieDetails, ImageSize, media::ArchivedMovieReference,
};
use ferrex_presentation::detail_page::SectionKind;
use iced::Element;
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
        return crate::domains::ui::views::detail::unavailable(
            state,
            "Movie unavailable",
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
                return crate::domains::ui::views::detail::unavailable(
                    state,
                    "Movie details unavailable",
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
    layout_for_state(state, DetailArtAspect::Poster)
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
    .with_face(face);
    if !state.domains.settings.display.reduce_poster_motion {
        hero_art = hero_art.with_animation(AnimationBehavior::flip_then_fade());
    }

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
    crate::domains::ui::playback_ui::ordinary::cues::append_actions(
        state,
        media_id,
        &mut model.actions,
    );
    model.show_watch_menu(state.domains.ui.state.navigation.watch_menu());
    if let Some(item) =
        crate::domains::ui::views::detail::page::verified_watch_item(
            state, media_id,
        )
        .filter(|item| item.watched)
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
    let source =
        crate::domains::ui::views::detail::page::source(state, media_id);
    model.metadata.extend(source);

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

    let credits = crate::domains::ui::connections::credits::row(state);
    let painted = crate::domains::ui::connections::credits::portrait_row(state);
    let cast = movie_cast_members(movie_details, credits, painted);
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

    if let Some(row) = credits {
        row.attach(state, &mut model);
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

/// The movie's watch bar.
fn movie_actions(
    state: &State,
    media_id: ferrex_model::media_id::MediaID,
) -> Vec<DetailAction> {
    use crate::domains::ui::views::detail::page::{
        self, ActionRow, RowRoom, Targets,
    };
    use ferrex_presentation::{
        detail_page::{DetailFacts, DetailKind, PlaybackFacts, SaveFacts},
        watch_bar::BarScope,
    };
    let watch = page::personal_watch(state, media_id);
    let facts = DetailFacts {
        kind: DetailKind::Movie,
        playback: PlaybackFacts::Item {
            progress: page::progress(state, media_id),
            playable: true,
        },
        watch: watch.as_ref().map(|watch| watch.facts),
        save: Some(SaveFacts {
            network_gated: false,
        }),
        readiness: page::readiness(state),
        policy: crate::domains::ui::playback_ui::start::resume_policy(state),
        mpv: false,
        recovery: Vec::new(),
        sections: Vec::new(),
    };
    let targets = Targets {
        item: Some(media_id),
        save: Some(media_id),
        watch: Some(media_id),
        ..Targets::default()
    };
    // The page's controller shows these facts; a press steps it (I2).
    let (view, gate) = page::shown(state, page::DetailSite::Movie, &facts);
    let mut actions = page::standard_actions(
        &view,
        &targets,
        watch.as_ref(),
        &ActionRow {
            find: page::find_place(state, &view, &targets, Some(gate)),
            catch_up: page::catch_up(state, &view, &targets, Some(gate)),
            trailer: page::trailer(state, media_id),
            primary: "play",
            more: "more",
            scoped: false,
            room: Some(RowRoom::page(state, DetailArtAspect::Poster)),
        },
        BarScope::Title,
        Vec::new(),
        Some(gate),
    );
    crate::domains::ui::playback_ui::orders::detail_actions(
        state,
        media_id,
        &mut actions,
    );
    actions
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
    credits: Option<&crate::domains::ui::connections::credits::Row>,
    painted: Option<&crate::domains::ui::connections::credits::Row>,
) -> Vec<DetailCastMember> {
    movie_details
        .cast
        .iter()
        .enumerate()
        .filter(|(_, actor)| actor.image_id.is_some())
        .chain(
            movie_details
                .cast
                .iter()
                .enumerate()
                .filter(|(_, actor)| actor.image_id.is_none()),
        )
        .map(|(index, actor)| {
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
                on_press: credits
                    .and_then(|row| {
                        row.pick_at(actor.id, SectionKind::Cast, index)
                    })
                    .map(Into::into),
                selected: painted.is_some_and(|row| {
                    row.chosen_at(actor.id, SectionKind::Cast, index)
                }),
                id: format!("cast:{index}:{}", actor.id),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::playback_ui::{PlaybackMessage, trailers};
    use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
    use ferrex_model::MediaID;
    use uuid::Uuid;

    fn playback(action: &DetailAction) -> Option<&PlaybackMessage> {
        match action.on_press.as_ref() {
            Some(UiMessage::DetailActivate(tap)) => match tap.then() {
                UiMessage::Playback(message) => Some(message),
                _ => None,
            },
            _ => None,
        }
    }

    #[tokio::test]
    async fn movie_catch_up_stays_with_resume_and_moves_into_more_if_needed() {
        let (mut state, movie_id) =
            crate::domains::ui::views::tenfoot::detail::tests::story_movie_details().await;
        let media = MediaID::Movie(movie_id);
        let mut watch = UserWatchState::new();
        state.domains.media.state.user_watch_state = Some(watch.clone());
        assert!(
            movie_actions(&state, media)
                .iter()
                .all(|a| a.id != "catch-up")
        );
        watch.in_progress.insert(
            movie_id.0,
            InProgressItem {
                ending_file_id: None,
                media_id: movie_id.0,
                position: 253.5,
                duration: 3_600.0,
                last_watched: 1,
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
        let actions = movie_actions(&state, media);
        assert!(actions[0].label.starts_with("Resume"));
        assert_eq!(actions[1].label, "Catch me up");
        assert!(actions.iter().any(|a| a.label == "Start over"));
        assert!(matches!(
            playback(&actions[1]),
            Some(PlaybackMessage::CatchUp(request))
                if matches!(request.activation(&state),
                    Some(PlaybackMessage::PlayMediaWithIdAt(id, 253.5)) if id == media)
        ));
        // The same revision fence that protects Resume protects this press.
        let stale = press(&actions[1]);
        state.window_size = iced::Size::new(360., 720.);
        let small = movie_actions(&state, media);
        let in_more = small
            .iter()
            .flat_map(|a| &a.menu_items)
            .filter(|item| {
                item.label == "Catch me up" && item.on_press.is_some()
            })
            .count();
        assert_eq!(in_more, 1);
        assert!(small.iter().all(|a| a.id != "catch-up"));
        state.domains.media.state.user_watch_state =
            Some(UserWatchState::new());
        drop(movie_actions(&state, media));
        assert_eq!(
            crate::domains::ui::views::detail::page::activate(
                &mut state, stale
            )
            .task
            .units(),
            0
        );
    }

    #[tokio::test]
    async fn a_film_offers_its_trailers_right_beside_play() {
        use crate::{
            connection::testing::reverify,
            domains::ui::views::tenfoot::detail::tests::story_movie_details,
        };
        use ferrex_presentation::connection_lifecycle::ConnectionFailure;
        let (mut state, movie_id) = story_movie_details().await;
        let media = MediaID::Movie(movie_id);
        state.domains.media.state.user_watch_state =
            Some(UserWatchState::new());
        let none = movie_actions(&state, media);
        assert!(none.iter().all(|action| action.id != "trailer"));

        // One plays at once.
        let plays = |press: &Option<UiMessage>| match press {
            Some(UiMessage::Playback(PlaybackMessage::Trailers(
                trailers::Message::Play(file),
            ))) => Some(*file),
            _ => None,
        };
        let files = trailers::tests::known(&mut state, 1);
        let one = movie_actions(&state, media);
        assert_eq!(one[0].label, "Play");
        assert_eq!(one[1].label, "Trailer");
        assert_eq!(plays(&one[1].on_press), Some(files[0].id));

        // Several are a list that says how long each of them is.
        let files = trailers::tests::known(&mut state, 3);
        let several = movie_actions(&state, media).remove(1);
        assert_eq!(several.label, "Trailers");
        assert!(several.on_press.is_none());
        let lines = ["1 · 1:31", "2 · 2:31", "3 · 3:31"];
        assert_eq!(several.menu_items.len(), lines.len());
        for ((item, file), line) in
            several.menu_items.iter().zip(&files).zip(lines)
        {
            assert_eq!(item.label, format!("Trailer {line}"));
            assert_eq!(plays(&item.on_press), Some(file.id));
        }

        // Without the server none can start, and Play beside them says why.
        drop(reverify(&mut state, Err(ConnectionFailure::Network)));
        let offline = movie_actions(&state, media).remove(1);
        assert_eq!(offline.label, "Trailers");
        assert!(offline.on_press.is_none() && offline.menu_items.is_empty());
    }

    fn press(
        action: &DetailAction,
    ) -> crate::domains::ui::views::detail::page::DetailTap {
        match action.on_press.clone() {
            Some(UiMessage::DetailActivate(tap)) => *tap,
            other => panic!("a detail action steps its controller: {other:?}"),
        }
    }

    /// D17, I2: a press steps the page's DetailPage controller with the
    /// revision of the view it was drawn in. Once the facts change and the
    /// page is drawn again, a press on the old view's Resume does nothing;
    /// the redrawn view's Play runs.
    #[tokio::test]
    async fn a_press_on_a_stale_movie_view_is_dropped_in_rust() {
        use crate::domains::ui::views::detail::page;
        let movie = MovieID(Uuid::from_u128(0x78));
        let media = MediaID::Movie(movie);
        let mut state = State::new("http://127.0.0.1:9".into());
        crate::connection::testing::sign_in(&mut state);
        let mut watch = UserWatchState::new();
        watch.in_progress.insert(
            movie.to_uuid(),
            InProgressItem {
                ending_file_id: None,
                media_id: movie.to_uuid(),
                position: 754.0,
                duration: 3_600.0,
                last_watched: 1,
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
        let shown = movie_actions(&state, media);
        assert_eq!(shown[0].label, "Resume · 12:34");
        let stale = press(&shown[0]);
        // The saved progress is cleared, and the page is drawn again.
        state.domains.media.state.user_watch_state =
            Some(UserWatchState::new());
        let redrawn = movie_actions(&state, media);
        assert_eq!(redrawn[0].label, "Play");
        assert_eq!(
            page::activate(&mut state, stale).task.units(),
            0,
            "the old view's Resume is dropped"
        );
        assert!(
            page::activate(&mut state, press(&redrawn[0])).task.units() > 0
        );
    }

    /// D10 on the desktop movie detail: a resumable movie offers Resume at
    /// its position and Start over (before, only a silently resuming Play),
    /// Resume, Start over and Save each appear once at the top level.
    #[tokio::test]
    async fn desktop_movie_offers_resume_and_start_over() {
        let movie = MovieID(Uuid::from_u128(0x77));
        let media = MediaID::Movie(movie);
        let mut state = State::new("http://127.0.0.1:9".into());
        crate::connection::testing::sign_in(&mut state);
        let mut watch = UserWatchState::new();
        watch.in_progress.insert(
            movie.to_uuid(),
            InProgressItem {
                ending_file_id: None,
                media_id: movie.to_uuid(),
                position: 754.0,
                duration: 3_600.0,
                last_watched: 1,
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
        let actions = movie_actions(&state, media);
        let ids: Vec<_> = actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["play", "play-from-start", "save-to-collection"]);
        assert_eq!(actions[0].label, "Resume · 12:34");
        assert!(matches!(
            playback(&actions[0]),
            Some(PlaybackMessage::PlayMediaWithIdAt(id, position))
                if *id == media && *position == 754.0
        ));
        assert_eq!(actions[1].label, "Start over");
        assert!(matches!(
            playback(&actions[1]),
            Some(PlaybackMessage::PlayMediaWithIdFromStart(id)) if *id == media
        ));

        // D8: with the server unreachable every start explains itself.
        drop(crate::connection::testing::reverify(
            &mut state,
            Err(ferrex_presentation::connection_lifecycle::ConnectionFailure::Network),
        ));
        let actions = movie_actions(&state, media);
        assert!(actions[0].on_press.is_none());
        assert_eq!(
            actions[0].subtitle.as_deref(),
            Some("Reconnect before starting playback.")
        );
        assert!(actions[2].on_press.is_some(), "Save is not network-gated");
    }
}
