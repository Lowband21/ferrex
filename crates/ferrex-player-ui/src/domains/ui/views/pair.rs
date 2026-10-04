//! Media-led preview composition under the ordinary production modal layers.
mod input;
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        shell_ui::Scope,
        types::ViewState,
        views::{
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
            pair::{Action, Operation, Outcome, Route, Session, Status, Work},
        },
        shader_widgets::poster::PosterInstanceKey,
    },
    state::State,
};
use ferrex_core::player_prelude::MediaIDLike;
use ferrex_model::{ImageRequest, ImageSize, MediaID};
use iced::{
    Background, Color, Element, Font, Length,
    widget::{
        Column, button, column, container, image, row, scrollable, stack, text,
    },
};
use rkyv::option::ArchivedOption;
fn message(action: Action) -> DomainMessage {
    DomainMessage::DesignPreview(DesignPreviewMessage::Pair(action))
}
/// The study uses system sans locally; it does not change the application's
/// default font or claim that the Penpot Inter font has been embedded.
const EMPHASIS: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};
fn token_color(state: &State, token: &str, fallback: Color) -> Color {
    state
        .domains
        .ui
        .state
        .size_provider
        .design
        .as_ref()
        .and_then(|d| d.color(token))
        .map(|c| Color::from_rgba(c[0], c[1], c[2], c[3]))
        .unwrap_or(fallback)
}
fn accent(state: &State) -> Color {
    token_color(state, "color.accent", Color::from_rgb8(73, 220, 232))
}
fn secondary(state: &State) -> Color {
    token_color(
        state,
        "color.text.secondary",
        Color::from_rgb8(162, 170, 184),
    )
}
fn control<'a>(
    state: &State,
    session: &Session,
    label: &str,
    action: Action,
) -> Element<'a, DomainMessage> {
    let controls = session.controls();
    let focused = controls
        .get(session.focus % controls.len())
        .is_some_and(|(_, a)| *a == action);
    let primary = action == Action::Request(Operation::Different);
    let developer = matches!(action, Action::SetOutcome(_));
    let colors = (
        accent(state),
        token_color(state, "color.focus", accent(state)),
        token_color(
            state,
            "color.text.primary",
            Color::from_rgb8(242, 245, 247),
        ),
    );
    let sizes = &state.domains.ui.state.size_provider;
    let border_width = sizes.scale;
    let radius = sizes
        .design
        .as_ref()
        .and_then(|d| d.dimension("radius.control"))
        .unwrap_or(4.0)
        * sizes.scale;
    button(
        text(label.to_string())
            .size(sizes.font.caption)
            .font(Font::DEFAULT),
    )
    .padding([sizes.spacing.sm, sizes.spacing.md])
    .on_press(message(action))
    .style(move |_, status| {
        let hovered = status == button::Status::Hovered;
        button::Style {
            background: Some(
                if primary {
                    colors.0
                } else if hovered {
                    Color::from_rgba8(60, 91, 100, 0.9)
                } else if developer {
                    Color::TRANSPARENT
                } else {
                    Color::from_rgba8(29, 53, 64, 0.8)
                }
                .into(),
            ),
            text_color: if primary {
                Color::from_rgb8(10, 31, 39)
            } else {
                colors.2
            },
            border: iced::Border {
                color: if focused {
                    colors.1
                } else {
                    Color::from_rgba8(
                        126,
                        170,
                        179,
                        if developer { 0.16 } else { 0.42 },
                    )
                },
                width: if focused {
                    border_width * 2.0
                } else {
                    border_width
                },
                radius: radius.into(),
            },
            ..Default::default()
        }
    })
    .into()
}
fn panel(color: Color) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color.into()),
        ..Default::default()
    }
}
fn artwork_echo(
    state: &State,
    id: MediaID,
) -> Option<iced::widget::image::Handle> {
    let iid = match id {
        MediaID::Movie(id) => state
            .domains
            .ui
            .state
            .movie_yoke_cache
            .peek_ref(&id.to_uuid())
            .and_then(|y| match &y.get().details.primary_poster_iid {
                ArchivedOption::Some(iid) => Some(*iid),
                _ => None,
            }),
        MediaID::Series(id) => state
            .domains
            .ui
            .state
            .series_yoke_cache
            .peek_ref(&id.to_uuid())
            .and_then(|y| match &y.get().details.primary_poster_iid {
                ArchivedOption::Some(iid) => Some(*iid),
                _ => None,
            }),
        _ => None,
    }?;
    state.image_service.get(&ImageRequest::new(
        iid,
        ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ),
    ))
}
fn work<'a>(
    state: &'a State,
    s: &'a Session,
    work: &'a Work,
    left: bool,
    narrow: bool,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let key =
        CarouselKey::Custom(if left { "pair-left" } else { "pair-right" });
    let instance = PosterInstanceKey::new(work.id.to_uuid(), Some(key.clone()));
    let hovered =
        state.domains.ui.state.hovered_media_id.as_ref() == Some(&instance);
    // Enlarge the existing bundle-defined poster, preserving user scale and
    // production hover/flip bounds. The relative zoom remains a study parameter.
    let layout = PosterCardLayout {
        geometry: ScaledLayout::with_design(
            sizes.scale * (248.0 / 180.0),
            24.0,
            sizes.design.as_deref(),
        ),
        caption: false,
    };
    let card = match work.id {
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
        _ => return text("Unavailable title").font(Font::DEFAULT).into(),
    }
    .map(DomainMessage::from);
    let kind = if matches!(work.id, MediaID::Movie(_)) {
        "Movie"
    } else {
        "Series"
    };
    let meta = format!(
        "{} · {}{}",
        work.year,
        kind,
        work.runtime_minutes
            .map(|n| format!(" · {n} min"))
            .unwrap_or_default()
    );
    let mut actions = row![
        control(state, s, "Inspect", Action::Inspect(work.id)),
        control(state, s, "Save", Action::Save(work.id))
    ]
    .spacing(sizes.spacing.sm);
    if s.pending.is_none() {
        actions = actions.push(control(
            state,
            s,
            "Replace",
            Action::Request(if left {
                Operation::Left
            } else {
                Operation::Right
            }),
        ));
    }
    let mut info = column![
        text(&work.title).size(sizes.font.title_lg).font(EMPHASIS),
        text(meta)
            .size(sizes.font.caption)
            .font(Font::DEFAULT)
            .color(secondary(state)),
        text(work.genres.join(" · "))
            .size(sizes.font.caption)
            .font(Font::DEFAULT)
            .color(accent(state)),
        text(&work.overview)
            .size(sizes.font.body)
            .font(Font::DEFAULT),
        actions.wrap(),
    ]
    .spacing(sizes.spacing.sm)
    .width(Length::Fill);
    for membership in s.membership.iter().filter(|m| m.media == work.id) {
        info = info.push(
            text(format!(
                "{} · {}",
                membership.status, membership.destination_title
            ))
            .size(sizes.font.caption)
            .font(Font::DEFAULT)
            .color(accent(state)),
        );
    }
    if let Some(pending) = &s.pending {
        info = info.push(
            text(if pending.held == Some(work.id) {
                "Kept for this request"
            } else {
                "Finding another partner…"
            })
            .size(sizes.font.caption)
            .font(Font::DEFAULT)
            .color(accent(state)),
        );
    }
    let foreground: Element<'a, DomainMessage> = if narrow {
        column![card, info].spacing(sizes.spacing.md).into()
    } else {
        row![card, container(info).padding([sizes.spacing.md, 0.0])]
            .spacing(sizes.spacing.md)
            .into()
    };
    let foreground = container(foreground)
        .padding(sizes.spacing.sm)
        .width(Length::Fill);
    // The measured foreground determines bounds. Echo art does not reserve a
    // second panel or add speculative content; an absent cache handle is fine.
    match artwork_echo(state, work.id) {
        Some(handle) => stack![foreground]
            .push_under(
                image(handle)
                    .content_fit(iced::ContentFit::Cover)
                    .opacity(0.015)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .into(),
        None => foreground.into(),
    }
}
fn receipts<'a>(state: &State, s: &Session) -> Column<'a, DomainMessage> {
    let mut result = Column::new().spacing(4);
    for receipt in s
        .membership
        .iter()
        .filter(|m| m.status == "Save unconfirmed")
    {
        let title = s
            .work(receipt.media)
            .map(|w| w.title.as_str())
            .unwrap_or("Title");
        result = result.push(
            row![
                text(format!(
                    "Save unconfirmed · {title} · {}",
                    receipt.destination_title
                ))
                .size(state.domains.ui.state.size_provider.font.caption)
                .font(Font::DEFAULT),
                control(state, s, "Review save", Action::Save(receipt.media))
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center),
        );
    }
    result
}
pub fn compose<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let Some(s) = state.design_preview.as_ref().and_then(|p| p.pair.as_ref())
    else {
        return content;
    };
    let sizes = &state.domains.ui.state.size_provider;
    if s.route == Route::Comparison {
        let Some(pair) = &s.current else {
            return content;
        };
        let (Some(left), Some(right)) =
            (s.work(pair.pair[0]), s.work(pair.pair[1]))
        else {
            return content;
        };
        let rejected = s.rejected.contains(&pair.id);
        let mut actions =
            row![control(state, s, "Back to browsing", Action::Browse)]
                .spacing(8);
        if s.pending.is_some() {
            actions = actions.push(control(
                state,
                s,
                "Cancel request",
                Action::Cancel,
            ));
        } else {
            actions = actions.push(control(
                state,
                s,
                "Different pair",
                Action::Request(Operation::Different),
            ));
            if !rejected {
                actions = actions.push(control(
                    state,
                    s,
                    "Reject connection",
                    Action::Reject,
                ));
            }
            if s.status == Status::Failed {
                actions =
                    actions.push(control(state, s, "Try again", Action::Retry));
            }
        }
        let status = match s.status {
            Status::Pending => "Finding a connection…",
            Status::Failed => "Request failed. Your pair is still here.",
            Status::Exhausted => "No other connection in this preview.",
            Status::Idle => {
                if rejected {
                    "Connection set aside. Both titles remain available."
                } else {
                    ""
                }
            }
        };
        let mut explanation = column![
            text(if rejected {
                "Connection set aside"
            } else {
                "Proposed connection"
            })
            .size(sizes.font.small)
            .font(EMPHASIS)
            .color(accent(state)),
            text(&pair.heading).size(sizes.font.title).font(EMPHASIS),
            text(&pair.premise)
                .size(sizes.font.body)
                .font(Font::DEFAULT),
        ]
        .spacing(sizes.spacing.xs);
        if !status.is_empty() {
            explanation = explanation.push(
                text(status)
                    .size(sizes.font.caption)
                    .font(Font::DEFAULT)
                    .color(accent(state)),
            );
        }
        let connection = container(
            column![explanation, actions.wrap()].spacing(sizes.spacing.sm),
        )
        .padding(sizes.spacing.md)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Color::from_rgba8(10, 26, 35, 0.78).into()),
            border: iced::Border {
                color: Color::from_rgba8(121, 177, 184, 0.25),
                width: 1.0,
                ..Default::default()
            },
            ..Default::default()
        });
        let review = row![
            text("Preview outcome")
                .size(sizes.font.small)
                .font(Font::DEFAULT)
                .color(secondary(state)),
            control(state, s, "Normal", Action::SetOutcome(Outcome::Normal)),
            control(state, s, "Failure", Action::SetOutcome(Outcome::Failure)),
            control(
                state,
                s,
                "No alternative",
                Action::SetOutcome(Outcome::Exhausted)
            )
        ]
        .spacing(sizes.spacing.sm)
        .align_y(iced::Alignment::Center)
        .wrap();
        let narrow = state.window_size.width < 580.0 * sizes.scale;
        let works: Element<'a, DomainMessage> =
            if state.window_size.width < 1100.0 * sizes.scale {
                column![
                    work(state, s, left, true, narrow),
                    work(state, s, right, false, narrow)
                ]
                .spacing(sizes.spacing.md)
                .into()
            } else {
                row![
                    work(state, s, left, true, false),
                    work(state, s, right, false, false)
                ]
                .spacing(sizes.spacing.md)
                .into()
            };
        let background = token_color(
            state,
            "color.background",
            Color::from_rgb8(16, 18, 24),
        );
        let foreground = token_color(
            state,
            "color.text.primary",
            Color::from_rgb8(242, 245, 247),
        );
        let comparison = container(
            scrollable(
                container(
                    column![
                        row![
                            text("Unexpected connection")
                                .size(sizes.font.title)
                                .font(EMPHASIS),
                            text("From your library")
                                .size(sizes.font.caption)
                                .font(Font::DEFAULT)
                                .color(secondary(state))
                        ]
                        .spacing(sizes.spacing.md)
                        .align_y(iced::Alignment::Center)
                        .wrap(),
                        works,
                        connection,
                        receipts(state, s),
                        container(review)
                            .padding([sizes.spacing.xs, sizes.spacing.sm])
                            .width(Length::Fill)
                            .style(panel(Color::from_rgba8(8, 17, 24, 0.65)))
                    ]
                    .spacing(sizes.spacing.md),
                )
                .padding(sizes.spacing.md)
                .width(Length::Fill),
            )
            .height(Length::Fill),
        )
        .height(Length::Fill)
        .width(Length::Fill)
        .style(move |_| container::Style {
            text_color: Some(foreground),
            background: Some(Background::Gradient(
                iced::gradient::Linear::new(iced::Radians(1.0))
                    .add_stop(0.0, Color::from_rgb8(35, 51, 64))
                    .add_stop(0.52, Color::from_rgb8(19, 48, 54))
                    .add_stop(1.0, background)
                    .into(),
            )),
            ..Default::default()
        })
        .into();
        return input::scope(
            comparison,
            state.design_preview.as_ref().unwrap().generation,
            !state.domains.ui.state.collection_save.visible
                && !state.domains.search.state.presentation.is_open()
                && state
                    .domains
                    .ui
                    .state
                    .library_maintenance_confirmation
                    .is_none(),
        );
    }
    let mut bar = row![].spacing(12).align_y(iced::Alignment::Center);
    if s.route == Route::Inspect {
        // Keep the real detail/season/episode hierarchy and its own Save overlay.
        bar = bar.push(control(state, s, "Back to pair", Action::Return));
    } else if matches!(state.domains.ui.state.view, ViewState::Library) {
        if s.current.is_some() {
            bar = bar.push(control(state, s, "Resume pair", Action::Resume));
        } else if state.domains.ui.state.scope == Scope::Home {
            bar = bar.push(control(
                state,
                s,
                if s.pending.is_some() {
                    "Cancel request"
                } else {
                    "Unexpected connection"
                },
                if s.pending.is_some() {
                    Action::Cancel
                } else {
                    Action::Begin
                },
            ));
            if s.pending.is_some() {
                bar = bar.push(
                    text("Finding a connection…")
                        .size(sizes.font.caption)
                        .font(Font::DEFAULT),
                );
            }
            if s.status == Status::Failed {
                bar = bar.push(
                    text("Request failed. Try again.")
                        .size(sizes.font.caption)
                        .font(Font::DEFAULT),
                );
            }
            if s.status == Status::Exhausted {
                bar = bar.push(
                    text("No connection in this preview.")
                        .size(sizes.font.caption)
                        .font(Font::DEFAULT),
                );
            }
        }
    } else {
        return content;
    }
    column![
        container(column![bar, receipts(state, s)].spacing(4))
            .padding([8, 16])
            .width(Length::Fill)
            .style(panel(Color::from_rgb8(25, 39, 42))),
        content
    ]
    .height(Length::Fill)
    .into()
}
