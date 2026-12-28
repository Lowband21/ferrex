//! Why a title was picked. The reasons open over its card, from a corner of
//! the artwork, as long as the pointer or the keyboard stays with them. They
//! can be pinned.
mod focus;
mod overlay;

use crate::domains::ui::views::components::metadata;
use crate::{
    common::messages::DomainMessage,
    domains::ui::exploration::{
        self,
        presentation::{
            self,
            why::{self, WhyAction, WhySurface, WhyTarget},
        },
    },
    state::State,
};
use ferrex_core::api::types::semantic_discovery::DiscoveryRationaleBasis;
use ferrex_model::MediaID;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, height, label, on_picture,
    paint::{Edges, Paint, Side},
    press, prose, scroll, space, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding, Size,
    widget::{
        Column, Id, Row, Space, column, container, mouse_area, responsive,
        stack,
    },
};

/// The most room in units that the reasons take. What is longer scrolls.
const PANEL: Size = Size::new(390.0, 430.0);

pub fn trigger_id(target: &WhyTarget) -> Id {
    native_id(target, "trigger")
}

pub fn panel_id(target: &WhyTarget) -> Id {
    native_id(target, "panel")
}

pub fn close_id(target: &WhyTarget) -> Id {
    native_id(target, "close")
}

fn native_id(target: &WhyTarget, suffix: &str) -> Id {
    Id::from(format!(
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

/// Tells whether the pointer or the keyboard is on the way to the reasons or
/// inside them. They stay open while it is on either.
fn watched<'a>(
    content: impl Into<Element<'a, DomainMessage>>,
    target: &WhyTarget,
    surface: WhySurface,
) -> Element<'a, DomainMessage> {
    let pointer =
        |inside| intent(target, WhyAction::Pointer { surface, inside });
    mouse_area(focus::probe(content.into(), target, surface))
        .on_enter(pointer(true))
        .on_exit(pointer(false))
        .into()
}

/// A card of a title, with the way to its reasons in a corner. A pick has the
/// estimate of the model in the other one.
pub fn card<'a>(
    state: &'a State,
    media_id: MediaID,
    content: Element<'a, DomainMessage>,
    scale: f32,
) -> Element<'a, DomainMessage> {
    let Some(target) = why::target(state, media_id) else {
        return content;
    };
    let kit = Kit::new(scale);
    let evidence = why::evidence_for_target(state, &target);
    let estimate = evidence
        .filter(|evidence| evidence.primary_choice)
        .and_then(|evidence| evidence.estimated_fit);
    let estimate = estimate.map(|fit| {
        // An artwork may lie behind it.
        let paint =
            Paint::fill(tone::canvas()).edges(Edges::all(tone::seam_strong()));
        let words = label(&kit, estimated(fit)).size(Type::Small);
        surface(paint, words.ink(Ink::Live))
            .height(kit.px(height::CONTROL))
            .padding(kit.pad(0.0, space::GAP))
            .align_y(Alignment::Center)
    });
    // The reasons open there and begin with these words, so that they need no
    // hint.
    let words = format!("Why {}?", title(state, &target));
    let sign = on_picture(&kit, Icon::CircleQuestionMark, words);
    let trigger = press(&kit, sign, |_| Paint::none())
        .id(trigger_id(&target))
        .on_press(intent(&target, WhyAction::TogglePinned));
    // The sign has room of its own around it.
    let edge = Padding::new(kit.px(space::SMALL)).left(kit.px(space::GAP));
    let corners = Row::new()
        .push(estimate)
        .push(Space::new().width(Length::Fill))
        .push(watched(trigger, &target, WhySurface::Trigger))
        .align_y(Alignment::Center)
        .padding(edge);
    let underlay = stack![content, corners].into();
    let open = state.domains.ui.state.exploration.presentation.why.target()
        == Some(&target);
    let popup = open.then(|| panel(state, &target, &kit));
    Element::new(overlay::CardWhy {
        underlay,
        popup,
        target,
        scale,
    })
}

fn estimated(fit: f64) -> String {
    format!("{:.0}% estimated fit", fit * 100.0)
}

fn title(state: &State, target: &WhyTarget) -> String {
    let e = &state.domains.ui.state.exploration;
    let proposal = e.displayed().and_then(|op| op.record.proposal.as_ref());
    let pick = proposal.and_then(|proposal| {
        let mut choices = proposal.choices.iter();
        choices.find(|choice| choice.media_id == target.media_id)
    });
    let other = || {
        e.displayed_considered_card(target.media_id)
            .map(|card| card.title.clone())
    };
    pick.map(|choice| choice.title.clone())
        .or_else(other)
        .unwrap_or_else(|| "this title".into())
}

fn panel<'a>(
    state: &'a State,
    target: &WhyTarget,
    kit: &Kit,
) -> Element<'a, DomainMessage> {
    let (target, kit) = (target.clone(), *kit);
    responsive(move |room| {
        let title = title(state, &target);
        // A bar has room for a short name only.
        let short = room.width >= kit.px(340.0) && title.chars().count() <= 24;
        reasons(state, &target, &kit, title, short)
    })
    .width(kit.px(PANEL.width))
    .height(Length::Shrink)
    .into()
}

fn reasons<'a>(
    state: &State,
    target: &WhyTarget,
    kit: &Kit,
    title: String,
    short: bool,
) -> Element<'a, DomainMessage> {
    let pinned = state.domains.ui.state.exploration.presentation.why.pinned();
    let (word, does, sign) = if pinned {
        ("Unpin", "Unpin explanation", Icon::PinOff)
    } else {
        ("Pin", "Pin explanation", Icon::Pin)
    };
    let pin = action(kit, word)
        .icon(sign)
        .named(does)
        .explained(does)
        .id(native_id(target, "pin"))
        .on_press(intent(target, WhyAction::TogglePinned));
    let close = action(kit, "Close explanation")
        .only_icon(Icon::X)
        .id(close_id(target))
        .on_press(intent(target, WhyAction::Close));
    let (name, above) = if short {
        (format!("Why {title}?"), None)
    } else {
        ("Why".to_owned(), Some(title))
    };
    let above = above.map(|title| prose(kit, title, Type::Heading, Ink::Text));
    let head = bar(kit, name).action(pin).action(close);
    let words = Column::new()
        .push(above)
        .extend(evidence(state, target, kit))
        .width(Length::Fill)
        .spacing(kit.px(space::GAP))
        .padding(kit.pad(14.0, space::EDGE));
    let words = scroll(kit, words).height(Length::Shrink);
    let line = if pinned {
        kit.mark()
    } else {
        tone::seam_strong()
    };
    let paint = Paint::fill(tone::raised()).text(kit.ink(Ink::Text));
    let panel = surface(paint, column![head, words])
        .width(Length::Fill)
        .padding(1.0)
        .outline(line)
        .floats(kit.px(12.0));
    let panel = container(panel)
        .width(kit.px(PANEL.width))
        .max_height(kit.px(PANEL.height))
        .id(panel_id(target));
    watched(panel, target, WhySurface::Popover)
}

/// What is known about the choice: what the model says, what the catalog
/// says, and how certain it is.
fn evidence<'a>(
    state: &State,
    target: &WhyTarget,
    kit: &Kit,
) -> Vec<Element<'a, DomainMessage>> {
    let Some(evidence) = why::evidence_for_target(state, target) else {
        return Vec::new();
    };
    let mut lines: Vec<Element<'a, DomainMessage>> = Vec::new();
    if let Some(rationale) = evidence.rationale {
        let words = rationale.text.clone();
        lines.push(metadata::explanation(kit, words));
        let known = DiscoveryRationaleBasis::ModelKnowledge;
        if rationale.basis.contains(&known) {
            let words = "Includes model knowledge";
            lines.push(metadata::facts(
                kit,
                [metadata::fact(Icon::Sparkles, words)],
            ));
        }
    } else if evidence.estimated_fit.is_none()
        && evidence.catalog_facts.is_empty()
    {
        let words = "No explanation was supplied for this title.";
        lines.push(metadata::explanation(kit, words));
    }
    let facts = catalog(state, target, evidence.catalog_facts);
    lines.push(section(kit, "Catalog", metadata::facts(kit, facts)));
    let caveat = evidence
        .rationale
        .and_then(|rationale| rationale.caveat.clone())
        .filter(|caveat| !caveat.trim().is_empty());
    let caveat = caveat.or_else(|| {
        let words = "The available evidence is uncertain.";
        (evidence.uncertain == Some(true)).then(|| words.to_owned())
    });
    if let Some(caveat) = caveat {
        let text = prose(kit, caveat, Type::Body, Ink::Soft);
        lines.push(section(kit, "Uncertainty", text.into()));
    }
    if let Some(fit) = evidence.estimated_fit {
        let words = estimated(fit);
        lines.push(metadata::facts(
            kit,
            [metadata::fact(Icon::Gauge, words).active()],
        ));
    }
    lines
}

/// What the catalog knows about the title, beginning with its kind.
fn catalog(
    state: &State,
    target: &WhyTarget,
    facts: &[String],
) -> Vec<metadata::Fact> {
    let kind = match target.media_id {
        MediaID::Movie(_) => "Movie",
        MediaID::Series(_) => "Series",
        _ => "Title",
    };
    let mut results = state.domains.search.state.results.iter();
    let row = results
        .find(|row| exploration::row_id(state, row) == Some(target.media_id));
    let subtitle = row
        .and_then(|row| row.subtitle.as_deref())
        .map(str::trim)
        .filter(|words| !words.is_empty() && !words.eq_ignore_ascii_case(kind));
    let named = |fact: &String| -> Option<i32> {
        fact.strip_prefix("Year: ")?.parse().ok()
    };
    let year = row
        .and_then(|row| row.year)
        .filter(|_| subtitle.is_none())
        .filter(|year| !facts.iter().any(|fact| named(fact) == Some(*year)));
    let mut details = vec![
        metadata::fact(metadata::media_icon(target.media_id), kind).primary(),
    ];
    if let Some(subtitle) = subtitle {
        details.push(metadata::fact(Icon::Info, subtitle));
    }
    if let Some(year) = year {
        details.push(metadata::fact(Icon::Calendar, year.to_string()));
    }
    for value in facts {
        let item = if let Some(year) = named(value) {
            metadata::fact(Icon::Calendar, year.to_string())
        } else if let Some(genre) =
            value.strip_prefix("Genre: ").filter(|s| !s.is_empty())
        {
            metadata::fact(Icon::Tag, genre)
        } else {
            metadata::fact(Icon::Info, value)
        };
        details.push(item);
    }
    details
}

fn section<'a>(
    kit: &Kit,
    name: &'static str,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let words =
        column![label(kit, name).size(Type::Small).ink(Ink::Dim), content,];
    surface(Paint::none(), words.spacing(kit.px(space::TINY)))
        .width(Length::Fill)
        .padding(Padding::ZERO.top(kit.px(space::GAP)))
        .edge(Side::Top, tone::seam())
        .into()
}
