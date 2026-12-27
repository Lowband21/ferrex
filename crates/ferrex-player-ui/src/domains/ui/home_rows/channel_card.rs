//! The same programme, progress and controls appear in both Home rows. The
//! runtime supplies measured, authorized data and qualifies every action.
use super::{ChannelCardStatus, ChannelSlot};
use crate::domains::ui::views::components::primitives::{
    ControlRole, ControlState, ControlStyle, hint_tooltip,
};
use crate::{
    common::ui_utils::{elide_label, icon_text_with_size},
    domains::ui::{
        messages::UiMessage,
        theme,
        widgets::keyboard_action::{
            Ring, couch_cover, keyboard_action_with_ring,
        },
    },
    infra::design_tokens::{SizeProvider, SurfaceTokens},
};
use ferrex_player_kit::picture;
use iced::{
    Alignment, Border, Color, Element, Font, Length, Padding, Size,
    border::Radius,
    font::Weight,
    widget::{
        Id, Space, button, column, container, pin, progress_bar, row, stack,
        text, tooltip,
    },
};

const INK: Color = Color::from_rgb8(10, 17, 23);
const READING: Color = Color::from_rgb8(20, 35, 42);
const PRIMARY: Color = Color::from_rgb8(242, 242, 235);
const MUTED: Color = Color::from_rgb8(179, 192, 194);
const EDGE: Color = Color::from_rgb8(41, 60, 68);
const FOCUS: Color = Color::from_rgb8(133, 198, 200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Desktop,
    TenFoot,
}

impl Layout {
    /// Approved logical baseline, scaled by the app's existing SizeProvider.
    pub fn size(self, sizes: &SizeProvider) -> Size {
        let (width, height) = match self {
            Self::Desktop => (424.0, 190.0),
            Self::TenFoot => (180.0, 328.0),
        };
        Size::new(sizes.scale(width), sizes.scale(height))
    }

    /// Gives a part of the card its place for the keyboard. Its ring is as
    /// round as that part.
    fn action<'a>(
        self,
        content: impl Into<Element<'a, UiMessage>>,
        message: UiMessage,
        scale: f32,
        id: Id,
        corner: f32,
    ) -> Element<'a, UiMessage> {
        match self {
            Self::Desktop => {
                let ring = Ring::Inside { corner };
                keyboard_action_with_ring(content, message, scale, id, ring)
            }
            Self::TenFoot => couch_cover(content, message, scale, id, corner),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    None,
    Body,
    Playback,
}

/// These are supplied qualified row/slot/action widget identities, never raw
/// directory ordinals. The slot ID also lets the parent measure actual clipping.
pub struct Ids {
    pub slot: Id,
    pub body: Id,
    pub playback: Id,
}

pub struct Artwork {
    pub handle: iced::widget::image::Handle,
    pub crop: Option<ferrex_core::api::types::artwork::ArtworkCrop>,
}

impl Artwork {
    fn image<'a>(
        &self,
        size: Size,
        corners: impl Into<Radius>,
    ) -> Element<'a, UiMessage> {
        super::super::artwork::card_image(
            self.handle.clone(),
            self.crop,
            size,
            corners,
        )
    }
}

#[derive(Clone, Copy)]
struct Programme<'a> {
    title: &'a str,
    series: Option<&'a str>,
    code: Option<&'a str>,
}
impl Programme<'_> {
    fn description(self) -> String {
        [self.series, self.code, Some(self.title)]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

pub struct Content<'a> {
    title: &'a str,
    current: Option<Programme<'a>>,
    next: Option<Programme<'a>>,
    status: Option<&'static str>,
    has_position: bool,
    progress: Option<f32>,
}

impl<'a> Content<'a> {
    pub fn from_slot(
        state: &'a crate::state::State,
        slot: &ChannelSlot,
    ) -> Self {
        let Some(card) = super::channel_slot_card(state, slot) else {
            let unavailable = super::channel_slot_status(state, slot)
                == Some(ChannelCardStatus::Unavailable);
            let name = super::runtime::channels::loading_title(state, slot);
            return Self {
                title: if unavailable {
                    "Channel unavailable"
                } else {
                    name.unwrap_or("Loading channel…")
                },
                current: None,
                next: None,
                status: name.map(|_| "Loading programme…"),
                has_position: false,
                progress: None,
            };
        };
        let programme =
            |item: &'a ferrex_player_api::channels::ChannelSummaryItemV1| {
                let meta = super::channel_programme_metadata(state, slot, item);
                (!meta.unavailable).then_some(Programme {
                    title: &item.title,
                    series: meta.series,
                    code: meta.episode_code,
                })
            };
        let current = card.current.and_then(programme);
        let next = card.next.and_then(programme);
        let status = if card.current.is_some() && current.is_none() {
            Some("Programme unavailable")
        } else if current.is_some() || next.is_some() {
            None
        } else if card.source_count == 0 || card.future_empty {
            Some("No programmes scheduled")
        } else if card.preview_stale {
            Some("Preview unavailable")
        } else {
            Some("No current programme")
        };
        Self {
            title: card.title,
            current,
            next,
            status,
            has_position: card.has_position && current.is_some(),
            progress: card.progress.filter(|_| current.is_some()),
        }
    }
    fn description(&self) -> String {
        let mut label = self.title.to_owned();
        if let Some(item) = self.current {
            label.push_str(&format!("\nNow playing · {}", item.description()));
        } else if let Some(status) = self.status {
            label.push('\n');
            label.push_str(status);
        }
        if let Some(item) = self.next {
            label.push_str(&format!("\nUp next · {}", item.description()));
        }
        label
    }
}

pub struct Props<'a> {
    pub layout: Layout,
    pub content: Content<'a>,
    pub ids: Ids,
    pub open: Option<UiMessage>,
    pub playback: Option<UiMessage>,
    pub focus: Focus,
    /// How round the card is, as the cards beside it.
    pub corner: f32,
}

/// The current episode keeps its series and episode coordinates even before
/// poster hydration finishes. Optional information yields space first on a
/// short TV row. Reading the full tooltip never requires starting playback.
fn caption<'a>(
    content: &Content<'a>,
    layout: Layout,
    height: f32,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let primary = surfaces.primary(PRIMARY);
    let muted = surfaces.secondary(MUTED);
    let tv = layout == Layout::TenFoot;
    let title_size = sizes.scale_font(if tv { 21.0 } else { 22.0 });
    let main_size = sizes.scale_font(if tv { 18.0 } else { 16.0 });
    let meta_size = sizes.scale_font(if tv { 16.0 } else { 14.0 });
    let gap = sizes.scale(4.0);
    let mut lines = column![
        row![
            caption_line(
                content.title.to_owned(),
                title_size,
                primary,
                Weight::Semibold
            ),
            icon_text_with_size(
                lucide_icons::Icon::ChevronRight,
                sizes.scale_font(17.0)
            )
            .color(muted),
        ]
        .spacing(gap)
        .align_y(Alignment::Center)
    ]
    .spacing(gap);
    let mut left = height - title_size * 1.2 - gap;
    if let Some(item) = content.current {
        if let Some(code) = item.code {
            let header = row![
                text(code)
                    .size(meta_size)
                    .color(surfaces.focus(FOCUS))
                    .wrapping(text::Wrapping::None),
                caption_line(
                    item.series.unwrap_or(item.title).to_owned(),
                    main_size,
                    primary,
                    Weight::Semibold,
                ),
            ]
            .spacing(sizes.scale(8.0))
            .align_y(Alignment::Center);
            lines = lines.push(header);
            left -= main_size * 1.3 + gap;
            if item.series.is_some() && left >= meta_size * 1.3 {
                lines = lines.push(caption_line(
                    item.title.to_owned(),
                    meta_size,
                    muted,
                    Weight::Normal,
                ));
                left -= meta_size * 1.3 + gap;
            }
        } else {
            lines = lines.push(caption_line(
                item.title.to_owned(),
                main_size,
                primary,
                Weight::Normal,
            ));
            left -= main_size * 1.3 + gap;
        }
    } else if let Some(status) = content.status {
        lines = lines.push(caption_line(
            status.to_owned(),
            main_size,
            muted,
            Weight::Normal,
        ));
        left -= main_size * 1.3 + gap;
    }
    if let Some(item) = content.next
        && left >= meta_size * 1.3
    {
        lines = lines.push(caption_line(
            format!("Up next · {}", item.description()),
            meta_size,
            muted,
            Weight::Normal,
        ));
    }
    container(lines)
        .width(Length::Fill)
        .height(height.max(1.0))
        .clip(true)
        .into()
}

/// Wide Resume matches the adjacent movie and series art, reading area and
/// progress bar. Only the artwork is the native detail focus target.
pub fn view_continue<'a>(
    props: Props<'a>,
    artwork: Vec<Artwork>,
    size: Size,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let scale = sizes.scale;
    let corner = surfaces.card_radius(props.corner);
    let ink = surfaces.background(INK);
    let wide_height = (size.width * 0.41).clamp(130.0 * scale, 220.0 * scale);
    let body_height = (size.height - 48.0 * scale).max(1.0);
    let art_height = wide_height.min((body_height - 98.0 * scale).max(1.0));
    let header = container(
        row![
            icon_text_with_size(
                lucide_icons::Icon::MonitorPlay,
                sizes.scale_font(15.0)
            ),
            text("Channel").size(sizes.scale_font(13.0))
        ]
        .spacing(6.0 * scale)
        .align_y(Alignment::Center),
    )
    .padding([4.0 * scale, 9.0 * scale])
    .style(move |_| container::Style {
        background: Some(INK.scale_alpha(0.86).into()),
        text_color: Some(PRIMARY),
        border: Border {
            radius: surfaces.control_radius(0.0).into(),
            ..Default::default()
        },
        ..Default::default()
    });
    let mut art = stack![collage(
        artwork,
        props.content.title,
        Size::new(size.width, art_height),
        corner,
        ink,
        scale
    )];
    if art_height > 44.0 * scale {
        art = art.push(container(header).padding(12.0 * scale));
    }
    let focused = props.focus == Focus::Body;
    let art = art
        .push(
            container(Space::new())
                .width(size.width)
                .height(art_height)
                .style(move |_| container::Style {
                    border: Border {
                        color: surfaces.focus(FOCUS),
                        width: if focused { 3.0 * scale } else { 0.0 },
                        radius: corner.into(),
                    },
                    ..Default::default()
                }),
        )
        .width(size.width)
        .height(art_height);
    let art: Element<'a, UiMessage> = match props.open.clone() {
        Some(message) => {
            let id = props.ids.body.clone();
            props.layout.action(art, message, scale, id, corner)
        }
        None => container(art).id(props.ids.body.clone()).into(),
    };
    let pad = 16.0 * scale;
    let caption_height = (body_height - art_height - 22.0 * scale).max(1.0);
    let reading = container(column![
        caption(
            &props.content,
            props.layout,
            caption_height,
            sizes,
            surfaces
        ),
        Space::new().height(Length::Fill),
        progress(props.content.progress, scale),
    ])
    .height((body_height - art_height).max(1.0))
    .width(size.width)
    .padding(
        Padding::ZERO
            .top(10.0 * scale)
            .left(pad)
            .right(pad)
            .bottom(4.0 * scale),
    )
    .clip(true);
    let body = column![art, reading].width(size.width).height(body_height);
    frame(props, body.into(), size, true, sizes, surfaces)
}

fn progress<'a>(fraction: Option<f32>, scale: f32) -> Element<'a, UiMessage> {
    let Some(fraction) = fraction else {
        return Space::new().height(4.0 * scale).into();
    };
    progress_bar(0.0..=1.0, fraction.clamp(0.0, 1.0))
        .girth(4.0 * scale)
        .style(theme::Progress::style())
        .into()
}

fn caption_line<'a>(
    content: String,
    size: f32,
    color: Color,
    weight: Weight,
) -> Element<'a, UiMessage> {
    let font = Font {
        weight,
        ..Font::with_name("Inter")
    };
    let height = if weight == Weight::Semibold { 1.2 } else { 1.3 };
    // Fit after the episode code and chevron have taken their space. Retain
    // the shaped line across Home redraws until its inputs or bounds change.
    let line = iced::widget::lazy(
        (content, size.to_bits(), weight),
        move |(value, ..)| {
            let value = value.replace(['\r', '\n'], " ");
            iced::widget::responsive(move |bounds| {
                text(elide_label(&value, bounds.width, size, font))
                    .size(size)
                    .font(font)
                    .shaping(iced::advanced::text::Shaping::Advanced)
                    .line_height(height)
                    .wrapping(text::Wrapping::None)
                    .into()
            })
        },
    );
    container(line)
        .style(move |_| container::Style {
            text_color: Some(color),
            ..Default::default()
        })
        .width(Length::Fill)
        .height(size * height)
        .clip(true)
        .into()
}

/// The corners that the upper part of a card shares with it.
fn upper(corner: f32) -> Radius {
    Radius {
        top_left: corner,
        top_right: corner,
        ..Radius::default()
    }
}

/// The pictures touch each other and what is below them. Only together they
/// have the upper corners of the card.
fn collage<'a>(
    artwork: Vec<Artwork>,
    title: &str,
    size: Size,
    corner: f32,
    ink: Color,
    scale: f32,
) -> Element<'a, UiMessage> {
    let Size { width, height } = size;
    let upper = upper(corner);
    let count = artwork.len();
    if count == 0 {
        return crate::domains::ui::channels::mark::mark(title, size, upper);
    }
    let mut tiles = row![];
    for (index, art) in artwork.into_iter().enumerate() {
        let mut corners = Radius::default();
        if index == 0 {
            corners.top_left = corner;
        }
        if index + 1 == count {
            corners.top_right = corner;
        }
        let size = Size::new(width / count as f32, height);
        tiles = tiles.push(art.image(size, corners));
    }
    let mut layers = stack![
        container(tiles)
            .width(width)
            .height(height)
            .style(move |_| container::Style {
                background: Some(ink.into()),
                border: Border {
                    radius: upper,
                    ..Default::default()
                },
                ..Default::default()
            })
    ];
    // A narrow translucent fold softens the join without muddying either image.
    if count > 1 {
        let seam_width = 32.0 * scale;
        for seam in 1..count {
            let fold = container(Space::new())
                .width(seam_width)
                .height(height)
                .style(move |_| container::Style {
                    background: Some(
                        iced::gradient::Linear::new(iced::Radians::PI / 2.0)
                            .add_stop(0.0, ink.scale_alpha(0.0))
                            .add_stop(0.5, ink.scale_alpha(0.65))
                            .add_stop(1.0, ink.scale_alpha(0.0))
                            .into(),
                    ),
                    ..Default::default()
                });
            layers = layers.push(
                pin(fold)
                    .x(width * seam as f32 / count as f32 - seam_width / 2.0)
                    .width(width)
                    .height(height),
            );
        }
    }
    let fade =
        container(Space::new())
            .width(width)
            .height(height)
            .style(move |_| container::Style {
                background: Some(
                    iced::gradient::Linear::new(iced::Radians::PI)
                        .add_stop(0.4, ink.scale_alpha(0.0))
                        .add_stop(0.75, ink.scale_alpha(0.65))
                        .add_stop(1.0, ink.scale_alpha(0.96))
                        .into(),
                ),
                ..Default::default()
            });
    layers.push(fade).width(width).height(height).into()
}
/// The shelf keeps a portrait for the current programme. The title and
/// playback target keep their bounds through loading and failed image reads.
pub fn view<'a>(
    props: Props<'a>,
    artwork: Option<Artwork>,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let size = props.layout.size(sizes);
    let s = sizes.scale;
    let body_height = size.height - 48.0 * s;
    let portrait = |width: f32, height: f32| -> Element<'a, UiMessage> {
        let size = Size::new(width, height);
        let corner = picture::corner(size);
        if let Some(art) = &artwork {
            art.image(size, corner)
        } else {
            crate::domains::ui::channels::mark::mark(
                props.content.title,
                size,
                corner,
            )
        }
    };
    let body: Element<'a, UiMessage> = match props.layout {
        Layout::Desktop => column![
            row![
                portrait(80.0 * s, 120.0 * s),
                caption(
                    &props.content,
                    props.layout,
                    120.0 * s,
                    sizes,
                    surfaces
                )
            ]
            .spacing(14.0 * s),
            Space::new().height(Length::Fill),
            progress(props.content.progress, s),
        ]
        .padding(Padding::ZERO.top(10.0 * s).left(14.0 * s).right(14.0 * s))
        .height(body_height)
        .into(),
        Layout::TenFoot => column![
            container(portrait(90.0 * s, 135.0 * s)).center_x(Length::Fill),
            caption(&props.content, props.layout, 108.0 * s, sizes, surfaces),
            Space::new().height(Length::Fill),
            progress(props.content.progress, s),
        ]
        .spacing(6.0 * s)
        .padding(Padding::ZERO.top(8.0 * s).left(10.0 * s).right(10.0 * s))
        .height(body_height)
        .into(),
    };
    frame(props, body, size, false, sizes, surfaces)
}

fn frame<'a>(
    props: Props<'a>,
    body: Element<'a, UiMessage>,
    size: Size,
    wide: bool,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let s = sizes.scale;
    let body_height = (size.height - 48.0 * s).max(1.0);
    let primary = surfaces.primary(PRIMARY);
    let focus = props.focus;
    let focus_color = surfaces.focus(FOCUS);
    let corner = surfaces.card_radius(props.corner);
    let button = button(body)
        .width(size.width)
        .height(body_height)
        .padding(0)
        .clip(true)
        .on_press_maybe(props.open.clone())
        .style(move |_, status| button::Style {
            text_color: primary,
            background: matches!(status, button::Status::Hovered)
                .then_some(Color::from_rgba(1.0, 1.0, 1.0, 0.06).into()),
            border: iced::border::rounded(upper(corner)),
            ..Default::default()
        });
    let body: Element<'a, UiMessage> = if wide {
        button.into()
    } else if let Some(open) = props.open {
        props.layout.action(button, open, s, props.ids.body, corner)
    } else {
        container(button).id(props.ids.body).into()
    };
    let body = hint_tooltip(
        body,
        text(props.content.description()).size(sizes.scale_font(16.0)),
        tooltip::Position::Top,
        s,
    )
    .snap_within_viewport(true);
    let label = if props.content.has_position {
        "Resume"
    } else {
        "Play"
    };
    let controls = playback(
        props.playback,
        props.ids.playback,
        label,
        props.layout,
        focus,
        sizes,
        surfaces,
    );
    container(column![body, controls])
        .id(props.ids.slot)
        .width(size.width)
        .height(size.height)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(surfaces.background(INK).into()),
            text_color: Some(primary),
            border: Border {
                color: if focus == Focus::Body && !wide {
                    focus_color
                } else {
                    surfaces.surface(EDGE)
                },
                width: if focus == Focus::Body && !wide {
                    2.5 * s
                } else {
                    s
                },
                radius: corner.into(),
            },
            ..Default::default()
        })
        .into()
}

fn playback<'a>(
    playback: Option<UiMessage>,
    id: Id,
    label: &'static str,
    layout: Layout,
    focus: Focus,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let height = sizes.scale(48.0);
    let Some(playback) = playback else {
        return Space::new().height(height).into();
    };
    let scale = sizes.scale;
    let primary = surfaces.primary(PRIMARY);
    let focus_color = surfaces.focus(FOCUS);
    let [r, g, b, _] = focus_color.into_linear();
    let selected_text = if 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 {
        Color::BLACK
    } else {
        Color::WHITE
    };
    let label_size = sizes.scale_font(match layout {
        Layout::Desktop => 14.0,
        Layout::TenFoot => 18.0,
    });
    let square = ControlStyle::desktop(sizes).button(
        ControlRole::Secondary,
        ControlState {
            focused: focus == Focus::Playback,
            selected: false,
        },
    );
    let control = button(
        row![
            icon_text_with_size(
                lucide_icons::Icon::Play,
                sizes.scale_font(15.0)
            ),
            text(label).size(label_size),
        ]
        .spacing(sizes.scale(6.0))
        .align_y(Alignment::Center),
    )
    .on_press(playback.clone())
    .height(sizes.scale(36.0))
    .padding([sizes.scale(6.0), sizes.scale(10.0)])
    .style(move |theme, status| {
        if layout == Layout::Desktop {
            return square(theme, status);
        }
        let selected = focus == Focus::Playback
            || matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
        button::Style {
            text_color: if selected { selected_text } else { primary },
            background: Some(
                if selected {
                    focus_color
                } else {
                    surfaces.surface(READING)
                }
                .into(),
            ),
            border: Border {
                color: if selected {
                    focus_color
                } else {
                    surfaces.border(EDGE)
                },
                width: scale,
                radius: surfaces.control_radius(0.0).into(),
            },
            ..Default::default()
        }
    });
    let control: Element<'a, UiMessage> = match layout {
        Layout::Desktop => control.into(),
        // On television the ring keeps a distance from the button.
        Layout::TenFoot => {
            container(control).height(height).center_y(height).into()
        }
    };
    let control = layout.action(control, playback, scale, id, 0.0);
    container(control)
        .width(Length::Fill)
        .height(height)
        .padding([
            0.0,
            sizes.scale(if layout == Layout::Desktop {
                16.0
            } else {
                10.0
            }),
        ])
        .align_x(Alignment::Start)
        .align_y(Alignment::Center)
        .into()
}
