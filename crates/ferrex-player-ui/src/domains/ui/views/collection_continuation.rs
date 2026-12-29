//! Authored exploration composed beneath ordinary Search, Save and detail layers.
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        messages::UiMessage,
        playback_ui::PlaybackMessage,
        shell_ui::UiShellMessage,
        tabs::{TabId, TabState},
        types::ViewState,
        views::{
            components::preview_input_scope,
            grid::cards::{
                PosterCardLayout, movie_reference_card_with_layout,
                series_reference_card_with_layout,
            },
            virtual_carousel::types::CarouselKey,
        },
    },
    infra::{
        constants::layout::calculations::ScaledLayout,
        design_preview::{
            DesignPreviewMessage,
            collection_continuation::{
                Action, Decision, Direction, Occurrence, Outcome, Presence,
                Route, Scope, Session, Status,
            },
        },
        design_tokens::surfaces::SurfaceTokens,
        shader_widgets::poster::PosterInstanceKey,
    },
    state::State,
};
use ferrex_core::player_prelude::MediaIDLike;
use ferrex_model::MediaID;
use iced::{
    Background, Color, Element, Font, Length,
    widget::{Column, Row, button, column, container, row, scrollable, text},
};

const EMPHASIS: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};
fn message(s: &Session, action: Action) -> DomainMessage {
    DomainMessage::DesignPreview(DesignPreviewMessage::CollectionContinuation(
        s.bind(action),
    ))
}
fn accent(state: &State) -> Color {
    state
        .domains
        .ui
        .state
        .size_provider
        .design
        .as_ref()
        .and_then(|d| d.color("color.accent"))
        .map(|c| Color::from_rgba(c[0], c[1], c[2], c[3]))
        .unwrap_or(Color::from_rgb8(98, 206, 209))
}
fn secondary(state: &State) -> Color {
    SurfaceTokens::from_sizes(&state.domains.ui.state.size_provider)
        .secondary(Color::from_rgb8(169, 182, 194))
}
fn allowed(s: &Session, action: &Action) -> bool {
    s.controls().iter().any(|(_, a)| a == action)
}
fn control_id(s: &Session, action: &Action) -> iced::widget::Id {
    iced::widget::Id::from(format!(
        "collection-control:{}:{}:{}:{action:?}",
        s.id, s.generation, s.pool_revision
    ))
}
fn control<'a>(
    state: &State,
    s: &Session,
    label: &str,
    action: Action,
) -> Element<'a, DomainMessage> {
    let controls = s.controls();
    let focused = !controls.is_empty()
        && controls
            .get(s.focus % controls.len())
            .is_some_and(|(_, a)| *a == action);
    let primary = matches!(
        action,
        Action::Begin { .. } | Action::Request(_) | Action::ApplyRemaining
    );
    let sizes = &state.domains.ui.state.size_provider;
    let colors = SurfaceTokens::from_sizes(sizes);
    let ac = accent(state);
    let radius = colors.control_radius(3.0 * sizes.scale);
    let border_width = sizes.scale;
    let id = control_id(s, &action);
    container(
        button(
            text(label.to_owned())
                .font(Font::DEFAULT)
                .size(sizes.font.caption),
        )
        .padding([4.0 * sizes.scale, 8.0 * sizes.scale])
        .on_press(message(s, action))
        .style(move |_, status| button::Style {
            background: Some(
                if primary {
                    ac
                } else if status == button::Status::Hovered {
                    colors.surface_hover(Color::from_rgb8(47, 69, 80))
                } else {
                    colors.surface(Color::from_rgba8(20, 36, 47, 0.9))
                }
                .into(),
            ),
            text_color: if primary {
                Color::from_rgb8(7, 26, 32)
            } else {
                colors.primary(Color::from_rgb8(238, 243, 247))
            },
            border: iced::Border {
                color: if focused {
                    colors.focus(ac)
                } else {
                    colors.border(Color::from_rgba8(126, 162, 178, 0.42))
                },
                width: border_width * if focused { 2.0 } else { 1.0 },
                radius: radius.into(),
            },
            ..Default::default()
        }),
    )
    .id(id)
    .into()
}
fn label<'a>(
    state: &State,
    value: impl Into<String>,
) -> Element<'a, DomainMessage> {
    text(value.into())
        .font(Font::DEFAULT)
        .size(state.domains.ui.state.size_provider.font.caption)
        .color(secondary(state))
        .into()
}
fn facet_label<'a>(s: &'a Session, id: &'a str) -> &'a str {
    s.facets
        .iter()
        .find(|f| f.id == id)
        .map(|f| f.label.as_str())
        .unwrap_or(id)
}
fn facet_context(s: &Session, facet: &str) -> Option<String> {
    let reference = match facet {
        "world-rules" => "movie-09",
        "animation" => "series-07",
        "dating" => "series-11",
        "investigations" => "series-10",
        _ => return None,
    };
    let work = s.works.iter().find(|w| w.study_ref == reference)?;
    Some(if facet == "animation" {
        format!("{} · Genre: Animation", work.title)
    } else {
        format!("{} · {}", work.title, work.overview)
    })
}
fn destination_title(
    state: &State,
    s: &Session,
    destination: ferrex_core::api::types::collections::CollectionId,
) -> String {
    if let Some(TabState::Collections(tab)) =
        state.tab_manager.get_tab(TabId::Collections)
    {
        if let Some(summary) =
            tab.summaries.iter().find(|c| c.identity.id == destination)
        {
            return summary.title.clone();
        }
    }
    if destination == s.destination {
        s.destination_title.clone()
    } else {
        format!("Collection {}", destination.0)
    }
}
fn candidate<'a>(
    state: &'a State,
    s: &'a Session,
    occurrence: &'a Occurrence,
    locked: bool,
) -> Element<'a, DomainMessage> {
    let Some(work) = s.work(occurrence.media) else {
        return label(state, "Unavailable title");
    };
    let sizes = &state.domains.ui.state.size_provider;
    let key = CarouselKey::Custom("collection-continuation");
    let instance = PosterInstanceKey::new(work.id.to_uuid(), Some(key.clone()));
    let hovered =
        state.domains.ui.state.hovered_media_id.as_ref() == Some(&instance);
    let layout = PosterCardLayout {
        geometry: ScaledLayout::with_design(
            sizes.scale * (128.0 / 180.0),
            24.0,
            sizes.design.as_deref(),
        ),
        caption: false,
        chosen: false,
    };
    let poster = match work.id {
        MediaID::Movie(id) => movie_reference_card_with_layout(
            state,
            id,
            hovered,
            true,
            None,
            Some(&key),
            layout,
        ),
        MediaID::Series(id) => series_reference_card_with_layout(
            state,
            id,
            hovered,
            true,
            None,
            Some(&key),
            layout,
        ),
        _ => return label(state, "Unavailable title"),
    }
    .map(move |m| {
        if locked {
            return DomainMessage::NoOp;
        }
        match m {
            UiMessage::Shell(UiShellMessage::ViewMovieDetails(id))
                if work.id == MediaID::Movie(id) =>
            {
                message(s, Action::Inspect(occurrence.id))
            }
            UiMessage::Shell(UiShellMessage::ViewTvShow(id))
                if work.id == MediaID::Series(id) =>
            {
                message(s, Action::Inspect(occurrence.id))
            }
            UiMessage::Playback(PlaybackMessage::PlayMediaWithId(id))
                if work.id == id =>
            {
                message(s, Action::Play(occurrence.id))
            }
            UiMessage::Playback(PlaybackMessage::PlaySeriesNextEpisode(id))
                if work.id == MediaID::Series(id) =>
            {
                message(s, Action::Play(occurrence.id))
            }
            UiMessage::Shell(
                UiShellMessage::ViewMovieDetails(_)
                | UiShellMessage::ViewTvShow(_),
            )
            | UiMessage::Playback(
                PlaybackMessage::PlayMediaWithId(_)
                | PlaybackMessage::PlaySeriesNextEpisode(_),
            ) => DomainMessage::NoOp,
            _ => DomainMessage::from(m),
        }
    });
    let meta = format!(
        "{} · {}{}",
        work.year,
        if matches!(work.id, MediaID::Movie(_)) {
            "Movie"
        } else {
            "Series"
        },
        work.runtime_minutes
            .map(|n| format!(" · {n}m"))
            .unwrap_or_default()
    );
    let summary: String = work.overview.chars().take(120).collect();
    let summary = if summary.len() < work.overview.len() {
        format!("{}…", summary.trim_end())
    } else {
        summary
    };
    let mut info = column![
        text(&work.title).font(EMPHASIS).size(sizes.font.body),
        label(state, meta),
        text(work.genres.join(" · "))
            .font(Font::DEFAULT)
            .size(sizes.font.small)
            .color(accent(state)),
        text(summary).font(Font::DEFAULT).size(sizes.font.small),
    ]
    .spacing(sizes.spacing.xs)
    .width(Length::Fill);
    let mut actions = Row::new().spacing(4.0 * sizes.scale);
    for (title, action) in [
        ("Inspect", Action::Inspect(occurrence.id)),
        ("Save", Action::Save(occurrence.id)),
        ("Skip", Action::Skip(occurrence.id)),
    ] {
        if allowed(s, &action) {
            actions = actions.push(control(state, s, title, action));
        }
    }
    info = info.push(actions.wrap());
    let membership = s.is_member(work.id);
    if membership {
        info = info.push(
            text(format!("Saved · {}", s.destination_title))
                .font(EMPHASIS)
                .size(sizes.font.small)
                .color(accent(state)),
        );
    } else if occurrence.decision == Decision::Skipped {
        info = info.push(label(state, "Skipped"));
    } else if occurrence.decision == Decision::Retained {
        info = info.push(label(state, "Kept suggestion"));
    }
    for (title, facet) in [("Animation −", "animation"), ("Dating −", "dating")]
    {
        let action = Action::SelectFeedback {
            occurrence: Some(occurrence.id),
            facet: facet.into(),
            direction: Direction::Less,
        };
        if allowed(s, &action) {
            info = info.push(control(state, s, title, action));
        }
    }
    let selected = s
        .draft
        .as_ref()
        .is_some_and(|d| d.occurrence == Some(occurrence.id));
    let colors = SurfaceTokens::from_sizes(sizes);
    let ac = accent(state);
    container(row![poster, info].spacing(8.0 * sizes.scale))
        .padding(6.0 * sizes.scale)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(
                colors.surface(Color::from_rgba8(18, 30, 40, 0.56)).into(),
            ),
            border: iced::Border {
                color: if selected {
                    ac
                } else {
                    colors.border(Color::from_rgba8(102, 132, 151, 0.24))
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: colors.card_radius(3.0).into(),
            },
            ..Default::default()
        })
        .into()
}
fn guidance<'a>(state: &State, s: &Session) -> Column<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let mut result = Column::new().spacing(sizes.spacing.xs);
    for reference in &s.references {
        let title = s
            .work(reference.media)
            .map(|w| w.title.as_str())
            .unwrap_or("Unavailable title");
        result = result.push(label(
            state,
            format!("{title}  /  {}", facet_label(s, &reference.aspect)),
        ));
    }
    let future = s
        .feedback
        .iter()
        .filter(|f| f.scope == Scope::NextSuggestions)
        .map(|f| {
            format!(
                "{} {}",
                facet_label(s, &f.facet),
                if f.direction == Direction::Less {
                    "−"
                } else {
                    "+"
                }
            )
        })
        .collect::<Vec<_>>();
    if !future.is_empty() {
        result = result.push(label(
            state,
            format!("Next suggestions  /  {}", future.join(" · ")),
        ));
    }
    result
}
fn stage<'a>(state: &State, s: &Session) -> Column<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let mut result = Column::new().spacing(sizes.spacing.xs);
    if s.pending.is_some() {
        // Cancel stays reachable above the candidates, even when scrolled.
        return result;
    }
    if let Some(media) = s.pending_reference {
        let title = s.work(media).map(|w| w.title.as_str()).unwrap_or("Title");
        result = result.push(
            text(format!("Use from {title}"))
                .font(EMPHASIS)
                .size(sizes.font.body),
        );
        let facet = if s.work(media).is_some_and(|w| w.study_ref == "movie-09")
        {
            "world-rules"
        } else {
            "investigations"
        };
        if let Some(context) = facet_context(s, facet) {
            result = result.push(label(state, context));
        }
    } else if s.scope_open {
        if let Some(draft) = &s.draft {
            let title = draft
                .occurrence
                .and_then(|id| s.occurrence(id))
                .and_then(|o| s.work(o.media))
                .map(|w| w.title.as_str());
            result = result.push(
                text(format!(
                    "{} {}{}",
                    facet_label(s, &draft.facet),
                    if draft.direction == Direction::Less {
                        "−"
                    } else {
                        "+"
                    },
                    title.map(|t| format!("  /  {t}")).unwrap_or_default()
                ))
                .font(EMPHASIS)
                .size(sizes.font.body),
            );
            if let Some(context) = facet_context(s, &draft.facet) {
                result = result.push(label(state, context));
            }
            result = result.push(label(state, "Apply to"));
        }
    } else if let Some(comparison) = &s.comparison {
        let mut changed = 0;
        for ((id, _), replacement) in
            comparison.ticket.affected.iter().zip(&comparison.results)
        {
            if let Some(before) = s.occurrence(*id) {
                let before_title = s
                    .work(before.media)
                    .map(|w| w.title.as_str())
                    .unwrap_or("Title");
                let after_title = s
                    .work(*replacement)
                    .map(|w| w.title.as_str())
                    .unwrap_or("Title");
                if before.media != *replacement {
                    changed += 1;
                    result = result.push(label(
                        state,
                        format!("{before_title}  →  {after_title}"),
                    ));
                } else {
                    result = result.push(label(
                        state,
                        format!("{before_title}  ·  unchanged"),
                    ));
                }
            }
        }
        result = result.push(
            text(format!("{changed} changes · saved titles stay"))
                .font(EMPHASIS)
                .size(sizes.font.body),
        );
    }
    if s.pending_reference.is_some() || s.scope_open || s.comparison.is_some() {
        let mut actions = Row::new().spacing(sizes.spacing.sm);
        for (title, action) in s.controls() {
            actions = actions.push(control(state, s, title, action));
        }
        result = result.push(actions.wrap());
    }
    result
}
fn exploration<'a>(
    state: &'a State,
    s: &'a Session,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let colors = SurfaceTokens::from_sizes(sizes);
    let locked = s.pending.is_some()
        || s.scope_open
        || s.comparison.is_some()
        || s.pending_reference.is_some();
    let members = s
        .membership
        .iter()
        .filter(|m| {
            m.destination == s.destination && m.presence == Presence::Present
        })
        .count();
    let mut top = row![
        text(&s.destination_title)
            .font(EMPHASIS)
            .size(sizes.font.title),
        label(
            state,
            format!("{members} saved · {} suggestions", s.pool.len())
        )
    ]
    .spacing(sizes.spacing.md)
    .align_y(iced::Alignment::Center);
    if !locked {
        top = top.push(control(
            state,
            s,
            "View collection",
            Action::ViewCollection,
        ));
    }
    let mut body = column![top.wrap(), guidance(state, s), stage(state, s)]
        .spacing(sizes.spacing.sm);
    // Rows have equal fractional widths; poster size follows user scale and the
    // published geometry. Narrow windows reduce columns rather than crushing copy.
    let columns = if state.window_size.width >= 1360.0 * sizes.scale {
        4
    } else if state.window_size.width >= 1020.0 * sizes.scale {
        3
    } else if state.window_size.width >= 680.0 * sizes.scale {
        2
    } else {
        1
    };
    for chunk in s.pool.chunks(columns) {
        let mut items = Row::new().spacing(sizes.spacing.sm);
        for o in chunk {
            items = items.push(candidate(state, s, o, locked));
        }
        for _ in chunk.len()..columns {
            items = items.push(container(text("")).width(Length::Fill));
        }
        body = body.push(items);
    }
    if !locked {
        let mut actions = Row::new().spacing(sizes.spacing.sm);
        for (title, action) in s.controls().into_iter().filter(|(_, a)| {
            matches!(
                a,
                Action::Request(_)
                    | Action::OpenReferenceSearch(_)
                    | Action::Undo
                    | Action::Retry
                    | Action::SelectFeedback {
                        occurrence: None,
                        ..
                    }
            )
        }) {
            actions = actions.push(control(state, s, title, action));
        }
        body = body.push(actions.wrap());
        let mut review = row![label(state, "Authored preview · next response")]
            .spacing(sizes.spacing.sm)
            .align_y(iced::Alignment::Center);
        for (title, outcome) in [
            ("Normal", Outcome::Normal),
            ("Failure", Outcome::Failure),
            ("No alternative", Outcome::NoAlternative),
        ] {
            review = review.push(control(
                state,
                s,
                title,
                Action::SetOutcome(outcome),
            ));
        }
        body = body.push(review.wrap());
    }
    let surface: Element<'a, DomainMessage> = container(
        scrollable(
            container(body)
                .padding(sizes.spacing.md)
                .width(Length::Fill),
        )
        .id("collection-continuation-candidates")
        .on_scroll(move |viewport| {
            message(s, Action::Scroll(viewport.absolute_offset().y))
        })
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        text_color: Some(colors.primary(Color::from_rgb8(238, 243, 247))),
        background: Some(Background::Gradient(
            iced::gradient::Linear::new(iced::Radians(0.9))
                .add_stop(0.0, Color::from_rgb8(27, 44, 57))
                .add_stop(0.55, Color::from_rgb8(15, 37, 44))
                .add_stop(1.0, colors.background(Color::from_rgb8(13, 18, 26)))
                .into(),
        )),
        ..Default::default()
    })
    .into();
    let escape = if s.pending.is_some() {
        Action::Cancel
    } else if locked {
        Action::CancelScope
    } else {
        Action::ViewCollection
    };
    let controls = s.controls();
    let focused = controls.get(s.focus % controls.len().max(1));
    // This preview handles Tab itself. Show the focused recovery control
    // even after its toast expires, without moving the candidate it concerns.
    let floating = focused.and_then(|(_, action)| {
        let words = match action {
            Action::Cancel => "Finding suggestions…".to_owned(),
            Action::ReviewSave { media, destination } => {
                receipt(state, s, *media, *destination)
            }
            _ => return None,
        };
        let button = if matches!(action, Action::Cancel) {
            "Cancel"
        } else {
            "Review save"
        };
        Some(
            container(
                column![
                    label(state, words),
                    control(state, s, button, action.clone())
                ]
                .spacing(sizes.spacing.xs),
            )
            .max_width(400.0 * sizes.scale)
            .padding(sizes.spacing.sm)
            .style(container::dark),
        )
    });
    let target = focused
        .filter(|_| floating.is_none())
        .map(|(_, action)| control_id(s, action));
    let corner = container(Column::new().push(floating))
        .padding(sizes.spacing.md)
        .align_right(Length::Fill)
        .align_bottom(Length::Fill);
    let surface = iced::widget::stack![surface, corner].into();
    preview_input_scope::scope_with_reveal(
        surface,
        state.design_preview.as_ref().unwrap().generation,
        !state.domains.ui.state.collection_save.visible
            && !state.domains.search.state.presentation.is_open(),
        [
            message(s, Action::Traverse(true)),
            message(s, Action::Traverse(false)),
            message(s, Action::Activate),
            message(s, escape),
        ],
        preview_input_scope::Reveal {
            target,
            scroll_id: iced::widget::Id::from(
                "collection-continuation-candidates",
            ),
            offset: s.scroll,
            on_scroll: Box::new(move |y| message(s, Action::Scroll(y))),
        },
    )
}

fn receipt(
    state: &State,
    s: &Session,
    media: MediaID,
    destination: ferrex_core::api::types::collections::CollectionId,
) -> String {
    let title = s.work(media).map(|w| w.title.as_str()).unwrap_or("Title");
    format!(
        "Save unconfirmed · {} · {}",
        title,
        destination_title(state, s, destination)
    )
}

pub(crate) fn alerts(
    state: &State,
    all: &mut Vec<crate::domains::ui::feedback_ui::alerts::Alert>,
) -> bool {
    use crate::domains::ui::feedback_ui::alerts::Alert;
    let Some(s) = state
        .design_preview
        .as_ref()
        .and_then(|p| p.continuation.as_ref())
        .filter(|s| s.route == Route::Exploration)
    else {
        return false;
    };
    if let Some(notice) = &s.notice {
        all.push(Alert::new("Suggestions", notice).quietly());
    }
    for &(media, destination) in &s.unresolved {
        let review = Action::ReviewSave { media, destination };
        let alert =
            Alert::new("Collection", receipt(state, s, media, destination))
                .about((s.id, media, destination))
                .quietly();
        all.push(if allowed(s, &review) {
            alert.action(
                "Review save",
                format!("review-save:{media:?}:{}", destination.0),
                message(s, review),
            )
        } else {
            alert
        });
    }
    match s.status {
        Status::Failed => {
            let alert =
                Alert::new("Request failed", "Your suggestions are unchanged.");
            all.push(if allowed(s, &Action::Retry) {
                alert.action(
                    "Retry",
                    "suggestions-retry",
                    message(s, Action::Retry),
                )
            } else {
                alert
            });
        }
        Status::NoAlternative => all.push(
            Alert::new(
                "Suggestions",
                "No more suggestions for this direction.",
            )
            .quietly(),
        ),
        _ => {}
    }
    true
}

pub fn compose<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let Some(s) = state
        .design_preview
        .as_ref()
        .and_then(|p| p.continuation.as_ref())
    else {
        return content;
    };
    if s.route == Route::Exploration {
        return exploration(state, s);
    }
    let sizes = &state.domains.ui.state.size_provider;
    let mut bar = Row::new()
        .spacing(sizes.spacing.md)
        .align_y(iced::Alignment::Center);
    match s.route {
        Route::Collection if matches!(state.domains.ui.state.view, ViewState::CollectionDetail {collection_id} if collection_id == s.destination) =>
        {
            if s.pool.is_empty() {
                bar = bar.push(label(state, "Explore from The Lego Movie"));
            }
            for (title, action) in s.controls() {
                bar = bar.push(control(state, s, title, action));
            }
        }
        Route::Inspect => {
            bar = bar.push(control(
                state,
                s,
                "Back to suggestions",
                Action::Return,
            ));
        }
        Route::ReferenceSearch
            if !state.domains.search.state.presentation.is_open() =>
        {
            let Some(media) =
                s.reference_search.as_ref().and_then(|c| c.selected)
            else {
                return content;
            };
            let valid = matches!(state.domains.ui.state.view, ViewState::MovieDetail {movie_id,..} if MediaID::Movie(movie_id) == media)
                || matches!(state.domains.ui.state.view, ViewState::SeriesDetail {series_id,..} if MediaID::Series(series_id) == media);
            if !valid {
                return content;
            }
            bar = bar
                .push(
                    button(
                        text("Back to Search")
                            .font(Font::DEFAULT)
                            .size(sizes.font.caption),
                    )
                    .on_press(DomainMessage::Ui(
                        UiShellMessage::NavigateBack.into(),
                    )),
                )
                .push(control(
                    state,
                    s,
                    "Use as reference",
                    Action::UseReference(media),
                ));
        }
        _ => return content,
    }
    column![
        container(bar.wrap())
            .padding([sizes.spacing.sm, sizes.spacing.md])
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Color::from_rgb8(23, 40, 49).into()),
                ..Default::default()
            }),
        content
    ]
    .height(Length::Fill)
    .into()
}
