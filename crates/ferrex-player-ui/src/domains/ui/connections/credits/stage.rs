//! The title suggestion stays by Play. A separate film strip opens
//! beneath the selected portrait without changing the row above it.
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
        // Use whole logical pixels like the scroller. Replacing a row of
        // credits must not leave the next portrait on a half-pixel boundary.
        .line_height(iced::advanced::text::LineHeight::Absolute(iced::Pixels(
            (size * 1.3).round(),
        )))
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
                    width: s,
                    color: Color::WHITE.scale_alpha(0.72),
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

fn art_aspect(film: &Film) -> f32 {
    if matches!(film.link.media_id, MediaID::Episode(_)) {
        16. / 9.
    } else {
        2. / 3.
    }
}

// Every complete prefix gives one possible height for the strip. Choose
// the one nearest the usual size, accounting for wide episode stills.
// Prefer to fit all the titles if it only takes a small reduction.
fn strip_height(films: &[Film], inside: f32, gap: f32, s: f32) -> f32 {
    let normal = if films.iter().all(|f| art_aspect(f) > 1.) {
        180.
    } else {
        213.
    } * s;
    let widest = films.iter().map(art_aspect).fold(0., f32::max);
    let limit = inside / widest;
    let mut height = normal.min(limit);
    let mut distance = f32::MAX;
    let mut units = 0.;
    for (i, film) in films.iter().enumerate() {
        units += art_aspect(film);
        let room = inside - i as f32 * gap;
        let fit = room / units;
        if i + 1 == films.len() && fit >= normal * 0.9 {
            return normal.min(fit).floor();
        }
        let change = (room - normal * units).abs();
        if fit <= limit
            && (0.84 * normal..=1.2 * normal).contains(&fit)
            && change < distance
        {
            height = fit;
            distance = change;
        }
    }
    height.floor().max(1.)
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
    if credit.films.is_empty()
        && let Some(status) = credit.status()
    {
        evidence =
            evidence.push(label(status, 14. * s, Weight::Normal, word::soft()));
    }
    let heading: Element<'static, UiMessage> = if credit.person().is_some() {
        let mut actions = Strip::new()
            .spacing(sizes.spacing.sm)
            .align_y(Alignment::Center);
        if credit.has_about() {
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
        if credit.has_all() {
            let index = credit.films.len();
            let msg = UiMessage::from(credit.press(index));
            let arrow = crate::common::ui_utils::icon_text_with_size(
                lucide_icons::Icon::ArrowRight,
                17. * s,
            )
            .color(art::signal());
            let action = button(
                row![
                    label("See all", 16. * s, Weight::Semibold, art::signal()),
                    arrow
                ]
                .align_y(Alignment::Center)
                .spacing(6. * s),
            )
            .style(button::text)
            .padding([10. * s, 5. * s])
            .on_press(msg.clone());
            actions = actions.push(keyboard_action_with_id(
                action,
                msg,
                s,
                credit.target(index),
            ));
        }
        for i in credit.films.len()..credit.len() {
            let (msg, title, target) = if credit.has_all() {
                (
                    UiMessage::from(credit.command(Action::Clear)),
                    "Clear selection",
                    credit.target(i + 1),
                )
            } else {
                (
                    UiMessage::from(credit.press(i)),
                    credit.action_label(i),
                    credit.target(i),
                )
            };
            let click = if credit.retry() && i == 0 {
                credit
                    .portrait
                    .map(|p| credit.command(Action::Pointer(p)).into())
                    .unwrap_or_else(|| msg.clone())
            } else {
                msg.clone()
            };
            let action =
                button(label(title, 14. * s, Weight::Medium, word::soft()))
                    .style(button::text)
                    .padding([10. * s, 4. * s])
                    .on_press(click);
            actions =
                actions.push(keyboard_action_with_id(action, msg, s, target));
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

    let count = credit.films.len();
    let has_stills = credit
        .films
        .iter()
        .any(|f| matches!(f.link.media_id, MediaID::Episode(_)));
    let pair = credit.person().is_some() && count == 2 && !has_stills;
    let body: Element<'static, UiMessage> = if count == 0 {
        heading
    } else if pair && available < 640. * s {
        let poster = (available * 0.32).clamp(68. * s, 108. * s);
        column![
            heading,
            film_cell(credit, 0, poster, available, s),
            line(Length::Fill, 1., word::soft().scale_alpha(0.23)),
            film_cell(credit, 1, poster, available, s)
        ]
        .spacing(12. * s)
        .into()
    } else {
        let gap = 18. * s;
        let inside = (available - 8. * s).max(1.);
        // A row has one artwork height. A wide episode still uses more
        // horizontal space, so that neither image needs to be cropped.
        let height = if count == 1 && has_stills {
            (135. * s).min(inside * 9. / 16.)
        } else if count == 1 {
            192. * s
        } else if pair {
            (available * 0.21).clamp(153. * s, 216. * s)
        } else if count == 2 && !has_stills {
            ((inside - gap) * 0.75).clamp(180. * s, 228. * s)
        } else {
            strip_height(&credit.films, inside, gap, s)
        };
        let mut strip = Strip::new()
            .spacing(gap)
            .padding(4. * s)
            .align_y(Alignment::Start);
        let mut extent = 0.;
        for (index, film) in credit.films.iter().enumerate() {
            let unit = (height * art_aspect(film)).min(inside);
            let size = if pair {
                (inside - 2. * gap - s) * 0.5
            } else if count == 1 && inside - unit >= 162. * s {
                inside.min(unit + 370. * s)
            } else {
                unit
            };
            if index == 1 && pair {
                strip =
                    strip.push(line(s, height, word::soft().scale_alpha(0.25)));
            }
            extent += size + if index == 0 { 0. } else { gap };
            strip = strip.push(film_cell(credit, index, unit, size, s));
        }
        // An overlay scrollbar must never run through a job or focus ring.
        if !pair && extent > inside {
            strip =
                strip.padding(iced::Padding::new(4. * s).bottom(4. * s + 12.));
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
    let band = container(glass::band(body, s, inset))
        .id(credit.bounds())
        .width(Length::Fill)
        .into();
    if credit.person().is_none() {
        return band;
    }
    drawer::reveal(credit, band, s)
}

fn film_face(
    credit: &Row,
    index: usize,
    width: f32,
    height: f32,
    s: f32,
) -> Element<'static, UiMessage> {
    let cover = art::poster(credit, index, width, height, s, false);
    let mut face = stack![cover];
    if credit.selected(index).is_some() {
        return face.into();
    }

    let pending = credit.pending == Some(index);
    if pending || credit.failed == Some(index) {
        // Keep feedback on the pressed film, away from its menu. Inserting a
        // status line above the strip would move every poster under the mouse.
        let info = if pending {
            "Opening…"
        } else {
            "Couldn’t open"
        };
        let banner =
            container(label(info, 13. * s, Weight::Semibold, word::text()))
                .padding(7. * s)
                .center_x(width)
                .style(|_| {
                    container::Style::default()
                        .background(tone::panel().scale_alpha(0.94))
                });
        face = face.push(banner);
    }
    if !pending && credit.hovered == Some(index) {
        let sign = on_picture(
            &Kit::new(s),
            lucide_icons::Icon::Ellipsis,
            "Title actions",
        );
        let menu = button(sign)
            .padding(0)
            .on_press(credit.turn(index).into())
            .style(crate::domains::ui::theme::Button::MediaCard.style());
        face =
            face.push(container(menu).align_right(width).align_bottom(height));
    }
    face.into()
}

fn film_caption(
    credit: &Row,
    index: usize,
    width: f32,
    beside: bool,
    s: f32,
) -> Element<'static, UiMessage> {
    use crate::domains::ui::views::library_surface::card_text::{
        Treatment, bounded_text, styled,
    };
    let film = &credit.films[index];
    let mut copy = column![].spacing(4. * s).width(Length::Fill);
    let paired = beside && credit.films.len() == 2;
    if beside && !paired {
        copy = copy.push(label(
            &film.title,
            21. * s,
            Weight::Semibold,
            word::text(),
        ));
    } else {
        // In the two-film layout align the ends of the names next to the
        // posters. In a longer strip start every name just below the art.
        let size = if paired { 21. * s } else { 16. * s };
        let title = styled(
            None,
            film.title.clone(),
            size,
            2,
            word::text(),
            Treatment::Heading,
        );
        let title = if paired {
            container(title).align_bottom(51. * s)
        } else {
            container(title).height(40. * s)
        };
        copy = copy.push(title);
    }
    if credit.films.iter().any(|f| !f.timing.is_empty()) {
        let timing =
            bounded_text(None, film.timing.clone(), 14. * s, 1, word::soft());
        copy = copy.push(container(timing).height(18. * s));
    }
    if let Some(job) = &film.job {
        copy = copy.push(label(job, 14. * s, Weight::Medium, art::signal()));
    } else if paired && credit.films.iter().any(|f| f.job.is_some()) {
        copy = copy.push(Space::new().height((18.2 * s).round()));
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
        .on_press(credit.command(Action::Open(index)).into())
        .style(|_, _| button::Style {
            background: None,
            ..Default::default()
        })
        .padding(0)
        .width(Length::Fill);

    // Offer full text on a constrained caption. Keep the picture clear
    // when the pointer is over the poster or its actions.
    let size = if beside { 21. * s } else { 16. * s };
    if (!beside || paired)
        && crate::common::ui_utils::label_width(
            &film.title,
            size,
            Kit::font(Weight::Semibold),
        ) > width
    {
        let hint = column![
            label(&film.title, 15. * s, Weight::Semibold, word::text()),
            label(&film.timing, 14. * s, Weight::Normal, word::soft()),
        ]
        .max_width(340. * s);
        crate::domains::ui::views::components::primitives::hint_tooltip(
            caption,
            hint,
            iced::widget::tooltip::Position::Top,
            s,
        )
        .into()
    } else {
        caption.into()
    }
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
    let height = width / art_aspect(film);
    let beside = cell > width;
    let turn = UiMessage::from(credit.turn(index));
    let next = UiMessage::from(credit.press(index));
    let face = film_face(credit, index, width, height, s);
    let text_width = if beside {
        (cell - width - 18. * s).max(1.)
    } else {
        cell
    };
    let caption = film_caption(credit, index, text_width, beside, s);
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
