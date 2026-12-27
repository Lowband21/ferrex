//! Responsive local-artwork study using production posters, navigation and Save.
use crate::{
    common::{
        messages::DomainMessage,
        ui_utils::{Icon, icon_text_with_size},
    },
    domains::ui::{
        types::ViewState,
        views::{
            grid::cards::{
                PosterCardLayout, movie_reference_card_with_layout,
                series_reference_card_with_layout,
            },
            virtual_carousel::types::CarouselKey,
        },
    },
    infra::{
        constants::layout::calculations::ScaledLayout,
        design_preview::{
            DesignPreviewMessage,
            atmosphere::{Action, Session, Work, region_scroll_id},
        },
        shader_widgets::poster::PosterInstanceKey,
    },
    state::State,
};
use ferrex_core::player_prelude::MediaIDLike;
use ferrex_model::MediaID;
use iced::{
    Background, Color, Element, Font, Length,
    widget::{
        Column, Row, button, column, container, image, row, scrollable, stack,
        text, tooltip,
    },
};
use serde::Serialize;
const INK: Color = Color::from_rgb(0.95, 0.96, 0.97);
const QUIET: Color = Color::from_rgb(0.68, 0.72, 0.75);
const BOLD: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};
const TITLES: [&str; 3] = [
    "Strange horizons",
    "A different kind of company",
    "Keep the evening open",
];
fn msg(a: Action) -> DomainMessage {
    DomainMessage::DesignPreview(DesignPreviewMessage::Atmosphere(a))
}
fn scale(state: &State) -> f32 {
    state.domains.ui.state.size_provider.scale
}
fn quiet_button(_: &iced::Theme, status: button::Status) -> button::Style {
    button::Style {
        background: Some(Background::Color(
            if status == button::Status::Hovered {
                Color::from_rgba(0.15, 0.28, 0.31, 0.75)
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: INK,
        border: iced::Border {
            color: if status == button::Status::Hovered {
                Color::from_rgb8(122, 195, 205)
            } else {
                Color::TRANSPARENT
            },
            width: 1.,
            radius: 3.into(),
        },
        ..Default::default()
    }
}
fn icon_action<'a>(
    state: &State,
    icon: Icon,
    label: impl Into<String>,
    action: Action,
    selected: bool,
) -> Element<'a, DomainMessage> {
    let s = scale(state);
    let content = icon_text_with_size(icon, 17. * s).color(if selected {
        Color::from_rgb8(158, 226, 230)
    } else {
        QUIET
    });
    tooltip(
        button(content)
            .padding(6. * s)
            .on_press(msg(action))
            .style(quiet_button),
        container(text(label.into()).size(13. * s).font(Font::DEFAULT))
            .padding(7. * s)
            .style(container::dark),
        tooltip::Position::Top,
    )
    .into()
}
fn label_action<'a>(
    state: &State,
    label: impl Into<String>,
    action: Action,
    selected: bool,
) -> Element<'a, DomainMessage> {
    let s = scale(state);
    let mut content = row![
        text(label.into())
            .size(14. * s)
            .font(Font::DEFAULT)
            .color(if selected { INK } else { QUIET })
    ]
    .spacing(8. * s);
    if selected {
        content = content.push(icon_text_with_size(Icon::Check, 14. * s));
    }
    button(content)
        .padding([6. * s, 7. * s])
        .on_press(msg(action))
        .style(quiet_button)
        .into()
}
fn poster<'a>(
    state: &'a State,
    work: &Work,
    width: f32,
    key: &'static str,
) -> Element<'a, DomainMessage> {
    let key = CarouselKey::Custom(key);
    let instance = PosterInstanceKey::new(work.id.to_uuid(), Some(key.clone()));
    let hovered =
        state.domains.ui.state.hovered_media_id.as_ref() == Some(&instance);
    let sizes = &state.domains.ui.state.size_provider;
    let layout = PosterCardLayout {
        geometry: ScaledLayout::with_design(
            sizes.scale * (width / 180.),
            24.,
            sizes.design.as_deref(),
        ),
        caption: false,
        chosen: false,
    };
    match work.id {
        MediaID::Movie(id) => movie_reference_card_with_layout(
            state,
            id,
            hovered,
            true,
            None,
            Some(&key),
            layout,
        )
        .map(DomainMessage::from),
        MediaID::Series(id) => series_reference_card_with_layout(
            state,
            id,
            hovered,
            true,
            None,
            Some(&key),
            layout,
        )
        .map(DomainMessage::from),
        _ => text("Unavailable").into(),
    }
}
/// Geometry is evaluated in user-scaled logical space and then rendered with
/// the same SizeProvider scale as production posters/type. DPI remains Iced's.
#[derive(Debug, Clone, Serialize)]
pub struct Layout {
    pub scale: f32,
    pub field_height: f32,
    pub inspector_width: f32,
    pub region_widths: [f32; 3],
    pub poster_widths: [f32; 3],
    pub packing_mode: &'static str,
    pub expanded_columns: usize,
    pub expanded_card_width: f32,
    pub header_height: f32,
    pub tray_y: f32,
}
pub fn layout(state: &State) -> Layout {
    let s = scale(state);
    let w = state.window_size.width / s;
    let h = state.window_size.height / s;
    let header=crate::domains::ui::views::library_controls_bar::calculate_top_bars_height(false)/s;
    let field = (h - header - 24. / s - 24. - 108. - 12.).max(340.);
    let inspector = (w * 0.145).clamp(210., 360.);
    let available = (w - 40. - inspector - 30.).max(540.);
    let short = field < 620. || w / h > 2.8;
    let widths = if short {
        [available * 0.3, available * 0.4, available * 0.3]
    } else {
        [available / 3.; 3]
    };
    let tall = !short && field / widths[1] > 2.6;
    let packing = if short {
        "landscape-with-portrait-support"
    } else if tall {
        "vertical-with-independent-scroll"
    } else {
        "portrait-pairs-and-natural-stills"
    };
    let p = |i: usize| {
        let width = if short && i == 1 {
            (widths[i] - 32. - 36.) / 4. - 28.
        } else if short {
            (widths[i] * 0.5 - 38.) - 28.
        } else if tall {
            widths[i] - 64.
        } else {
            (widths[i] - 44.) / 2. - 28.
        };
        let height = if short {
            (field - 168.) / 1.5
        } else if tall {
            (field - 300.) / 3.
        } else {
            (field - 260.) / 3.
        };
        width.min(height).max(96.)
    };
    let expanded_w = w - 40. - inspector - 10. - 32.;
    let target = (field * 0.27).clamp(156., 400.);
    let columns = (expanded_w / (target + 36.)).floor().clamp(2., 6.) as usize;
    Layout {
        scale: s,
        field_height: field,
        inspector_width: inspector,
        region_widths: widths,
        poster_widths: [p(0), p(1), p(2)],
        packing_mode: packing,
        expanded_columns: columns,
        expanded_card_width: (expanded_w - (columns - 1) as f32 * 16.)
            / columns as f32,
        header_height: header,
        tray_y: header + 12. + field + 12.,
    }
}
fn caption<'a>(
    state: &State,
    s: &Session,
    w: &Work,
) -> Element<'a, DomainMessage> {
    let k = scale(state);
    row![
        column![
            text(w.title.clone())
                .size(14. * k)
                .font(Font::DEFAULT)
                .color(INK),
            text(format!(
                "{} · {}",
                w.year,
                w.runtime_minutes
                    .map(|n| format!("{n} min"))
                    .unwrap_or_else(|| w.format.clone())
            ))
            .size(12. * k)
            .font(Font::DEFAULT)
            .color(QUIET)
        ]
        .spacing(3. * k)
        .width(Length::Fill),
        icon_action(
            state,
            if s.saved.contains(&w.id) {
                Icon::BookmarkCheck
            } else {
                Icon::Bookmark
            },
            if s.saved.contains(&w.id) {
                format!("Saved {} · choose collection", w.title)
            } else {
                format!("Save {} to collection", w.title)
            },
            Action::Save(w.id),
            s.saved.contains(&w.id)
        )
    ]
    .spacing(5. * k)
    .align_y(iced::Alignment::Center)
    .into()
}
fn candidate<'a>(
    state: &'a State,
    s: &Session,
    w: &Work,
    p: f32,
    key: &'static str,
    detailed: bool,
) -> Element<'a, DomainMessage> {
    let k = scale(state);
    let mut c = column![
        poster(state, w, p, key),
        container(caption(state, s, w)).width((p + 28.) * k)
    ]
    .spacing(4. * k)
    .width(Length::Fill);
    if detailed {
        if w.backdrop.is_some() {
            c = c.push(still(state, w, (p + 28.) / (16. / 9.)));
        }
        c = c.push(
            text(w.overview.clone())
                .size(14. * k)
                .font(Font::DEFAULT)
                .color(QUIET),
        );
    }
    c.into()
}
fn still<'a>(
    state: &State,
    w: &Work,
    height: f32,
) -> Element<'a, DomainMessage> {
    let k = scale(state);
    let art = w.backdrop.as_ref().unwrap_or(&w.poster);
    let visual = stack![
        image(art.clone())
            .content_fit(iced::ContentFit::Contain)
            .width(Length::Fill)
            .height(height * k),
        container(column![
            text(w.title.clone()).size(17. * k).font(BOLD).color(INK),
            text(w.genres.join(" · "))
                .size(12. * k)
                .font(Font::DEFAULT)
                .color(QUIET)
        ])
        .padding(10. * k)
        .width(Length::Fill)
        .height(height * k)
        .align_bottom(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(
                0.02, 0.025, 0.03, 0.16
            ))),
            ..Default::default()
        })
    ]
    .height(height * k);
    tooltip(
        button(visual)
            .padding(0)
            .on_press(msg(Action::Inspect(w.id)))
            .style(quiet_button),
        container(
            text(format!("Inspect {}", w.title))
                .size(13. * k)
                .font(Font::DEFAULT),
        )
        .padding(7. * k)
        .style(container::dark),
        tooltip::Position::Top,
    )
    .into()
}
fn region<'a>(
    state: &State,
    s: &Session,
    index: usize,
    expanded: bool,
    width: f32,
    height: f32,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let k = scale(state);
    let glyph = if expanded {
        Icon::Minimize
    } else {
        Icon::Maximize
    };
    let action = if expanded {
        Action::CollapseRegion
    } else {
        Action::ExpandRegion(index)
    };
    let head = row![
        text(TITLES[index])
            .size(18. * k)
            .font(BOLD)
            .color(INK)
            .width(Length::Fill),
        icon_action(
            state,
            glyph,
            format!(
                "{} {}",
                if expanded { "Collapse" } else { "Expand" },
                TITLES[index]
            ),
            action,
            false
        )
    ]
    .spacing(8. * k)
    .align_y(iced::Alignment::Center);
    let body = scrollable(content)
        .id(region_scroll_id(index, expanded))
        .on_scroll(move |v| {
            msg(Action::RegionScrolled {
                region: index,
                expanded,
                y: v.absolute_offset().y,
            })
        })
        .width(Length::Fill)
        .height(Length::Fill);
    stack![
        image(s.materials[index].clone())
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(iced::ContentFit::Cover),
        container(iced::widget::Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    0.025, 0.03, 0.04, 0.22
                ))),
                ..Default::default()
            }),
        container(column![head, body].spacing(10. * k))
            .padding(16. * k)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                border: iced::Border {
                    color: Color::from_rgba(0.8, 0.85, 0.86, 0.055),
                    width: 1.,
                    radius: 0.into()
                },
                ..Default::default()
            })
    ]
    .width(width * k)
    .height(height * k)
    .into()
}
pub fn overview_indices(direction: usize) -> [usize; 9] {
    match direction {
        1 => [9, 3, 5, 1, 8, 6, 2, 4, 7],
        2 => [8, 9, 3, 6, 5, 4, 1, 7, 2],
        _ => [1, 2, 5, 3, 4, 6, 7, 8, 9],
    }
}
pub fn expanded_order(region: usize, direction: usize) -> Vec<usize> {
    let visible = overview_indices(direction);
    let mut order = match region {
        0 => visible[0..3].to_vec(),
        1 => visible[3..7].to_vec(),
        _ => vec![visible[7], visible[8], 0],
    };
    let remaining = match region {
        0 => [1, 2, 5, 7, 4, 0, 3, 6, 8, 9],
        1 => [3, 4, 6, 9, 8, 1, 5, 7, 2, 0],
        _ => [8, 9, 6, 3, 4, 1, 0, 7, 2, 5],
    };
    for id in remaining {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    order
}
fn expanded_content<'a>(
    state: &'a State,
    s: &Session,
    g: &Layout,
    index: usize,
) -> Element<'a, DomainMessage> {
    let k = g.scale;
    let mut c = column![
        text(format!("{} library titles", s.works.len()))
            .size(13. * k)
            .font(Font::DEFAULT)
            .color(QUIET)
    ]
    .spacing(18. * k);
    let order = expanded_order(index, s.direction);
    for chunk in order.chunks(g.expanded_columns) {
        let mut line = Row::new().spacing(16. * k);
        for id in chunk {
            line = line.push(
                container(candidate(
                    state,
                    s,
                    &s.works[*id % s.works.len()],
                    (g.expanded_card_width - 30.).max(110.),
                    "atmosphere-expanded",
                    true,
                ))
                .width(g.expanded_card_width * k),
            );
        }
        c = c.push(line);
    }
    c.into()
}
fn overview_content<'a>(
    state: &'a State,
    s: &Session,
    g: &Layout,
    index: usize,
    indices: &[usize; 9],
) -> Element<'a, DomainMessage> {
    let k = g.scale;
    let w = |i: usize| &s.works[indices[i] % s.works.len()];
    let p = g.poster_widths[index];
    let width = g.region_widths[index] - 32.;
    let cards = |a, b| {
        row![
            candidate(state, s, w(a), p, "atmosphere-candidates", false),
            candidate(state, s, w(b), p, "atmosphere-candidates", false)
        ]
        .spacing(12. * k)
    };
    if g.packing_mode == "landscape-with-portrait-support" {
        if index == 1 {
            let mut r = Row::new().spacing(12. * k);
            for i in 3..7 {
                r = r.push(candidate(
                    state,
                    s,
                    w(i),
                    p,
                    "atmosphere-candidates",
                    false,
                ));
            }
            return r.into();
        }
        let (a, b, feature) = if index == 0 {
            (0, 1, w(2))
        } else {
            (7, 8, &s.works[0])
        };
        let lead_width = width * 0.48;
        let lead = column![
            still(state, feature, lead_width / (16. / 9.)),
            text(feature.overview.clone())
                .size(13. * k)
                .font(Font::DEFAULT)
                .color(QUIET)
        ]
        .spacing(10. * k)
        .width(lead_width * k);
        let support = column![
            candidate(state, s, w(a), p, "atmosphere-candidates", false),
            candidate(state, s, w(b), p, "atmosphere-candidates", false)
        ]
        .spacing(16. * k);
        return row![lead, container(support).width(Length::Fill)]
            .spacing(12. * k)
            .into();
    }
    if g.packing_mode == "vertical-with-independent-scroll" {
        let mut c = Column::new().spacing(16. * k);
        let list = match index {
            0 => vec![0, 1],
            1 => vec![3, 4, 5, 6],
            _ => vec![7, 8],
        };
        for i in list {
            c = c.push(candidate(
                state,
                s,
                w(i),
                p,
                "atmosphere-candidates",
                false,
            ));
        }
        if index != 1 {
            c = c.push(still(
                state,
                if index == 0 { w(2) } else { &s.works[0] },
                width / (16. / 9.),
            ));
        }
        return c.into();
    }
    if index == 1 {
        return column![cards(3, 4), cards(5, 6)].spacing(16. * k).into();
    }
    let (a, b, feature) = if index == 0 {
        (0, 1, w(2))
    } else {
        (7, 8, &s.works[0])
    };
    column![cards(a, b), still(state, feature, width / (16. / 9.))]
        .spacing(16. * k)
        .into()
}
pub fn compose<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let Some(s) = state
        .design_preview
        .as_ref()
        .and_then(|p| p.atmosphere.as_ref())
    else {
        return content;
    };
    if !matches!(state.domains.ui.state.view, ViewState::Library)
        || state.domains.ui.state.scope
            != crate::domains::ui::shell_ui::Scope::Home
    {
        return content;
    }
    let g = layout(state);
    let k = g.scale;
    let source = &s.works[0];
    let source_p = (g.inspector_width - 52.)
        .min((g.field_height - 270.) / 1.5)
        .max(110.);
    let mut inspector = column![
        row![
            text(if s.exploring {
                "Exploring from"
            } else {
                "In your library"
            })
            .size(14. * k)
            .font(Font::DEFAULT)
            .color(QUIET)
            .width(Length::Fill),
            icon_action(
                state,
                Icon::ChevronLeft,
                "Back to library",
                Action::Browse,
                false
            )
        ],
        poster(state, source, source_p, "atmosphere-source"),
        text(source.title.clone())
            .size(24. * k)
            .font(BOLD)
            .color(INK),
        text(format!("{} · {}", source.year, source.genres.join(" · ")))
            .size(13. * k)
            .font(Font::DEFAULT)
            .color(QUIET)
    ]
    .spacing(9. * k);
    if s.exploring {
        inspector = inspector
            .push(text("Take it toward…").size(16. * k).font(BOLD).color(INK));
        for (i, label) in
            ["Stranger worlds", "Human connections", "Lighter after dark"]
                .iter()
                .enumerate()
        {
            inspector = inspector.push(label_action(
                state,
                *label,
                Action::Direction(i),
                s.direction == i,
            ));
        }
    } else {
        inspector = inspector
            .push(
                text(source.overview.clone())
                    .size(13. * k)
                    .font(Font::DEFAULT)
                    .color(QUIET),
            )
            .push(label_action(state, "Explore", Action::Explore, false));
    }
    let inspector = container(
        scrollable(inspector)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .padding([12. * k, 4. * k])
    .width(g.inspector_width * k)
    .height(g.field_height * k);
    let mut workarea = Row::new()
        .push(inspector)
        .spacing(10. * k)
        .height(g.field_height * k);
    let indices = overview_indices(s.direction);
    if let Some(i) = s.expanded_region {
        let mut tabs = Row::new().spacing(16. * k);
        for j in 0..3 {
            tabs = tabs.push(label_action(
                state,
                TITLES[j],
                Action::ExpandRegion(j),
                j == i,
            ));
        }
        let full_width = g.region_widths.iter().sum::<f32>() + 20.;
        let expanded = column![
            tabs,
            region(
                state,
                s,
                i,
                true,
                full_width,
                g.field_height - 42.,
                expanded_content(state, s, &g, i)
            )
        ]
        .spacing(10. * k)
        .height(g.field_height * k);
        workarea = workarea.push(expanded);
    } else {
        for i in 0..3 {
            workarea = workarea.push(region(
                state,
                s,
                i,
                false,
                g.region_widths[i],
                g.field_height,
                overview_content(state, s, &g, i, &indices),
            ));
        }
    }
    let mut saved = Row::new()
        .spacing(18. * k)
        .align_y(iced::Alignment::Center)
        .push(
            column![
                text("After the credits")
                    .size(18. * k)
                    .font(BOLD)
                    .color(INK),
                text(format!("{} saved titles", s.saved.len()))
                    .size(13. * k)
                    .font(Font::DEFAULT)
                    .color(QUIET)
            ]
            .width(g.inspector_width * k),
        );
    for id in &s.saved {
        if let Some(w) = s.works.iter().find(|w| w.id == *id) {
            saved = saved.push(
                button(
                    row![
                        image(w.poster.clone())
                            .content_fit(iced::ContentFit::Contain)
                            .height(78. * k)
                            .width(52. * k),
                        column![
                            text(w.title.clone())
                                .size(14. * k)
                                .font(Font::DEFAULT)
                                .color(INK),
                            text(w.year.to_string())
                                .size(12. * k)
                                .font(Font::DEFAULT)
                                .color(QUIET)
                        ]
                    ]
                    .spacing(8. * k)
                    .align_y(iced::Alignment::Center),
                )
                .padding(4. * k)
                .on_press(msg(Action::Inspect(w.id)))
                .style(quiet_button)
                .width(220. * k),
            );
        }
    }
    let tray = container(scrollable(saved).direction(
        scrollable::Direction::Horizontal(scrollable::Scrollbar::new()),
    ))
    .padding([10. * k, 14. * k])
    .width(Length::Fill)
    .height(108. * k)
    .style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.045, 0.04, 0.05, 0.94,
        ))),
        border: iced::Border {
            color: Color::from_rgba(0.55, 0.6, 0.64, 0.18),
            width: 1.,
            radius: 0.into(),
        },
        ..Default::default()
    });
    let scene = column![workarea, tray]
        .spacing(12. * k)
        .padding([12. * k, 20. * k]);
    container(
        scrollable(scene)
            .id("atmosphere-library")
            .on_scroll(|v| msg(Action::Scrolled(v.absolute_offset().y)))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgb8(10, 14, 20))),
        ..Default::default()
    })
    .into()
}
