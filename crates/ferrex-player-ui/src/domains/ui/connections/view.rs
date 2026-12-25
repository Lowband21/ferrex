use super::{
    page::{Card, Section},
    *,
};
use crate::{
    common::ui_utils::lucide_font,
    domains::ui::{
        theme::{self, MediaServerTheme},
        widgets::optional_modal_scope,
    },
};
use iced::{
    Alignment, Border, Color, Element, Length,
    keyboard::{self, key::Named},
    widget::{
        Space, button, column, container, row, scrollable, text, text_input,
    },
};
use lucide_icons::Icon;

mod cards;
mod controls;
use controls::{buttons, control};

const ACCENT: Color = MediaServerTheme::ACCENT;
const INK: Color = MediaServerTheme::TEXT_PRIMARY;
const MUTED: Color = MediaServerTheme::TEXT_SECONDARY;
const LINE: Color = Color::from_rgba8(147, 185, 193, 0.21);

fn icon_text_with_size<'a>(icon: Icon, size: f32) -> iced::widget::Text<'a> {
    text(icon.unicode()).font(lucide_font()).size(size)
}

fn bold() -> iced::Font {
    iced::Font {
        weight: iced::font::Weight::Semibold,
        ..iced::Font::with_name("Inter")
    }
}

fn body(label: &str, size: f32) -> iced::widget::Text<'_> {
    text(label)
        .font(iced::Font::with_name("Inter"))
        .size(size)
        .shaping(text::Shaping::Advanced)
}

fn label_text(label: &str, size: f32) -> iced::widget::Text<'_> {
    body(label, size).font(bold())
}

fn rule<'a>(
    width: impl Into<Length>,
    height: f32,
    color: Color,
) -> Element<'a, UiMessage> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: iced::border::rounded(height / 2.),
            ..Default::default()
        })
        .into()
}

fn plate(radius: f32, selected: bool) -> container::Style {
    container::Style {
        background: Some(
            iced::gradient::Linear::new(iced::Radians(2.5))
                .add_stop(0., Color::from_rgb8(30, 57, 68))
                .add_stop(1., ferrex_player_kit::tone::PANEL)
                .into(),
        ),
        border: Border {
            radius: radius.into(),
            color: if selected { ACCENT } else { LINE },
            width: 1.,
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

fn keyboard(p: &Panel, current: usize, s: f32) -> Element<'_, UiMessage> {
    let mut grid = column![
        text("Find a title or person").size(22. * s).color(INK),
        text(format!("{}▏", p.query))
            .color(ACCENT)
            .size(20. * s)
            .shaping(text::Shaping::Advanced)
    ]
    .spacing(8. * s);
    for r in 0..4 {
        let mut keys = row![].spacing(5. * s);
        for col in 0..10 {
            let i = r * 10 + col;
            keys = keys.push(
                controls::key(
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
            .color(MUTED)
            .size(14. * s),
    )
    .into()
}

fn origin<'a>(
    state: &State,
    p: &'a Panel,
    s: f32,
    wide: bool,
) -> Element<'a, UiMessage> {
    let page = &p.page;
    let related = page.related();
    let mut title = column![].width(Length::Fill).spacing(7. * s);
    if related {
        title = title
            .push(label_text("What to watch after", 16. * s).color(ACCENT));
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
        body = body.push(self::body(notice, 15. * s).color(ACCENT));
    }
    if let Some(hint) = &page.hint {
        let nonce = p.nonce;
        body = body.push(
            text_input(hint, &p.query)
                .id(Id::new(FIELD))
                .on_input(move |value| Message::Type(nonce, value).into())
                .on_submit(Message::Submit(nonce).into())
                .size(17. * s)
                .padding(10. * s),
        );
    }
    if wide {
        let mut index = column![].width(Length::Fill).spacing(3. * s);
        for i in page.actions.clone() {
            index = index.push(control(p, i, s, true));
        }
        if page.sections.iter().any(|g| g.selector.is_some()) {
            index = index
                .push(Space::new().height(12. * s))
                .push(rule(Length::Fill, 1., LINE))
                .push(
                    container(
                        text(format!(
                            "CONNECTIONS   /   {:02}",
                            page.sections.len()
                        ))
                        .font(bold())
                        .size(13. * s)
                        .color(ACCENT),
                    )
                    .padding([9. * s, 0.]),
                );
            for section in &page.sections {
                if let Some(i) = section.selector {
                    index = index.push(control(p, i, s, true));
                }
            }
        }
        body = body.push(index);
        if let [section] = page.sections.as_slice()
            && section.kind == ConnectionKind::Path
            && !section.detail.is_empty()
        {
            body = body
                .push(rule(Length::Fill, 1., LINE))
                .push(self::body(&section.detail, 15. * s).color(MUTED));
        }
    } else if !page.actions.is_empty() {
        body = body.push(buttons(p, page.actions.clone(), s));
    }
    container(body)
        .width(Length::Fill)
        .padding([10. * s, 12. * s])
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
                rule(Length::Fill, 1., LINE),
                self::body(&p.page.coverage, 14. * s).color(MUTED)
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
        left: (12. + shift) * s,
        right: (14. - shift) * s,
        top: 8. * s,
        bottom: 24. * s,
    });
    if wide {
        row![
            scrollable(
                container(origin(state, p, s, true)).padding([0., 6. * s])
            )
            .id(Id::from(INDEX_SCROLL))
            .height(Length::Fill)
            .width(Length::FillPortion(34)),
            scrollable(body)
                .id(Id::from(SCROLL))
                .height(Length::Fill)
                .width(Length::FillPortion(66)),
        ]
        .spacing(5. * s)
        .into()
    } else {
        scrollable(column![origin(state, p, s, false), body].spacing(8. * s))
            .id(Id::from(SCROLL))
            .height(Length::Fill)
            .width(Length::Fill)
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
// backdrop. If there is only a poster, let its color show through very softly.
fn stage<'a>(
    state: &State,
    p: &Panel,
    content: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    use iced::widget::{image, stack};
    let (art, landscape) = if !p.show_artwork() {
        (None, false)
    } else if let Some(backdrop) = backdrop_request(state, &p.trail)
        .and_then(|request| state.image_service.get(&request))
    {
        (Some(backdrop), true)
    } else {
        (cards::ambient(state, p), false)
    };
    let mut scene = stack![
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(
                    iced::gradient::Linear::new(iced::Radians(2.42))
                        .add_stop(0., Color::from_rgb8(22, 45, 54))
                        .add_stop(0.75, MediaServerTheme::BACKGROUND)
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
                .opacity(if landscape { 0.32 } else { 0.07 }),
        );
    }
    scene
        .push(container(content).center(Length::Fill).style(move |_| {
            container::Style {
                background: Some(
                    iced::gradient::Linear::new(iced::Radians::PI)
                        .add_stop(0., Color::from_rgba8(4, 10, 15, 0.84))
                        .add_stop(
                            0.23,
                            Color::from_rgba8(
                                5,
                                12,
                                18,
                                if landscape { 0.8 } else { 0.72 },
                            ),
                        )
                        .add_stop(0.66, Color::from_rgba8(5, 12, 18, 0.94))
                        .add_stop(1., MediaServerTheme::BACKGROUND)
                        .into(),
                ),
                ..Default::default()
            }
        }))
        .into()
}

fn panel<'a>(state: &'a State, p: &'a Panel) -> Element<'a, UiMessage> {
    let s = scale(state);
    let compact = state.window_size.width < 600. * s;
    let content: Element<'_, UiMessage> = if let Some(key) = p.key {
        keyboard(p, key, s)
    } else {
        let mut mark = row![].spacing(9. * s).align_y(Alignment::Center);
        if !compact {
            mark = mark.push(
                icon_text_with_size(Icon::Waypoints, 22. * s).color(ACCENT),
            );
        }
        let header = row![
            control(p, 0, s, false),
            container(
                mark.push(
                    label_text(
                        "Connections",
                        if compact { 16. } else { 19. } * s
                    )
                    .color(INK)
                )
            )
            .center_x(Length::Fill),
            control(p, 1, s, false)
        ]
        .align_y(Alignment::Center);
        let body: Element<'_, UiMessage> = if p.loading {
            container(
                column![
                    icon_text_with_size(Icon::Waypoints, 36. * s).color(ACCENT),
                    self::body("Checking your library…", 18. * s).color(MUTED),
                ]
                .spacing(16. * s)
                .align_x(Alignment::Center),
            )
            .center(Length::Fill)
            .into()
        } else {
            results(state, p, s)
        };
        column![header, body].spacing(10. * s).into()
    };
    let page = container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .max_width(1320. * s)
        .padding(if compact {
            [6. * s, 9. * s]
        } else {
            [20. * s, 36. * s]
        });
    stage(state, p, page.into())
}

/// Keep the native poster and its original right-click actions. Make the
/// connection glyph part of the artwork and the entire front a direct target.
pub(crate) fn detail_art(
    art: Element<'static, UiMessage>,
    width: f32,
    height: f32,
    s: f32,
) -> Element<'static, UiMessage> {
    let mut mark =
        row![icon_text_with_size(Icon::Waypoints, 18. * s).color(ACCENT)]
            .spacing(7. * s)
            .align_y(Alignment::Center);
    if width >= 145. * s {
        mark = mark.push(label_text("Connections", 14. * s).color(INK));
    }
    let badge = container(mark).padding([7. * s, 10. * s]).style(move |_| {
        container::Style {
            background: Some(Color::from_rgba8(6, 15, 23, 0.9).into()),
            border: iced::border::rounded(18. * s),
            ..Default::default()
        }
    });
    let front = iced::widget::stack![
        art,
        container(badge)
            .align_right(width)
            .align_bottom(height)
            .padding(7. * s),
    ];
    button(front)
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
