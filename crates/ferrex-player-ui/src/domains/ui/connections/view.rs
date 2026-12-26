use super::{page::Line, *};
use crate::domains::ui::widgets::{image_for, optional_modal_scope};
use ferrex_core::player_prelude::{ImageSize, Priority};
use iced::{
    Alignment, Border, Color, Element, Length,
    keyboard::{self, key::Named},
    widget::{
        Space, button, column, container, row, scrollable, text, text_input,
    },
};

const ACCENT: Color = Color::from_rgb(0.44, 0.91, 0.81);
const INK: Color = Color::from_rgb(0.95, 0.97, 0.98);
const MUTED: Color = Color::from_rgb(0.72, 0.81, 0.84);

fn control<'a>(
    label: &'a str,
    focused: bool,
    press: Message,
    scale: f32,
) -> iced::widget::Button<'a, UiMessage> {
    button(
        container(
            text(label)
                .size(15. * scale)
                .shaping(text::Shaping::Advanced),
        )
        .center_x(Length::Shrink),
    )
    .padding([8. * scale, 12. * scale])
    .style(move |_, status| {
        let hover =
            matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(
                if focused {
                    ACCENT
                } else if hover {
                    Color::from_rgb8(48, 83, 93)
                } else {
                    Color::from_rgb8(32, 53, 63)
                }
                .into(),
            ),
            text_color: if focused {
                Color::from_rgb8(10, 30, 36)
            } else {
                INK
            },
            border: Border {
                radius: (7. * scale).into(),
                width: if hover { 1.5 * scale } else { 0. },
                color: ACCENT,
            },
            ..Default::default()
        }
    })
    .on_press(press.into())
}

fn buttons<'a>(
    p: &'a Panel,
    range: std::ops::Range<usize>,
    s: f32,
) -> Element<'a, UiMessage> {
    let mut actions = row![].spacing(7. * s);
    for i in range {
        let focus = p.trail.focus == i;
        actions = actions.push(
            container(control(
                &p.page.choices[i].0,
                focus,
                Message::Press(p.nonce, i),
                s,
            ))
            .id(control_id(i)),
        );
    }
    actions.wrap().into()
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
                control(KEYS[i], current == i, Message::Key(p.nonce, i), s)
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

fn results<'a>(
    state: &'a State,
    p: &'a Panel,
    s: f32,
) -> Element<'a, UiMessage> {
    let page = &p.page;
    let mut body = column![
        text(&page.title)
            .size(27. * s)
            .color(INK)
            .shaping(text::Shaping::Advanced)
    ]
    .spacing(10. * s);
    if !page.detail.is_empty() {
        body = body.push(
            text(&page.detail)
                .color(MUTED)
                .size(16. * s)
                .shaping(text::Shaping::Advanced),
        );
    }
    if let Some(notice) = &page.notice {
        body = body.push(
            text(notice)
                .size(15. * s)
                .color(ACCENT)
                .shaping(text::Shaping::Advanced),
        );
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
    for line in &page.lines {
        match line {
            Line::Heading(k, title, detail) => {
                body = body
                    .push(Space::new().height(6. * s))
                    .push(text(kind(*k)).size(12. * s).color(ACCENT))
                    .push(
                        text(title)
                            .size(21. * s)
                            .color(INK)
                            .shaping(text::Shaping::Advanced),
                    );
                if !detail.is_empty() {
                    body = body.push(
                        text(detail)
                            .size(15. * s)
                            .color(MUTED)
                            .shaping(text::Shaping::Advanced),
                    );
                }
            }
            Line::Buttons(range) => {
                body = body.push(buttons(p, range.clone(), s))
            }
            Line::Item {
                title,
                subtitle,
                reasons,
                art,
                buttons: range,
            } => {
                let mut card = column![
                    text(title)
                        .color(INK)
                        .size(18. * s)
                        .shaping(text::Shaping::Advanced)
                ]
                .spacing(5. * s)
                .width(Length::Fill);
                if !subtitle.is_empty() {
                    card = card.push(
                        text(subtitle)
                            .size(14. * s)
                            .color(MUTED)
                            .shaping(text::Shaping::Advanced),
                    );
                }
                for reason in reasons {
                    card = card.push(
                        text(reason)
                            .size(15. * s)
                            .color(INK)
                            .shaping(text::Shaping::Advanced),
                    );
                }
                if !range.is_empty() {
                    card = card.push(buttons(p, range.clone(), s));
                }
                let mut tile = row![].spacing(14. * s);
                if let Some(link) = art
                    && let Some(iid) = link.poster_iid
                {
                    let size = if matches!(link.media_id, MediaID::Episode(_)) {
                        ImageSize::thumbnail()
                    } else {
                        ImageSize::Poster(
                            state
                                .domains
                                .settings
                                .display
                                .library_poster_quality,
                        )
                    };
                    tile = tile.push(
                        image_for(*link.media_id.as_uuid())
                            .iid(Some(iid))
                            .request_size(size)
                            .display_size(66. * s, 99. * s)
                            .radius(5. * s)
                            .priority(Priority::Visible)
                            .context_menu(false)
                            .hover_scale_enabled(false)
                            .tight_bounds(),
                    );
                }
                body = body.push(
                    container(tile.push(card))
                        .padding(12. * s)
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(
                                Color::from_rgb8(20, 34, 43).into(),
                            ),
                            border: Border {
                                radius: (10. * s).into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                );
            }
        }
    }
    if !page.coverage.is_empty() {
        body = body.push(text(&page.coverage).size(13. * s).color(MUTED));
    }
    body.padding([5. * s, 12. * s]).width(Length::Fill).into()
}

fn panel<'a>(state: &'a State, p: &'a Panel) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let tv = state.interface_mode.is_tenfoot();
    let s = (sizes.scale * if tv { 1.45 } else { 1. })
        .min(state.window_size.width / if tv { 780. } else { 366. })
        .max(0.6);
    let content: Element<'_, UiMessage> = if let Some(key) = p.key {
        keyboard(p, key, s)
    } else {
        let header = row![
            text("Connections").color(ACCENT).size(20. * s),
            Space::new().width(Length::Fill),
            buttons(p, 0..2, s)
        ]
        .align_y(Alignment::Center)
        .spacing(10. * s);
        let body: Element<'_, UiMessage> = if p.loading {
            container(text("Checking your library…").color(MUTED).size(18. * s))
                .center(Length::Fill)
                .into()
        } else {
            scrollable(results(state, p, s))
                .id(Id::from(SCROLL))
                .height(Length::Fill)
                .into()
        };
        column![header, body].spacing(14. * s).into()
    };
    let sheet = container(content)
        .width(Length::Fill)
        .max_width(930. * s)
        .padding(18. * s)
        .style(move |_| container::Style {
            background: Some(Color::from_rgb8(12, 23, 30).into()),
            border: Border {
                width: 1.,
                color: Color::from_rgb8(50, 79, 90),
                radius: (14. * s).into(),
            },
            ..Default::default()
        });
    container(sheet)
        .padding(18. * s)
        .center(Length::Fill)
        .style(|_| container::Style {
            background: Some(Color::from_rgba8(2, 8, 13, 0.84).into()),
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
        .filter(|p| p.trail.current(state));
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
                Named::Tab => Message::Move(if modifiers.shift() {
                    SpatialDirection::Up
                } else {
                    SpatialDirection::Down
                }),
                Named::Enter if !repeat => Message::Activate,
                Named::Space if !input && !repeat => Message::Activate,
                _ => return None,
            };
            Some(message(event))
        },
    )
}
