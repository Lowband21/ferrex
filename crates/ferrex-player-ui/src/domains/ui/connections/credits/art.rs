//! The same piece of artwork on both pages. The shader supplies the
//! turn. The back only offers commands the admitted reference can perform.
use super::*;
use crate::domains::ui::widgets::image_for;
use ferrex_core::player_prelude::{ImageSize, Priority};
use ferrex_player_kit::{Ink, Kit, picture, tone, word};
use iced::{
    Alignment, Border, Color, Element, Size,
    font::Weight,
    widget::{button, column, container, text},
};

pub(super) fn signal() -> Color {
    Kit::new(1.).ink(Ink::Live)
}

impl Row {
    fn angle(&self, index: usize) -> f32 {
        if let Some((i, start, opening)) = self.motion
            && i == index
        {
            let t = (start.elapsed().as_secs_f32() / 0.26).min(1.);
            let t = t * t * (3. - 2. * t);
            return if opening { t } else { 1. - t };
        }
        if self.selected(index).is_some() {
            1.
        } else {
            0.
        }
    }
}

pub(crate) fn poster(
    row: &Row,
    index: usize,
    width: f32,
    height: f32,
    scale: f32,
    couch: bool,
) -> Element<'static, UiMessage> {
    let film = &row.films[index];
    let still = matches!(film.link.media_id, MediaID::Episode(_));
    let rotation = row.angle(index) * std::f32::consts::PI;
    let turn_width = width * rotation.cos().abs().max(0.01);
    let corners = picture::corner(Size::new(width, height));
    if rotation < std::f32::consts::FRAC_PI_2 {
        let mut image = image_for(*film.link.media_id.as_uuid())
            .item_identity(format!("credit-{}-{index}", row.ticket))
            .iid(film.link.poster_iid)
            .skip_request(film.link.poster_iid.is_none())
            .initials_for(&film.title)
            .display_size(width, height)
            .request_size(if still {
                ImageSize::thumbnail()
            } else {
                row.quality
            })
            .context_menu(false)
            .priority(Priority::Visible)
            .hover_scale_enabled(false)
            .tight_bounds()
            .no_animation()
            .reduce_motion(row.reduce_motion)
            .rotation_y(rotation);
        if !couch && row.selected(index).is_none() {
            image = image.on_click(row.press(index).into());
        }
        return image.artwork(!couch);
    }
    let ink = signal();
    let mut back = column![].width(width);
    let choice = row.selected(index);
    let items = if !couch && !still { 3 } else { 2 };
    let font = (if couch { 12. } else { 15. } * scale)
        .min(width / 7.4)
        .min(height / items as f32 * 0.54);
    for line in 0..items {
        let (label, action, side) = match line {
            0 => ("Details", Action::Open(index), Side::Details),
            1 => ("Connections", Action::Explore(index), Side::Connections),
            _ => ("Back", Action::Turn(index), Side::Back),
        };
        let selected = choice == Some(side);
        let mut entry = button(
            container(
                text(label)
                    .font(Kit::font(Weight::Semibold))
                    .size(font)
                    .shaping(text::Shaping::Advanced),
            )
            .center_x(width)
            .center_y(height / items as f32),
        )
        .padding(0)
        .style(move |_, status| {
            let active = selected
                || matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
            button::Style {
                background: Some(
                    if active {
                        tone::selected()
                    } else {
                        tone::panel()
                    }
                    .into(),
                ),
                text_color: if active { ink } else { word::text() },
                border: Border {
                    color: if active { ink } else { tone::seam_strong() },
                    width: if active { 1.5 } else { 0.5 },
                    ..Default::default()
                },
                ..Default::default()
            }
        });
        if choice.is_some() {
            entry = entry.on_press(row.command(action).into())
        }
        if !couch && choice.is_some() {
            back = back.push(
                iced::widget::mouse_area(entry)
                    .on_enter(row.command(Action::Select(index, side)).into()),
            );
        } else {
            back = back.push(entry);
        }
    }
    let back = container(back)
        .width(turn_width)
        .height(height)
        .align_x(Alignment::Center)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(tone::panel().into()),
            border: iced::border::rounded(corners),
            ..Default::default()
        });
    container(back).center_x(width).center_y(height).into()
}
