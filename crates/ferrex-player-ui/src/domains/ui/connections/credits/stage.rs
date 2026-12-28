//! A suggestion sits near Play until a person is chosen. Their portrait,
//! name, profile and films then share a single section.
use super::*;
use crate::{
    domains::ui::{
        interaction_ui::InteractionMessage, views::detail::DetailLayoutPlan,
        widgets::keyboard_action::keyboard_action_with_id,
    },
    infra::design_tokens::SizeProvider,
};
use ferrex_player_kit::{
    Kit,
    keyboard::{ArtworkBinding, Ring, artwork_action},
    on_picture, tone, word,
};
use iced::{
    Alignment, Color, Element, Length,
    font::Weight,
    keyboard::{self, key::Named},
    widget::{
        Row as Strip, Space, button, column, container, mouse_area, row,
        scrollable, stack, text,
    },
};

fn label(
    copy: impl Into<String>,
    size: f32,
    weight: Weight,
    ink: Color,
) -> iced::widget::Text<'static> {
    text(copy.into())
        .size(size)
        .font(Kit::font(weight))
        .color(ink)
        .shaping(text::Shaping::Advanced)
        .wrapping(text::Wrapping::WordOrGlyph)
}

fn line<'a>(
    width: impl Into<Length>,
    height: impl Into<Length>,
    color: Color,
) -> Element<'a, UiMessage> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(move |_| container::Style {
            background: Some(color.into()),
            ..Default::default()
        })
        .into()
}

/// Part of the portrait's layout so scrolling and clipping also affect its mark.
pub(crate) fn stem<'a>(
    s: f32,
    width: f32,
    height: impl Into<Length>,
) -> Element<'a, UiMessage> {
    let dot =
        container(Space::new())
            .width(6. * s)
            .height(6. * s)
            .style(move |_| container::Style {
                background: Some(art::signal().into()),
                border: iced::Border {
                    radius: (3. * s).into(),
                    ..Default::default()
                },
                ..Default::default()
            });
    column![line(1.5 * s, Length::Fill, art::signal()), dot]
        .align_x(Alignment::Center)
        .width(width)
        .height(height)
        .into()
}

pub(crate) fn band<'a>(
    body: Element<'a, UiMessage>,
    s: f32,
    inset: f32,
) -> Element<'a, UiMessage> {
    let seam = || line(Length::Fill, s.max(1.), word::soft().scale_alpha(0.34));
    let inner = container(body)
        .width(Length::Fill)
        .padding([14. * s, inset])
        .style(|_| {
            let gradient = iced::gradient::Linear::new(iced::Radians::PI / 2.)
                .add_stop(0., tone::raised())
                .add_stop(1., tone::canvas().scale_alpha(0.71));
            container::Style {
                background: Some(iced::Background::Gradient(gradient.into())),
                ..Default::default()
            }
        });
    column![seam(), inner, seam()].width(Length::Fill).into()
}

pub(crate) fn rail(
    credit: &Row,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let s = plan.scale;
    let inset = (16. * s).min(plan.content_width * 0.04);
    let width = (plan.content_width - 2. * inset).max(1.);
    let wide = credit.person().is_none() && width >= 680. * s;
    let heading = if wide {
        plan.hero_art.width.clamp(174. * s, 260. * s)
    } else {
        width
    };
    let available = if wide {
        width - heading - plan.hero_gap
    } else {
        width
    };
    let lead = label(credit.lead, 15. * s, Weight::Semibold, art::signal());
    let name = label(&credit.title, 23. * s, Weight::Semibold, word::text());
    let mut evidence = column![].width(heading).spacing(4. * s);
    if !credit.team.is_empty() {
        evidence = evidence.push(lead);
        for fact in &credit.team {
            evidence = evidence.push(column![
                label(&fact.label, 14. * s, Weight::Medium, word::soft()),
                label(&fact.value, 18. * s, Weight::Semibold, word::text())
            ]);
        }
    } else if credit.person().is_some() && width >= 560. * s {
        evidence = evidence.push(
            row![lead, name]
                .align_y(Alignment::Center)
                .spacing(9. * s)
                .wrap(),
        );
    } else {
        evidence = evidence.push(lead).push(name);
    }
    if let Some(summary) = credit.summary() {
        evidence = evidence.push(label(
            summary,
            15. * s,
            Weight::Normal,
            word::soft(),
        ));
    }
    if let Some(status) = credit.status() {
        evidence =
            evidence.push(label(status, 14. * s, Weight::Normal, word::soft()));
    }
    let heading: Element<'static, UiMessage> = if credit.person().is_some() {
        let mut actions = Strip::new()
            .spacing(sizes.spacing.sm)
            .align_y(Alignment::Center);
        if credit.offset() > 0 {
            let msg = UiMessage::from(credit.about());
            let action = button(label(
                "About  ›",
                16. * s,
                Weight::Semibold,
                art::signal(),
            ))
            .style(button::text)
            .padding([10. * s, 5. * s])
            .on_press(msg.clone());
            actions = actions.push(keyboard_action_with_id(
                action,
                msg,
                s,
                credit.about_button(),
            ));
        }
        for i in credit.films.len()..credit.len() {
            let msg = UiMessage::from(credit.press(i));
            let action = button(label(
                credit.action_label(i),
                14. * s,
                Weight::Medium,
                word::soft(),
            ))
            .style(button::text)
            .padding([10. * s, 4. * s])
            .on_press(msg.clone());
            actions = actions.push(keyboard_action_with_id(
                action,
                msg,
                s,
                credit.target(i),
            ));
        }
        if width >= 700. * s {
            row![evidence.width(Length::Fill), actions]
                .spacing(14. * s)
                .align_y(Alignment::Center)
                .into()
        } else {
            evidence.push(actions.wrap()).into()
        }
    } else {
        evidence.into()
    };

    let single = credit.films.len() == 1;
    let pair = credit.person().is_some() && credit.films.len() == 2;
    let body: Element<'static, UiMessage> = if credit.films.is_empty() {
        heading
    } else if pair && available < 640. * s {
        let poster = (available * 0.32).clamp(68. * s, 108. * s);
        let unit = |i: usize| {
            if matches!(credit.films[i].link.media_id, MediaID::Episode(_)) {
                (available * 0.38).min(148. * s)
            } else if i == 0 {
                poster
            } else {
                0.84 * poster
            }
        };
        column![
            heading,
            film_cell(credit, 0, unit(0), available, s),
            line(Length::Fill, 1., word::soft().scale_alpha(0.23)),
            film_cell(credit, 1, unit(1), available, s)
        ]
        .spacing(12. * s)
        .into()
    } else {
        let gap = 18. * s;
        let poster = if single {
            128. * s
        } else if pair {
            (available * 0.145).clamp(102. * s, 144. * s)
        } else if credit.films.len() == 2 {
            ((available - gap - 8. * s) / 2.).clamp(120. * s, 152. * s)
        } else {
            142. * s
        };
        let mut strip = Strip::new()
            .spacing(gap)
            .padding(4. * s)
            .align_y(Alignment::Center);
        for (index, film) in credit.films.iter().enumerate() {
            let still = matches!(film.link.media_id, MediaID::Episode(_));
            let unit = if still {
                (poster * 1.6).min(available * 0.4).min(if pair {
                    available * 0.23
                } else {
                    available
                })
            } else if pair && index == 1 {
                0.86 * poster
            } else {
                poster.min((available - 8. * s).max(1.))
            };
            let beside = single && available - unit >= 162. * s;
            let size = if pair {
                (available - 2. * gap - 10. * s)
                    * if index == 0 { 0.54 } else { 0.46 }
            } else if beside {
                (available - 8. * s).min(unit + 370. * s)
            } else {
                unit
            };
            if index == 1 && pair {
                strip = strip.push(line(
                    s,
                    poster * 1.35,
                    word::soft().scale_alpha(0.32),
                ));
            }
            strip = strip.push(film_cell(credit, index, unit, size, s));
        }
        let ticket = credit.ticket;
        let list = scrollable(strip)
            .id(credit.scroll())
            .on_scroll(move |viewport| {
                Message::Credit(Event {
                    ticket,
                    action: Action::Scrolled(viewport.absolute_offset().x),
                })
                .into()
            })
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::default().scroller_width(4).margin(3),
            ))
            .width(Length::Fill);
        if wide {
            row![heading, list]
                .align_y(Alignment::Center)
                .spacing(plan.hero_gap)
                .width(Length::Fill)
                .into()
        } else {
            column![heading, list]
                .spacing(sizes.spacing.sm)
                .width(Length::Fill)
                .into()
        }
    };
    container(band(body, s, inset))
        .id(credit.bounds())
        .width(Length::Fill)
        .into()
}

fn film_cell(
    credit: &Row,
    index: usize,
    width: f32,
    cell: f32,
    s: f32,
) -> Element<'static, UiMessage> {
    let film = &credit.films[index];
    let still = matches!(film.link.media_id, MediaID::Episode(_));
    let height = width * if still { 9. / 16. } else { 1.5 };
    let beside = cell > width;
    let turn = UiMessage::from(credit.turn(index));
    let open = UiMessage::from(credit.command(Action::Open(index)));
    let next = UiMessage::from(credit.press(index));
    let cover = art::poster(credit, index, width, height, s, false);
    let face: Element<'static, UiMessage> =
        if credit.selected(index).is_none() && credit.hovered == Some(index) {
            // Reveal the same three dots as Browse on entering the poster, so
            // nobody has to hunt for the exact corner before it becomes visible.
            let sign = on_picture(
                &Kit::new(s),
                lucide_icons::Icon::Ellipsis,
                "Title actions",
            );
            let menu = button(sign)
                .padding(0)
                .on_press(turn.clone())
                .style(crate::domains::ui::theme::Button::MediaCard.style());
            stack![
                cover,
                container(menu).align_right(width).align_bottom(height)
            ]
            .into()
        } else {
            cover
        };

    let mut copy = column![label(
        &film.title,
        if beside { 21. * s } else { 16. * s },
        Weight::Semibold,
        word::text()
    )]
    .spacing(4. * s)
    .width(Length::Fill);
    if !film.timing.is_empty() {
        copy = copy.push(label(
            &film.timing,
            14. * s,
            Weight::Normal,
            word::soft(),
        ));
    }
    if let Some(job) = &film.job {
        copy = copy.push(label(job, 14. * s, Weight::Medium, art::signal()));
    }
    if beside {
        copy = copy.push(Space::new().height(5. * s)).push(label(
            "Details  ›",
            15. * s,
            Weight::Semibold,
            art::signal(),
        ));
    }
    let caption = button(copy)
        .on_press(open)
        .style(|_, _| button::Style {
            background: None,
            ..Default::default()
        })
        .padding(0)
        .width(Length::Fill);
    let content: Element<'static, UiMessage> = if beside {
        row![face, caption]
            .align_y(Alignment::Center)
            .spacing(18. * s)
            .width(cell)
            .into()
    } else {
        column![face, caption].spacing(7. * s).width(cell).into()
    };
    let content = mouse_area(content)
        .on_enter(credit.command(Action::Hover(index, true)).into())
        .on_exit(credit.command(Action::Hover(index, false)).into())
        .on_right_press(turn.clone())
        .interaction(iced::mouse::Interaction::Pointer);
    let selected = credit.selected(index);
    let count = credit.films.len();
    let ticket = credit.ticket;
    artwork_action(
        content,
        next,
        s,
        credit.target(index),
        Ring::Around { corner: 3. * s },
        ArtworkBinding {
            remember: |id| InteractionMessage::MediaFocus(id).into(),
            shortcut: Some(Box::new(move |event| {
                let keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(key),
                    modifiers,
                    repeat,
                    ..
                } = event
                else {
                    return None;
                };
                if !*repeat
                    && ((*key == Named::ContextMenu && modifiers.is_empty())
                        || (*key == Named::F10
                            && *modifiers == keyboard::Modifiers::SHIFT))
                {
                    return Some(turn.clone());
                }
                let action = match key {
                    Named::Tab
                        if selected.is_some()
                            && (modifiers.is_empty()
                                || *modifiers
                                    == keyboard::Modifiers::SHIFT) =>
                    {
                        Action::Turn(index)
                    }
                    _ if !modifiers.is_empty() => return None,
                    Named::ArrowLeft if index > 0 => Action::Focus(index - 1),
                    Named::ArrowRight if index + 1 < count => {
                        Action::Focus(index + 1)
                    }
                    _ if selected.is_none() => return None,
                    Named::ArrowUp if selected == Some(Side::Back) => {
                        Action::Select(index, Side::Connections)
                    }
                    Named::ArrowUp => Action::Select(index, Side::Details),
                    Named::ArrowDown
                        if !still && selected == Some(Side::Connections) =>
                    {
                        Action::Select(index, Side::Back)
                    }
                    Named::ArrowDown if selected == Some(Side::Back) => {
                        Action::Select(index, Side::Back)
                    }
                    Named::ArrowDown => {
                        Action::Select(index, Side::Connections)
                    }
                    Named::Escape => Action::Turn(index),
                    _ => return None,
                };
                Some(Message::Credit(Event { ticket, action }).into())
            })),
        },
    )
}
