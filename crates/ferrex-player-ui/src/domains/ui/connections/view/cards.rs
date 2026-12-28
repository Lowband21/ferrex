use super::*;
use crate::domains::ui::widgets::image_for;
use crate::domains::ui::widgets::image_for::initials;
use ferrex_core::player_prelude::{ImageRequest, ImageSize, Priority};
use ferrex_player_kit::picture;
use iced::{
    Size,
    widget::{column, image, stack},
};

fn image_size(state: &State, id: MediaID) -> ImageSize {
    if matches!(id, MediaID::Episode(_)) {
        ImageSize::thumbnail()
    } else {
        ImageSize::Poster(state.domains.settings.display.library_poster_quality)
    }
}

pub(super) fn ambient(state: &State, p: &Panel) -> Option<Color> {
    if !p.show_artwork() {
        return None;
    }
    let source = match p.trail.request.source {
        ConnectionNode::Work(id) => p.trail.cover.map(|iid| (id, iid)),
        _ => None,
    };
    let (id, iid) =
        source.or_else(|| {
            p.page.sections.get(p.trail.section)?.cards.iter().find_map(
                |card| {
                    let link = card.art.as_ref()?;
                    Some((link.media_id, link.poster_iid?))
                },
            )
        })?;
    let request = ImageRequest::new(iid, image_size(state, id));
    let tint = state.image_service.theater_plate_accent(&request)?;
    Some(Color::from_rgb8(tint.r, tint.g, tint.b))
}

pub(super) fn origin_cover(
    state: &State,
    p: &Panel,
    s: f32,
) -> Option<Element<'static, UiMessage>> {
    let ConnectionNode::Work(id) = p.trail.request.source else {
        return None;
    };
    let iid = p.trail.cover.filter(|_| p.show_artwork())?;
    let (w, h) = if matches!(id, MediaID::Episode(_)) {
        (88., 49.5)
    } else if wide(state, p) && state.window_size.height / s > 620. {
        (92., 138.)
    } else {
        (58., 87.)
    };
    let angle = if let Some((time, Motion::Travel { back })) = p.motion {
        (1. - progress(time)) * if back { 0.6 } else { -0.6 }
    } else {
        0.
    };
    Some(
        image_for(*id.as_uuid())
            .iid(Some(iid))
            .request_size(image_size(state, id))
            .display_size(w * s, h * s)
            .with_animation_config(&state.runtime_config.animation_config())
            .reduce_motion(state.domains.settings.display.reduce_poster_motion)
            .rotation_y(angle)
            .item_identity(format!("connections-source-{}", p.nonce))
            .priority(Priority::Visible)
            .context_menu(false)
            .hover_scale_enabled(false)
            .tight_bounds()
            .into(),
    )
}

fn monogram<'a>(item: &Card, s: f32) -> Element<'a, UiMessage> {
    let content = if item.work {
        icon_text_with_size(Icon::Film, 23. * s)
    } else {
        text(initials(&item.title))
            .shaping(text::Shaping::Advanced)
            .font(bold())
            .size(16. * s)
    };
    container(content.color(word::soft()))
        .center(48. * s)
        .style(|_| plate(false))
        .into()
}

/// A cover without a picture, or the back of one.
fn cover_plate(selected: bool, corner: f32) -> container::Style {
    let mut style = plate(selected);
    style.border.radius = corner.into();
    style
}

fn fraction(p: &Panel, item: &Card) -> f32 {
    if let Some((time, Motion::Turn { control, opening })) = p.motion
        && item.turn == Some(control)
    {
        let t = progress(time);
        return if opening { t } else { 1. - t };
    }
    if item.turn.is_some() && item.turn == p.turned {
        1.
    } else {
        0.
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Layout {
    Step,
    Row,
    Pair,
    Feature,
}

impl Layout {
    fn width(self, state: &State, link: &ConnectionLink, s: f32) -> f32 {
        let episode = matches!(link.media_id, MediaID::Episode(_));
        let height = state.window_size.height / s;
        let roomy = height >= 620. && state.window_size.width / s >= 930.;
        match (self, episode) {
            (Self::Feature, true) => {
                if roomy {
                    278.
                } else {
                    168.
                }
            }
            (Self::Feature, false) => {
                if roomy {
                    212.
                } else {
                    150.
                }
            }
            (Self::Pair, true) => 184.,
            // Leave space for two shared roles, the additional facts
            // below each film and the first row of remote controls.
            (Self::Pair, false) => ((height - 430.) / 1.5).clamp(90., 188.),
            (_, true) => 108.,
            (Self::Step, false) => 72.,
            (Self::Row, false) => 86.,
        }
    }
}

fn poster<'a>(
    state: &State,
    p: &Panel,
    item: &Card,
    link: &ConnectionLink,
    layout: Layout,
    s: f32,
) -> Element<'a, UiMessage> {
    let episode = matches!(link.media_id, MediaID::Episode(_));
    let width = layout.width(state, link, s) * s;
    let height = width * if episode { 9. / 16. } else { 1.5 };
    let corner = picture::corner(Size::new(width, height));
    let t = fraction(p, item);
    let panel_width = width * (std::f32::consts::PI * t).cos().abs().max(0.015);
    let size = image_size(state, link.media_id);
    let face: Element<'_, UiMessage> = if t < 0.5
        && let Some(iid) = link.poster_iid
    {
        image_for(*link.media_id.as_uuid())
            .iid(Some(iid))
            .request_size(size)
            .display_size(width, height)
            .with_animation_config(&state.runtime_config.animation_config())
            .reduce_motion(state.domains.settings.display.reduce_poster_motion)
            .rotation_y(t * std::f32::consts::PI)
            .priority(Priority::Visible)
            .item_identity(format!(
                "connections-{}-{}",
                p.nonce, item.front.start
            ))
            .context_menu(false)
            .hover_scale_enabled(false)
            .tight_bounds()
            .into()
    } else if t >= 0.5 {
        // Use only the texture already admitted for this result. Let the
        // poster fade into the mark directly above the credit below it.
        let cover =
            link.poster_iid
                .filter(|_| p.show_artwork())
                .and_then(|iid| {
                    state.image_service.get(&ImageRequest::new(iid, size))
                });
        let mark = icon_text_with_size(Icon::Waypoints, 30. * s).color(live());
        if let Some(handle) = cover {
            let align = if episode {
                Alignment::Center
            } else {
                Alignment::End
            };
            let inset = if episode { 0. } else { 10. * s };
            stack![
                image(handle)
                    .width(panel_width)
                    .height(height)
                    .content_fit(iced::ContentFit::Fill)
                    .border_radius(corner),
                container(mark)
                    .center_x(panel_width)
                    .height(height)
                    .padding(iced::Padding::default().bottom(inset))
                    .align_y(align)
                    .clip(true)
                    .style(move |_| container::Style {
                        background: Some(
                            iced::gradient::Linear::new(iced::Radians::PI)
                                .add_stop(
                                    0.,
                                    tone::canvas().scale_alpha(if episode {
                                        0.9
                                    } else {
                                        0.48
                                    })
                                )
                                .add_stop(0.7, tone::canvas().scale_alpha(0.98))
                                .add_stop(1., tone::canvas())
                                .into()
                        ),
                        border: iced::border::rounded(corner),
                        ..Default::default()
                    }),
            ]
            .into()
        } else {
            container(mark)
                .center_x(panel_width)
                .center_y(height)
                .clip(true)
                .style(move |_| cover_plate(true, corner))
                .into()
        }
    } else {
        container(
            text(initials(&item.title))
                .font(bold())
                .size(26. * s)
                .shaping(text::Shaping::Advanced)
                .color(word::soft()),
        )
        .center_x(panel_width)
        .center_y(height)
        .clip(true)
        .style(move |_| cover_plate(false, corner))
        .into()
    };
    let cover = container(face).center_x(width).center_y(height);
    let art: Element<'_, UiMessage> = if let Some(turn) = item.turn {
        // The focus target follows the artwork. Padding between two films
        // belongs to neither of them, even when the row is much wider.
        let focused = p.trail.focus == turn;
        let target = button(Space::new().width(width).height(height))
            .padding(0)
            .on_press(Message::Press(p.nonce, turn).into())
            .style(move |_, status| {
                let hovered = matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
                let show = (focused || hovered) && (t == 0. || t == 1.);
                let kit = Kit::new(s);
                button::Style {
                    border: Border {
                        color: kit.mark(),
                        radius: corner.into(),
                        width: if show {
                            kit.px(if focused { 3. } else { 2. })
                        } else {
                            0.
                        },
                    },
                    ..Default::default()
                }
            });
        container(stack![cover, target]).id(control_id(turn)).into()
    } else if let Some(details) = item.front.clone().next() {
        // A step in a path keeps the same destination as its Details label.
        button(cover)
            .padding(0)
            .on_press(Message::Press(p.nonce, details).into())
            .style(|_, _| button::Style::default())
            .into()
    } else {
        cover.into()
    };
    if layout == Layout::Pair {
        container(art).center_x(Length::Fill).into()
    } else {
        art
    }
}

fn evidence(value: &str, ink: Color, s: f32) -> Element<'_, UiMessage> {
    row![
        rule(6. * s, 6. * s, live()),
        body(value, 15. * s).color(ink).width(Length::Fill),
    ]
    .spacing(9. * s)
    .align_y(Alignment::Center)
    .into()
}

/// Labels and names occupy different columns. An unknown role still
/// shows in full, and punctuation in a person's name is never markup.
pub(super) fn facts<'a>(
    facts: &'a [ConnectionFact],
    s: f32,
    primary: bool,
    index: bool,
) -> Element<'a, UiMessage> {
    let mut lines = column![].width(Length::Fill).spacing(3. * s);
    for fact in facts {
        let label = body(&fact.label, if primary { 16. } else { 14. } * s)
            .width(if primary {
                Length::Fixed(126. * s)
            } else {
                Length::FillPortion(2)
            });
        let value =
            label_text(&fact.value, if primary { 24. } else { 15. } * s).width(
                if primary {
                    Length::Fill
                } else {
                    Length::FillPortion(3)
                },
            );
        let (label, value) = if index {
            // The navigation button owns the ink, including focused contrast.
            (label, value)
        } else {
            (
                label.color(if primary { live() } else { word::soft() }),
                value.color(word::text()),
            )
        };
        lines = lines.push(
            row![label, value]
                .width(Length::Fill)
                .align_y(Alignment::Center)
                .spacing(10. * s),
        );
    }
    if !primary && !index {
        // Keep labels close to their values on a full-width poster back.
        lines = lines.max_width(420. * s);
    }
    lines.into()
}

fn reasons<'a>(p: &'a Panel, item: &'a Card, s: f32) -> Element<'a, UiMessage> {
    let mut caption = column![].width(Length::Fill).spacing(5. * s);
    if !item.evidence.is_empty() {
        for block in &item.evidence {
            if !block.scope.is_empty() {
                caption = caption
                    .push(label_text(&block.scope, 15. * s).color(live()));
            }
            caption = caption.push(facts(&block.facts, s, false, false));
        }
        return caption.into();
    }
    // Old servers supply flat clues. Only split a comparison when the
    // complete action confirms the boundary of the starting title.
    for reason in &item.reasons {
        if let Some(source) = p.page.evidence_source(item, reason) {
            let parts: Vec<text::Span<'_, ()>> = vec![
                iced::widget::span(source).color(live()).font(bold()),
                iced::widget::span(&reason[source.len()..]).color(word::text()),
            ];
            caption = caption.push(
                iced::widget::rich_text(parts)
                    .font(Kit::font(Weight::Normal))
                    .size(15. * s),
            );
        } else {
            caption = caption.push(evidence(reason, word::text(), s));
        }
    }
    caption.into()
}

/// Join the common credit to the centres of both covers. A chapter
/// with one column instead carries the colour down the side of its rows.
fn fork<'a>(s: f32) -> Element<'a, UiMessage> {
    let stroke = Kit::new(s).px(2.);
    let branch = column![
        rule(stroke, 7. * s, live()),
        rule(Length::Fill, stroke, live()),
        row![
            rule(stroke, 9. * s, live()),
            Space::new().width(Length::Fill),
            rule(stroke, 9. * s, live())
        ]
    ]
    .width(Length::FillPortion(2))
    .align_x(Alignment::Center);
    row![
        Space::new().width(Length::FillPortion(1)),
        branch,
        Space::new().width(Length::FillPortion(1))
    ]
    .width(Length::Fill)
    .into()
}

// The caption and controls are laid out in different rows so two films
// with different amounts of evidence still have level buttons. Give
// both rows the same centre and gutter, even in a very wide window.
fn pair_column<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    s: f32,
) -> Element<'a, UiMessage> {
    container(container(content).width(Length::Fill).max_width(220. * s))
        .center_x(Length::Fill)
        .into()
}

fn film<'a>(
    state: &State,
    p: &'a Panel,
    item: &'a Card,
    layout: Layout,
    s: f32,
) -> Element<'a, UiMessage> {
    let title = match layout {
        Layout::Feature => 25.,
        Layout::Pair => 21.,
        _ => 19.,
    };
    let mut caption =
        column![label_text(&item.title, title * s).color(word::text())]
            .width(Length::Fill)
            .spacing(if layout == Layout::Feature { 8. } else { 4. } * s);
    if !item.subtitle.is_empty() {
        caption =
            caption.push(body(&item.subtitle, 14. * s).color(word::soft()));
    }
    if !item.evidence.is_empty() || !item.reasons.is_empty() {
        caption = caption.push(reasons(p, item, s));
    }
    let visual = match &item.art {
        Some(link) => poster(state, p, item, link, layout, s),
        None => monogram(item, s),
    };
    // With a single action, keep it next to the name even on a phone-sized
    // window. Stacking it below the artwork costs a row on every film.
    let beside = layout == Layout::Row
        && item.turn.is_some()
        && item.front.len() == 1
        && state.window_size.width >= 320. * s;
    if layout == Layout::Feature || beside {
        caption = caption.push(Space::new().height(5. * s)).push(buttons(
            state,
            p,
            item.front.clone(),
            s,
        ));
        return row![visual, caption]
            .padding(12. * s)
            .spacing(if beside { 14. } else { 22. } * s)
            .align_y(Alignment::Center)
            .into();
    }
    let copy: Element<'_, UiMessage> = if layout == Layout::Pair {
        column![visual, caption.padding([10. * s, 10. * s])].into()
    } else {
        row![visual, caption]
            .padding(12. * s)
            .spacing(14. * s)
            .align_y(Alignment::Center)
            .into()
    };
    let mut tile = column![copy].width(Length::Fill);
    if layout != Layout::Pair && !item.front.is_empty() {
        tile = tile.push(
            container(buttons(state, p, item.front.clone(), s))
                .padding([6. * s, 9. * s]),
        );
    }
    if layout == Layout::Pair {
        // Keep the caption and action under their own poster. The turn
        // still pivots over the centre of the line drawn below this tile.
        return pair_column(tile, s);
    }
    tile.into()
}

/// The line uses the actual height of the adjacent card, including wrapped
/// jobs and secondary actions. Keep the endpoints small enough to see a
/// one-film path in a single view at couch distance.
fn credit_step<'a>(
    state: &State,
    p: &'a Panel,
    item: &'a Card,
    index: usize,
    ends: bool,
    s: f32,
) -> Element<'a, UiMessage> {
    let wide = wide(state, p);
    let mut words =
        column![label_text(&item.title, 19. * s).color(word::text())]
            .width(Length::Fill)
            .spacing(3. * s);
    if !item.subtitle.is_empty() {
        let ink = if item.art.is_none() {
            live()
        } else {
            word::soft()
        };
        words = words.push(body(&item.subtitle, 15. * s).color(ink));
    }
    if !item.evidence.is_empty() || !item.reasons.is_empty() {
        words = words.push(reasons(p, item, s));
    }
    let image = if let Some(link) = &item.art {
        poster(state, p, item, link, Layout::Step, s)
    } else {
        monogram(item, s)
    };
    let inline = wide && item.art.is_none() && item.front.len() == 1;
    let mut heading = row![image, words]
        .width(Length::Fill)
        .spacing(12. * s)
        .align_y(Alignment::Center);
    if inline {
        heading = heading.push(control(state, p, item.front.start, s, false));
    }
    let mut tile = column![heading]
        .width(Length::Fill)
        .spacing(4. * s)
        .padding(7. * s);
    if !inline && !item.front.is_empty() {
        tile = tile.push(buttons(state, p, item.front.clone(), s));
    }
    let size = if wide { 34. } else { 28. } * s;
    let content = row![Space::new().width(size), tile]
        .width(Length::Fill)
        .spacing(9. * s);
    let mut track = column![
        container(
            text(format!("{:02}", index + 1))
                .font(bold())
                .size(14. * s)
                .color(word::soft())
        )
        .center(size)
        .style(|_| plate(false))
    ]
    .align_x(Alignment::Center);
    if !ends {
        track = track.push(rule(Kit::new(s).px(2.), Length::Fill, live()));
    }
    stack![content, track].into()
}

fn connector<'a>(
    column: usize,
    width: Option<f32>,
    s: f32,
) -> Element<'a, UiMessage> {
    // The stem follows the turned artwork, including a single feature.
    let (left, right) = if let Some(width) = width {
        (Length::Fixed((12. + width / 2. - 3.5) * s), Length::Fill)
    } else if column == 0 {
        (Length::FillPortion(1), Length::FillPortion(3))
    } else {
        (Length::FillPortion(3), Length::FillPortion(1))
    };
    row![
        Space::new().width(left),
        column![rule(7. * s, 7. * s, live()), rule(2. * s, 11. * s, live())]
            .align_x(Alignment::Center),
        Space::new().width(right)
    ]
    .into()
}

fn reverse<'a>(
    state: &State,
    p: &'a Panel,
    section: &'a Section,
    item: &'a Card,
    column: usize,
    width: Option<f32>,
    s: f32,
) -> Element<'a, UiMessage> {
    let mut panel = column![]
        .width(Length::Fill)
        .spacing(7. * s)
        .padding(iced::Padding::new(16. * s).bottom(0.));
    if let Some(selected) = section.shared.first() {
        panel = panel
            .push(label_text(&selected.scope, 15. * s).color(live()))
            .push(facts(&selected.facts, s, false, false));
    } else {
        if p.page.title != section.title {
            panel =
                panel.push(body(&p.page.title, 15. * s).color(word::soft()));
        }
        panel = panel.push(evidence(&section.title, live(), s));
    }
    if !item.names_destination {
        panel =
            panel.push(label_text(&item.title, 21. * s).color(word::text()));
    }
    let actions = item.reverse.clone();
    panel = panel.push(controls::action_row(state, p, actions, s, 16. * s));
    let line = Mark::new(Side::Top, Kit::new(s).px(2.), live());
    let paint = Paint::none().mark(Some(line));
    column![
        connector(column, width, s),
        surface(paint, panel).width(Length::Fill)
    ]
    .into()
}

pub(super) fn chapter<'a>(
    state: &State,
    p: &'a Panel,
    index: usize,
    section: &'a Section,
    s: f32,
) -> Element<'a, UiMessage> {
    let wide = wide(state, p);
    let cols = section.columns(wide);
    let pair = cols > 1;
    let layout = if pair {
        Layout::Pair
    } else if wide
        && matches!(section.cards.as_slice(), [film] if film.turn.is_some())
    {
        Layout::Feature
    } else {
        Layout::Row
    };
    let credit = section.credit_heading();
    let (lead, title) = credit.unwrap_or((kind(section.kind), &section.title));
    let shared = section.shared.first();
    let mut heading = row![].spacing(10. * s).align_y(Alignment::Center);
    if p.page.sections.len() > 1 {
        heading = heading.push(
            text(format!("{:02}", index + 1))
                .font(bold())
                .size(14. * s)
                .color(word::dim()),
        );
    }
    heading = heading.push(rule(26. * s, 2. * s, live()));
    let path = section.kind == ConnectionKind::Path;
    let single_path = path && wide && p.page.sections.len() == 1;
    let mut group = column![].width(Length::Fill).spacing(8. * s);
    if let Some(selected) = shared {
        group =
            group
                .push(heading.push(
                    label_text(&selected.scope, 17. * s).color(word::text()),
                ))
                .push(facts(&selected.facts, s, true, false));
        for more in &section.shared[1..] {
            group = group
                .push(label_text(&more.scope, 15. * s).color(live()))
                .push(facts(&more.facts, s, false, false));
        }
    } else {
        if !single_path {
            group = group.push(
                heading.push(
                    text(lead.to_uppercase())
                        .font(bold())
                        .size(13. * s)
                        .shaping(text::Shaping::Advanced)
                        .color(word::dim()),
                ),
            );
        }
        if section.title != p.page.title || p.page.sections.len() > 1 {
            group = group.push(
                label_text(title, if wide { 26. } else { 22. } * s)
                    .color(word::text()),
            );
        }
    }
    if !single_path
        && credit.is_none()
        && !section.detail.is_empty()
        && (shared.is_none()
            || !matches!(
                section.detail.as_str(),
                "Shared credit"
                    | "Shared subject"
                    | "Other titles with this connection"
                    | "Shared genre and other details"
                    | "A theme suggested by keywords or the synopsis"
            ))
    {
        group = group.push(body(&section.detail, 15. * s).color(word::soft()));
    }
    for (line, chunk) in section.cards.chunks(cols).enumerate() {
        if path {
            group = group.push(credit_step(
                state,
                p,
                &chunk[0],
                line,
                line + 1 == section.cards.len(),
                s,
            ));
            continue;
        }
        if line > 0
            && let Some(selected) = shared
        {
            // A later row may be reached with the heading off screen.
            group = group
                .push(label_text(&selected.scope, 15. * s).color(live()))
                .push(facts(&selected.facts, s, false, false));
        }
        if shared.is_some() && chunk.len() == 2 {
            group = group.push(fork(s));
        }
        let mut tiles = row![].width(Length::Fill).spacing(22. * s);
        for item in chunk {
            tiles = tiles.push(film(state, p, item, layout, s));
        }
        if pair && chunk.len() == 1 {
            tiles = tiles.push(Space::new().width(Length::Fill));
        }
        let mut line = column![tiles];
        if pair {
            // Align the controls even when only one film has more credits.
            let mut actions = row![].width(Length::Fill).spacing(22. * s);
            for item in chunk {
                let controls =
                    container(buttons(state, p, item.front.clone(), s))
                        .padding([6. * s, 10. * s]);
                actions = actions.push(pair_column(controls, s));
            }
            if chunk.len() == 1 {
                actions = actions.push(Space::new().width(Length::Fill));
            }
            line = line.push(actions);
        }
        if let Some((column, item)) = chunk
            .iter()
            .enumerate()
            .find(|(_, item)| item.turn.is_some() && item.turn == p.turned)
        {
            let width = item
                .art
                .as_ref()
                .filter(|_| !pair)
                .map(|art| layout.width(state, art, s));
            line =
                line.push(reverse(state, p, section, item, column, width, s));
        }
        if shared.is_some() && !pair {
            let line = line.padding(iced::Padding::default().left(8. * s));
            group = group.push(stack![
                line,
                rule(Kit::new(s).px(2.), Length::Fill, live())
            ]);
        } else {
            group = group.push(line);
        }
    }
    if !section.controls.is_empty() {
        if !section.cards.is_empty() {
            group = group.push(rule(Length::Fill, 1., tone::seam()));
        }
        group = group.push(buttons(state, p, section.controls.clone(), s));
    }
    group.into()
}
