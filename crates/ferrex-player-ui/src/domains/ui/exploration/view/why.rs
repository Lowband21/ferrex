//! Approved 057 card corners and a feature-local, content-sized Why overlay.
use crate::domains::ui::views::components::primitives::hint_tooltip;
mod focus;
mod overlay;

use super::{FOCUS, INK, MUTED, WHITE, text};
use crate::{
    common::{messages::DomainMessage, ui_utils::icon_text_with_size},
    domains::ui::{
        exploration::{
            self,
            presentation::{
                self,
                why::{self, WhyAction, WhySurface, WhyTarget},
            },
        },
        views::components::primitives::PinnedPanel,
        widgets::keyboard_action::keyboard_action_with_id,
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use ferrex_model::MediaID;
use iced::{
    Alignment, Border, Color, Element, Length, Shadow, Vector,
    widget::{
        Space, button, column, container, mouse_area, responsive, row,
        scrollable, stack, tooltip,
    },
};
use lucide_icons::Icon;

pub fn trigger_id(target: &WhyTarget) -> iced::widget::Id {
    native_id(target, "trigger")
}
pub fn panel_id(target: &WhyTarget) -> iced::widget::Id {
    native_id(target, "panel")
}
pub fn close_id(target: &WhyTarget) -> iced::widget::Id {
    native_id(target, "close")
}
fn native_id(target: &WhyTarget, suffix: &str) -> iced::widget::Id {
    iced::widget::Id::from(format!(
        "discovery-why:{suffix}:{}:{}:{}:{}:{:?}",
        target.binding.run.session.session_id,
        target.binding.run.run_id,
        target.media_id,
        target.binding.proposal_revision,
        target.binding.evidence_revision
    ))
}
fn intent(target: &WhyTarget, action: WhyAction) -> DomainMessage {
    exploration::message(exploration::Message::Presentation(
        presentation::Message::Why {
            target: target.clone(),
            action,
        },
    ))
}

/// Foundation calls this only for the approved desktop Discovery card branch.
pub fn card<'a>(
    state: &'a State,
    media_id: MediaID,
    content: Element<'a, DomainMessage>,
    scale: f32,
) -> Element<'a, DomainMessage> {
    let Some(target) = why::target(state, media_id) else {
        return content;
    };
    let surfaces =
        SurfaceTokens::from_sizes(&state.domains.ui.state.size_provider);
    let evidence = why::evidence_for_target(state, &target);
    let estimate = evidence
        .filter(|e| e.primary_choice)
        .and_then(|e| e.estimated_fit);
    let title = title(state, &target);
    let action = intent(&target, WhyAction::TogglePinned);
    let trigger = control(
        state,
        &target,
        Icon::CircleQuestionMark,
        None,
        format!("Why {title}?"),
        trigger_id(&target),
        action,
        scale,
    );
    let trigger = focus::probe(trigger, &target, WhySurface::Trigger);
    let trigger = mouse_area(trigger)
        .on_enter(intent(
            &target,
            WhyAction::Pointer {
                surface: WhySurface::Trigger,
                inside: true,
            },
        ))
        .on_exit(intent(
            &target,
            WhyAction::Pointer {
                surface: WhySurface::Trigger,
                inside: false,
            },
        ));
    let mut corners = row![];
    if let Some(probability) = estimate {
        let fit = format!("{:.0}% estimated fit", probability * 100.0);
        corners = corners.push(
            container(
                row![
                    icon_text_with_size(Icon::Info, 16.0 * scale),
                    text(fit).size(14.0 * scale)
                ]
                .spacing(8.0 * scale)
                .align_y(Alignment::Center),
            )
            .padding([0.0, 12.0 * scale])
            .height(44.0 * scale)
            .center_y(44.0 * scale)
            .style(move |_| corner(surfaces, scale)),
        );
    }
    let corners =
        container(corners.push(Space::new().width(Length::Fill)).push(trigger))
            .padding(16.0 * scale)
            .width(Length::Fill);
    let underlay = stack![content, corners].into();
    let active = state.domains.ui.state.exploration.presentation.why.target()
        == Some(&target);
    let popup = active.then(|| panel(state, &target, scale));
    Element::new(overlay::CardWhy {
        underlay,
        popup,
        target,
        scale,
    })
}

fn corner(surfaces: SurfaceTokens, scale: f32) -> container::Style {
    container::Style {
        background: Some(
            surfaces.surface(Color::from_rgba8(10, 23, 30, 0.91)).into(),
        ),
        text_color: Some(surfaces.secondary(MUTED)),
        border: Border {
            color: surfaces.border(Color::from_rgb8(56, 80, 90)),
            width: scale,
            radius: (4.0 * scale).into(),
        },
        ..Default::default()
    }
}
fn control<'a>(
    state: &State,
    target: &WhyTarget,
    icon: Icon,
    label: Option<&str>,
    accessible: String,
    id: iced::widget::Id,
    action: DomainMessage,
    scale: f32,
) -> Element<'a, DomainMessage> {
    let surfaces =
        SurfaceTokens::from_sizes(&state.domains.ui.state.size_provider);
    let mut copy = row![icon_text_with_size(icon, 20.0 * scale)]
        .spacing(8.0 * scale)
        .align_y(Alignment::Center);
    if let Some(label) = label {
        copy = copy.push(text(label.to_owned()).size(14.0 * scale));
    }
    let selected = state.domains.ui.state.exploration.presentation.why.target()
        == Some(target)
        && state.domains.ui.state.exploration.presentation.why.pinned()
        && !matches!(icon, Icon::X);
    let button = button(container(copy).center_y(44.0 * scale))
        .padding([0.0, 12.0 * scale])
        .height(44.0 * scale)
        .on_press(action.clone())
        .style(move |_, status| {
            let hot = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            button::Style {
                background: Some(
                    surfaces
                        .surface(if hot || selected {
                            Color::from_rgb8(26, 53, 63)
                        } else {
                            Color::from_rgba8(10, 23, 30, 0.91)
                        })
                        .into(),
                ),
                text_color: surfaces.primary(WHITE),
                border: Border {
                    color: surfaces.border(Color::from_rgb8(56, 80, 90)),
                    width: scale,
                    radius: (4.0 * scale).into(),
                },
                ..Default::default()
            }
        });
    hint_tooltip(
        keyboard_action_with_id(button, action, scale, id),
        text(accessible).size(13.0 * scale),
        tooltip::Position::Bottom,
        scale,
    )
    .into()
}
fn title(state: &State, target: &WhyTarget) -> String {
    state
        .domains
        .ui
        .state
        .exploration
        .displayed()
        .and_then(|op| op.record.proposal.as_ref())
        .and_then(|p| p.choices.iter().find(|c| c.media_id == target.media_id))
        .map(|c| c.title.clone())
        .or_else(|| {
            state
                .domains
                .ui
                .state
                .exploration
                .displayed_considered_card(target.media_id)
                .map(|c| c.title.clone())
        })
        .unwrap_or_else(|| "this title".into())
}
fn panel<'a>(
    state: &'a State,
    target: &WhyTarget,
    scale: f32,
) -> Element<'a, DomainMessage> {
    let target = target.clone();
    responsive(move |bounds| {
        let compact = bounds.width < 340.0 * scale
            || title(state, &target).chars().count() > 24;
        panel_content(state, &target, scale, compact)
    })
    .width(390.0 * scale)
    .height(Length::Shrink)
    .into()
}
fn panel_content<'a>(
    state: &State,
    target: &WhyTarget,
    scale: f32,
    compact: bool,
) -> Element<'a, DomainMessage> {
    let evidence = why::evidence_for_target(state, target)
        .expect("qualified active target");
    let surfaces =
        SurfaceTokens::from_sizes(&state.domains.ui.state.size_provider);
    let pinned = state.domains.ui.state.exploration.presentation.why.pinned();
    let title = title(state, target);
    let pin = control(
        state,
        target,
        Icon::Pin,
        Some(if pinned { "Unpin" } else { "Pin" }),
        if pinned {
            "Unpin explanation"
        } else {
            "Pin explanation"
        }
        .into(),
        native_id(target, "pin"),
        intent(target, WhyAction::TogglePinned),
        scale,
    );
    let close = control(
        state,
        target,
        Icon::X,
        None,
        "Close explanation".into(),
        close_id(target),
        intent(target, WhyAction::Close),
        scale,
    );
    let header = row![
        text(if compact {
            "Why".into()
        } else {
            format!("Why {title}?")
        })
        .size(20.0 * scale)
        .width(Length::Fill),
        pin,
        close
    ]
    .spacing(8.0 * scale)
    .align_y(Alignment::Center);
    let mut body = column![].spacing(14.0 * scale).width(Length::Fill);
    if compact {
        body = body.push(text(title).size(20.0 * scale));
    }
    if let Some(rationale) = evidence.rationale {
        body = body.push(text(rationale.text.clone()).size(15.0 * scale));
        if rationale.basis.contains(&ferrex_core::api::types::semantic_discovery::DiscoveryRationaleBasis::ModelKnowledge) {
            body = body.push(text("Includes model knowledge").size(14.0 * scale).color(surfaces.secondary(MUTED)));
        }
    } else if evidence.estimated_fit.is_none()
        && evidence.catalog_facts.is_empty()
    {
        body = body.push(
            text("No explanation was supplied for this title.")
                .size(15.0 * scale)
                .color(surfaces.secondary(MUTED)),
        );
    }
    let row = state
        .domains
        .search
        .state
        .results
        .iter()
        .find(|r| exploration::row_id(state, r) == Some(target.media_id));
    let kind = match target.media_id {
        MediaID::Movie(_) => "Movie",
        MediaID::Series(_) => "Series",
        _ => "Title",
    };
    let mut catalog = kind.to_owned();
    if let Some(subtitle) = row
        .and_then(|r| r.subtitle.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(kind))
    {
        catalog.push_str(" · ");
        catalog.push_str(subtitle);
    } else if let Some(year) = row.and_then(|r| r.year)
        && !evidence.catalog_facts.iter().any(|fact| {
            fact.strip_prefix("Year: ").and_then(|s| s.parse().ok())
                == Some(year)
        })
    {
        catalog.push_str(&format!(" · {year}"));
    }
    if !evidence.catalog_facts.is_empty() {
        catalog.push_str(" · ");
        catalog.push_str(&evidence.catalog_facts.join(" · "));
    }
    body = body.push(section("Catalog", catalog, scale, surfaces));
    if let Some(caveat) = evidence
        .rationale
        .and_then(|r| r.caveat.as_deref())
        .filter(|c| !c.trim().is_empty())
    {
        body = body.push(section(
            "Uncertainty",
            caveat.to_owned(),
            scale,
            surfaces,
        ));
    } else if evidence.uncertain == Some(true) {
        body = body.push(section(
            "Uncertainty",
            "The available evidence is uncertain.".into(),
            scale,
            surfaces,
        ));
    }
    if let Some(fit) = evidence.estimated_fit {
        body = body.push(
            text(format!("{:.0}% estimated fit", fit * 100.0))
                .size(14.0 * scale)
                .color(surfaces.focus(FOCUS)),
        );
    }
    let panel = container(
        PinnedPanel::new(
            scrollable(body).height(Length::Shrink),
            Space::new().height(0),
        )
        .header(
            container(header).padding(iced::Padding::ZERO.bottom(14.0 * scale)),
        ),
    )
    .padding(18.0 * scale)
    .width(390.0 * scale)
    .max_height(430.0 * scale)
    .id(panel_id(target))
    .style(move |_| container::Style {
        background: Some(surfaces.surface(Color::from_rgb8(19, 33, 40)).into()),
        text_color: Some(surfaces.primary(WHITE)),
        border: Border {
            color: surfaces.focus(FOCUS),
            width: scale,
            radius: (4.0 * scale).into(),
        },
        shadow: Shadow {
            color: INK.scale_alpha(0.6),
            offset: Vector::new(0.0, 12.0 * scale),
            blur_radius: 40.0 * scale,
        },
        ..Default::default()
    });
    let panel = focus::probe(panel.into(), target, WhySurface::Popover);
    mouse_area(panel)
        .on_enter(intent(
            target,
            WhyAction::Pointer {
                surface: WhySurface::Popover,
                inside: true,
            },
        ))
        .on_exit(intent(
            target,
            WhyAction::Pointer {
                surface: WhySurface::Popover,
                inside: false,
            },
        ))
        .into()
}
fn section<'a>(
    label: &str,
    copy: String,
    scale: f32,
    surfaces: SurfaceTokens,
) -> Element<'a, DomainMessage> {
    column![
        container(Space::new().height(scale))
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(
                    surfaces.border(Color::from_rgb8(56, 80, 90)).into()
                ),
                ..Default::default()
            }),
        text(label.to_owned())
            .size(14.0 * scale)
            .color(surfaces.secondary(MUTED)),
        text(copy).size(15.0 * scale)
    ]
    .spacing(8.0 * scale)
    .into()
}
