use super::{
    page::{Card, Section},
    *,
};
use crate::{
    common::ui_utils::lucide_font,
    domains::ui::{
        theme::Scrollable,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        },
        widgets::optional_modal_scope,
    },
};
use ferrex_player_kit::{
    Ink, Kit, attention, field, height, loading, on_picture,
    paint::{Mark, Paint, Side},
    space, surface, tone, word,
};
use iced::{
    Alignment, Border, Color, Element, Length,
    font::Weight,
    keyboard::{self, key::Named},
    widget::{Row, Space, button, column, container, row, scrollable, text},
};
use lucide_icons::Icon;

mod cards;
mod controls;
use controls::{buttons, control};

const INK: Color = word::TEXT;
const MUTED: Color = word::SOFT;

/// What shows a connection takes the accent that somebody chose.
fn live() -> Color {
    Kit::new(1.).ink(Ink::Live)
}

fn icon_text_with_size<'a>(icon: Icon, size: f32) -> iced::widget::Text<'a> {
    text(icon.unicode()).font(lucide_font()).size(size)
}

fn bold() -> iced::Font {
    Kit::font(Weight::Semibold)
}

fn body(label: &str, size: f32) -> iced::widget::Text<'_> {
    text(label)
        .font(Kit::font(Weight::Normal))
        .size(size)
        .shaping(text::Shaping::Advanced)
}

fn label_text(label: &str, size: f32) -> iced::widget::Text<'_> {
    body(label, size).font(bold())
}

/// A line or a block in one color.
fn rule<'a>(
    width: impl Into<Length>,
    height: impl Into<Length>,
    color: Color,
) -> Element<'a, UiMessage> {
    surface(Paint::fill(color), Space::new())
        .width(width)
        .height(height)
        .into()
}

/// The ground of initials, of the number of a step and of the back of a poster.
fn plate(selected: bool) -> container::Style {
    container::Style {
        background: Some(tone::RAISED.into()),
        border: Border {
            color: if selected { live() } else { tone::SEAM_STRONG },
            width: 1.,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn scale(state: &State) -> f32 {
    let base = state.domains.ui.state.size_provider.scale;
    let tv = state.interface_mode.is_tenfoot();
    // At 720p keep the actions below the covers and both ends of a short
    // credit path in view. Respect larger text settings and allow scrolling.
    let preferred = if tv {
        (base * 1.45).min((state.window_size.height / 566.).max(base * 1.25))
    } else {
        base
    };
    preferred
        .min(state.window_size.width / if tv { 762. } else { 358. })
        .max(0.65)
}

pub(super) fn wide(state: &State, p: &Panel) -> bool {
    !p.page.sections.is_empty()
        && state.window_size.width >= 740. * scale(state)
}

fn progress(start: Instant) -> f32 {
    let t = (start.elapsed().as_secs_f32() / 0.28).min(1.);
    t * t * (3. - 2. * t)
}

fn kind(k: ConnectionKind) -> &'static str {
    match k {
        ConnectionKind::Credits => "CREDITS",
        ConnectionKind::Similarity => "SUGGESTIONS",
        ConnectionKind::Shared => "IN COMMON",
        ConnectionKind::Path => "CREDIT PATH",
        ConnectionKind::Choice => "CHOICES",
        ConnectionKind::Interest => "FOLLOWING",
    }
}

fn keyboard<'a>(
    state: &State,
    p: &Panel,
    current: usize,
    s: f32,
) -> Element<'a, UiMessage> {
    let typed = text(format!("{}▏", p.query))
        .color(INK)
        .size(20. * s)
        .shaping(text::Shaping::Advanced);
    let typed = surface(Paint::well(), typed)
        .padding([8. * s, 12. * s])
        .width(Length::Fill)
        .outline(tone::SEAM_STRONG);
    let mut grid = column![typed].spacing(8. * s);
    for r in 0..4 {
        let mut keys = row![].spacing(5. * s);
        for col in 0..10 {
            let i = r * 10 + col;
            keys = keys.push(
                controls::key(
                    state,
                    KEYS[i],
                    current == i,
                    Message::Key(p.nonce, i),
                    s,
                )
                .width(Length::FillPortion(1))
                .padding(7. * s),
            );
        }
        grid = grid.push(keys);
    }
    grid.push(
        text("Press Back to keep typing in the search field.")
            .color(word::DIM)
            .size(14. * s),
    )
    .padding([20. * s, 0.])
    .into()
}

fn origin<'a>(
    state: &State,
    p: &'a Panel,
    s: f32,
    wide: bool,
) -> Element<'a, UiMessage> {
    let page = &p.page;
    let kit = Kit::new(s);
    let related = page.related();
    let mut title = column![].width(Length::Fill).spacing(7. * s);
    if related {
        title =
            title.push(label_text("What to watch after", 16. * s).color(MUTED));
    }
    title = title.push(
        label_text(&page.title, if wide { 35. } else { 28. } * s).color(INK),
    );
    if !related && !page.detail.is_empty() {
        title = title.push(body(&page.detail, 16. * s).color(MUTED));
    }
    let mut header = row![].spacing(14. * s).align_y(Alignment::Center);
    if let Some(cover) = cards::origin_cover(state, p, s) {
        header = header.push(cover);
    }
    let mut body = column![header.push(title)]
        .width(Length::Fill)
        .spacing(9. * s);
    if let Some(notice) = &page.notice {
        body = body.push(attention(&kit, notice, ""));
    }
    if let Some(hint) = &page.hint {
        let nonce = p.nonce;
        body = body.push(
            field::text(&kit, &p.query)
                .icon(Icon::Search)
                .placeholder(hint)
                .id(Id::new(FIELD))
                .width(Length::Fill)
                .on_input(move |value| Message::Type(nonce, value).into())
                .on_submit(Message::Submit(nonce).into()),
        );
    }
    if !wide && !page.actions.is_empty() {
        body = body.push(buttons(state, p, page.actions.clone(), s));
    }
    let edge = space::EDGE * s;
    let body = container(body).width(Length::Fill).padding(iced::Padding {
        top: 20. * s,
        right: edge,
        bottom: 10. * s,
        left: edge,
    });
    if !wide {
        return body.into();
    }
    // The rows below reach both edges of their pane, and so do the lines
    // between their groups.
    let mut index = column![body].width(Length::Fill);
    for i in page.actions.clone() {
        index = index.push(control(state, p, i, s, true));
    }
    let group = |words: iced::widget::Text<'a>| {
        column![
            Space::new().height(12. * s),
            rule(Length::Fill, 1., tone::SEAM),
            container(words).padding([12. * s, edge])
        ]
    };
    if page.sections.iter().any(|g| g.selector.is_some()) {
        index = index.push(group(
            text(format!("CONNECTIONS   /   {:02}", page.sections.len()))
                .font(bold())
                .size(13. * s)
                .color(word::DIM),
        ));
        for section in &page.sections {
            if let Some(i) = section.selector {
                index = index.push(control(state, p, i, s, true));
            }
        }
    }
    if let [section] = page.sections.as_slice()
        && section.kind == ConnectionKind::Path
        && !section.detail.is_empty()
    {
        let detail = self::body(&section.detail, 15. * s).color(MUTED);
        index = index.push(group(detail));
    }
    index
        .padding(iced::Padding::default().bottom(24. * s))
        .into()
}

fn results<'a>(state: &State, p: &'a Panel, s: f32) -> Element<'a, UiMessage> {
    let wide = wide(state, p);
    let mut body = column![].width(Length::Fill).spacing(24. * s);
    for (index, section) in p.page.sections.iter().enumerate() {
        if wide && section.selector.is_some() && index != p.trail.section {
            continue;
        }
        body = body.push(cards::chapter(state, p, index, section, s));
    }
    if !p.page.coverage.is_empty() {
        body = body.push(
            column![
                rule(Length::Fill, 1., tone::SEAM),
                self::body(&p.page.coverage, 14. * s).color(word::DIM)
            ]
            .spacing(9. * s),
        );
    }
    // Constant total inset keeps line breaks and hit areas stable during travel.
    let shift = if let Some((start, Motion::Travel { back })) = p.motion {
        (1. - progress(start)) * if back { -10. } else { 10. }
    } else {
        0.
    };
    let body = body.padding(iced::Padding {
        left: (space::EDGE + shift) * s,
        right: (space::EDGE - shift) * s,
        top: if wide { 20. } else { 8. } * s,
        bottom: 24. * s,
    });
    if wide {
        row![
            scrollable(origin(state, p, s, true))
                .id(Id::from(INDEX_SCROLL))
                .height(Length::Fill)
                .width(Length::FillPortion(34))
                .style(Scrollable::style()),
            rule(1., Length::Fill, tone::SEAM),
            scrollable(body)
                .id(Id::from(SCROLL))
                .height(Length::Fill)
                .width(Length::FillPortion(66))
                .style(Scrollable::style()),
        ]
        .into()
    } else {
        scrollable(column![origin(state, p, s, false), body].spacing(8. * s))
            .id(Id::from(SCROLL))
            .height(Length::Fill)
            .width(Length::Fill)
            .style(Scrollable::style())
            .into()
    }
}

pub(super) fn backdrop_request(
    state: &State,
    trail: &Trail,
) -> Option<ferrex_core::player_prelude::ImageRequest> {
    use ferrex_core::player_prelude::{
        ImageRequest, Priority, TheaterPlateViewport,
        theater_plate_backdrop_size_for_viewport,
    };
    let viewport = TheaterPlateViewport::from_logical_size(
        state.window_size.width,
        state.window_size.height,
    );
    Some(
        ImageRequest::new(
            trail.backdrop?,
            theater_plate_backdrop_size_for_viewport(viewport),
        )
        .with_priority(Priority::Visible),
    )
}

// One light source for the entire page. Prefer the starting title's actual
// backdrop. Use only colour from a poster so its lettering never repeats.
fn stage<'a>(
    state: &State,
    p: &Panel,
    content: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    use iced::widget::{image, stack};
    let art = backdrop_request(state, &p.trail)
        .filter(|_| p.show_artwork())
        .and_then(|request| state.image_service.get(&request));
    let veil = if art.is_some() { 0.8 } else { 0.72 };
    let mut scene = stack![
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(
                    iced::gradient::Linear::new(iced::Radians(2.42))
                        .add_stop(0., tone::HOVER)
                        .add_stop(0.75, tone::CANVAS)
                        .into()
                ),
                ..Default::default()
            })
    ];
    if let Some(handle) = art {
        scene = scene.push(
            image(handle)
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Cover)
                .opacity(0.32),
        );
    } else if let Some(tint) = cards::ambient(state, p) {
        scene = scene.push(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(
                        iced::gradient::Linear::new(iced::Radians(2.42))
                            .add_stop(0., tint.scale_alpha(0.22))
                            .add_stop(0.75, tint.scale_alpha(0.))
                            .into(),
                    ),
                    ..Default::default()
                }),
        );
    }
    scene
        .push(container(content).center(Length::Fill).style(move |_| {
            container::Style {
                background: Some(
                    iced::gradient::Linear::new(iced::Radians::PI)
                        .add_stop(0., tone::CANVAS.scale_alpha(0.84))
                        .add_stop(0.23, tone::CANVAS.scale_alpha(veil))
                        .add_stop(0.66, tone::CANVAS.scale_alpha(0.94))
                        .add_stop(1., tone::CANVAS)
                        .into(),
                ),
                ..Default::default()
            }
        }))
        .into()
}

/// The bar on top of the page goes over the whole window.
fn bar<'a>(content: Row<'a, UiMessage>, s: f32) -> Element<'a, UiMessage> {
    surface(Paint::fill(tone::TRACK), content.align_y(Alignment::Center))
        .width(Length::Fill)
        .height(Kit::new(s).px(height::HEADER))
        .align_y(Alignment::Center)
        .padding(iced::Padding::default().bottom(1.))
        .edge(Side::Bottom, tone::SEAM_STRONG)
        .into()
}

fn panel<'a>(state: &'a State, p: &'a Panel) -> Element<'a, UiMessage> {
    let s = scale(state);
    let compact = state.window_size.width < 600. * s;
    let name = |words| {
        let mut name = row![].spacing(9. * s).align_y(Alignment::Center);
        if !compact {
            let sign = icon_text_with_size(Icon::Waypoints, 20. * s);
            name = name.push(sign.color(live()));
        }
        container(name.push(label_text(words, 17. * s).color(INK)))
            .width(Length::Fill)
            .padding([0., 14. * s])
    };
    let (bar, content) = if let Some(key) = p.key {
        let title = row![name("Find a title or person")];
        (bar(title, s), keyboard(state, p, key, s))
    } else {
        let seam = || rule(1., Length::Fill, tone::SEAM);
        let title = row![
            controls::cell(state, p, 0, s),
            seam(),
            name("Connections"),
            seam(),
            controls::cell(state, p, 1, s)
        ];
        let content: Element<'a, UiMessage> = if p.loading {
            loading(&Kit::new(s), "Checking your library…", "").into()
        } else {
            results(state, p, s)
        };
        (bar(title, s), content)
    };
    let page = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .max_width(1320. * s)
        .padding([0., if compact { 0. } else { 36. * s }]);
    let page = column![bar, container(page).center_x(Length::Fill)];
    stage(state, p, page.into())
}

/// Keep the native poster and its original right-click actions. Make the
/// connection glyph part of the artwork and the entire front a direct target.
pub(crate) fn detail_art(
    art: Element<'static, UiMessage>,
    s: f32,
) -> Element<'static, UiMessage> {
    let sign = on_picture(&Kit::new(s), Icon::Waypoints, "Connections");
    front(art, sign.whole().into())
}

/// The same on a television, where the glyph lies on a plate.
pub(crate) fn couch_art(
    art: Element<'static, UiMessage>,
    width: f32,
    height: f32,
    s: f32,
) -> Element<'static, UiMessage> {
    let mut mark =
        row![icon_text_with_size(Icon::Waypoints, 18. * s).color(live())]
            .spacing(7. * s)
            .align_y(Alignment::Center);
    if width >= 145. * s {
        mark = mark.push(label_text("Connections", 14. * s).color(INK));
    }
    let badge = container(mark).padding([7. * s, 10. * s]).style(move |_| {
        container::Style {
            background: Some(tone::CANVAS.scale_alpha(0.9).into()),
            border: Border {
                color: tone::SEAM_STRONG,
                width: 1.,
                ..Default::default()
            },
            ..Default::default()
        }
    });
    let badge = container(badge)
        .align_right(width)
        .align_bottom(height)
        .padding(7. * s);
    front(art, badge.into())
}

fn front(
    art: Element<'static, UiMessage>,
    sign: Element<'static, UiMessage>,
) -> Element<'static, UiMessage> {
    button(iced::widget::stack![art, sign])
        .padding(0)
        .on_press(Message::Start.into())
        .style(|_, _| button::Style {
            text_color: INK,
            ..Default::default()
        })
        .into()
}

pub fn compose<'a>(
    state: &'a State,
    background: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let p = state
        .domains
        .ui
        .state
        .connections
        .panel
        .as_ref()
        .filter(|p| p.on_current_screen(state));
    let input = p.is_some_and(|p| p.page.hint.is_some() && p.key.is_none());
    let content = p.map(|p| panel(state, p).map(DomainMessage::Ui));
    optional_modal_scope(
        background,
        content,
        move |key, modifiers, repeat, composing| {
            if composing {
                return None;
            }
            let keyboard::Key::Named(key) = key else {
                return None;
            };
            let event = match key {
                Named::Escape if !repeat => Message::Back,
                Named::Backspace if !input && !repeat => Message::Back,
                Named::ArrowDown => Message::Move(SpatialDirection::Down),
                Named::ArrowUp => Message::Move(SpatialDirection::Up),
                Named::ArrowLeft if !input => {
                    Message::Move(SpatialDirection::Left)
                }
                Named::ArrowRight if !input => {
                    Message::Move(SpatialDirection::Right)
                }
                Named::Tab => Message::Tab(!modifiers.shift()),
                Named::Enter if !repeat => Message::Activate,
                Named::Space if !input && !repeat => Message::Activate,
                _ => return None,
            };
            Some(message(event))
        },
    )
}
