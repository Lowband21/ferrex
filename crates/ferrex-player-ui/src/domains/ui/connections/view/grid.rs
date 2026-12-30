//! A filmography is one continuous list of library titles, with the credit
//! attached to each poster. The presentation's focus map uses this same width.
use super::super::grid::Grid;
use super::*;
use crate::domains::ui::{
    views::library_surface::{SurfaceGeometry, card_text},
    widgets::image_for,
};
use ferrex_core::player_prelude::{ImageSize, Priority};
use iced::widget::column;

fn metrics(state: &State, s: f32) -> SurfaceGeometry {
    let width = state.window_size.width;
    let inset = if width < 600. * s { 0. } else { 72. * s };
    let available = (width.min(1320. * s) - inset - 48. * s).max(1.);
    let gap = 14. * s;
    let count = ((available + gap) / (166. * s)).floor().clamp(1., 7.) as usize;
    let slot = ((available + gap) / count as f32 - gap).floor().max(1.);
    let height = cover_width(state, slot, s) * 1.5 + (116. * s).ceil();
    SurfaceGeometry {
        columns: count,
        card_width: slot,
        card_height: height,
        gap,
        row_height: height + gap,
    }
}

fn cover_width(state: &State, slot: f32, s: f32) -> f32 {
    (slot - 10. * s)
        .max(1.)
        .min((state.window_size.height * 0.37).max(74. * s))
}

pub(crate) fn columns(state: &State) -> usize {
    metrics(state, scale(state)).columns
}

fn tile<'a>(
    state: &'a State,
    p: &Panel,
    film: &'a credits::Film,
    index: usize,
    width: f32,
    height: f32,
    s: f32,
) -> Element<'a, UiMessage> {
    let focus = p.trail.focus == index;
    let still = matches!(film.link.media_id, MediaID::Episode(_));
    let inset = 5. * s;
    let text_width = (width - 2. * inset).max(1.);
    let cover = cover_width(state, width, s);
    let art = image_for(*film.link.media_id.as_uuid())
        .iid(film.link.poster_iid)
        .skip_request(film.link.poster_iid.is_none())
        .initials_for(&film.title)
        .item_identity(format!(
            "credit-grid-{}-{index}",
            film.link.media_id.as_uuid()
        ))
        .display_size(cover, if still { cover * 9. / 16. } else { height })
        .request_size(if still {
            ImageSize::thumbnail()
        } else {
            ImageSize::Poster(
                state.domains.settings.display.library_poster_quality,
            )
        })
        .priority(Priority::Visible)
        .tight_bounds()
        .hover_scale_enabled(false)
        .no_animation()
        .artwork(false);
    let ink = if focus { live() } else { word::text() };
    let cache = Some(card_text::cache(state));
    let mut cell = column![
        container(art)
            .center_x(text_width)
            .center_y(height)
            .style(move |_| container::Style {
                background: Some(tone::raised().into()),
                border: Border::default().rounded(6. * s),
                ..Default::default()
            }),
        Space::new().height(2. * s),
        card_text::styled(
            cache,
            film.title.clone(),
            16. * s,
            2,
            ink,
            card_text::Treatment::Title
        ),
    ]
    .spacing(3. * s)
    .width(text_width);
    if !film.timing.is_empty() {
        cell = cell.push(card_text::bounded_text(
            cache,
            film.timing.clone(),
            13. * s,
            1,
            word::soft(),
        ));
    }
    if let Some(role) = &film.job {
        cell = cell.push(card_text::bounded_text(
            cache,
            role.clone(),
            14. * s,
            2,
            live(),
        ));
    }
    let control = button(cell)
        .width(width)
        .padding(inset)
        .on_press(Message::Press(p.nonce, index).into())
        .style(move |_, status| {
            let highlight = focus
                || matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
            button::Style {
                background: highlight.then(|| tone::selected().into()),
                border: Border {
                    radius: (9. * s).into(),
                    color: if focus {
                        live()
                    } else if highlight {
                        word::soft()
                    } else {
                        Color::TRANSPARENT
                    },
                    width: 2. * s,
                },
                ..Default::default()
            }
        });
    // Keep the whole focus outline clear of both scroll edges.
    container(control)
        .padding([7. * s, 0.])
        .id(control_id(index))
        .into()
}

pub(super) fn show<'a>(
    state: &'a State,
    p: &'a Panel,
    grid: &'a Grid,
    s: f32,
) -> Element<'a, UiMessage> {
    let art = metrics(state, s);
    let cover = cover_width(state, art.card_width, s);
    let mut contents = column![].width(Length::Fill);
    let before = grid.scroll_y - art.row_height;
    let after = grid.scroll_y + state.window_size.height + art.row_height;
    // Include a distant focus target for Back and Tab before the native
    // reveal operation measures it. Empty strides never request artwork.
    let selected = p
        .trail
        .focus
        .checked_sub(2)
        .filter(|&i| i < grid.films.len())
        .map(|i| i / art.columns);
    let mut top = 0.;
    let mut skipped = 0.;
    for (line, chunk) in grid.films.chunks(art.columns).enumerate() {
        // Keep one caption baseline in a mixed row. A complete row of
        // episodes can use the height of its stills, even deep in a series.
        let wide = (chunk.len() == art.columns || grid.next.is_none())
            && chunk
                .iter()
                .all(|film| matches!(film.link.media_id, MediaID::Episode(_)));
        let height = cover * if wide { 9. / 16. } else { 1.5 };
        let stride = art.row_height - cover * 1.5 + height;
        let visible = top + stride >= before && top <= after;
        top += stride;
        if !visible && selected != Some(line) {
            skipped += stride;
            continue;
        }
        if skipped > 0. {
            contents = contents.push(Space::new().height(skipped));
            skipped = 0.;
        }
        let mut titles = row![].spacing(art.gap);
        for (slot, film) in chunk.iter().enumerate() {
            let index = 2 + line * art.columns + slot;
            titles = titles.push(tile(
                state,
                p,
                film,
                index,
                art.card_width,
                height,
                s,
            ));
        }
        contents = contents.push(container(titles).height(stride));
    }
    if skipped > 0. {
        contents = contents.push(Space::new().height(skipped));
    }
    if grid.failed {
        contents = contents.push(
            body("Couldn’t load more credits.", 15. * s).color(word::soft()),
        );
    }
    if grid.next.is_some() {
        let index = 2 + grid.films.len();
        contents = contents.push(
            container(buttons(state, p, index..index + 1, s))
                .center_x(Length::Fill),
        );
    }
    let stamp = p.nonce;
    let scroll = scrollable(contents.padding([2. * s, 16. * s]))
        .id(Id::from(SCROLL))
        .height(Length::Fill)
        .width(Length::Fill)
        .style(Scrollable::style())
        .on_scroll(move |viewport| {
            let y = viewport.absolute_offset().y;
            let left =
                viewport.content_bounds().height - viewport.bounds().height - y;
            Message::GridScroll(stamp, y, left < art.row_height).into()
        });
    let mut heading =
        column![label_text(&p.page.title, 25. * s).color(word::text())]
            .spacing(5. * s);
    if let Some(notice) = &p.page.notice {
        heading = heading.push(body(notice, 15. * s).color(word::soft()));
    }
    column![container(heading).padding([14. * s, 20. * s]), scroll].into()
}
