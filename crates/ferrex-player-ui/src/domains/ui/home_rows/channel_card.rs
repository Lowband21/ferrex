//! Controlled Home channel cards. The parent owns selection, disclosure, image
//! demand, qualified actions and caller capture; this child only paints them.
use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{
    common::ui_utils::icon_text_with_size,
    domains::ui::{
        messages::UiMessage, widgets::keyboard_action::keyboard_action_with_id,
    },
    infra::{
        design_tokens::{SizeProvider, SurfaceTokens},
        shader_widgets::poster::{
            animation::{AnimatedPosterBounds, PosterAnimationType},
            artwork::{ReflectedArtwork, ReflectionAxis},
            poster,
        },
        theme::accent,
    },
};
use iced::{
    Alignment, Border, Color, Element, Font, Length, Padding,
    font::Weight,
    widget::{
        Id, Space, button, column, container, pin, row, shader, stack, text,
        tooltip,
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
    pub fn size(self, sizes: &SizeProvider) -> iced::Size {
        let (width, height) = match self {
            Self::Desktop => (424.0, 190.0),
            Self::TenFoot => (180.0, 328.0),
        };
        iced::Size::new(sizes.scale(width), sizes.scale(height))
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

/// One already-authorized current-item handle, shared by sharp art/reflection.
/// Both draw IDs are supplied by the owner; this view starts no image request.
pub struct Artwork {
    pub handle: iced::widget::image::Handle,
    pub poster_id: u64,
    pub reflection_id: u64,
}

/// Explicit owner-supplied presentation. These states do not imply a programme
/// fact or an action. All states retain the approved fixed artwork bounds.
pub enum ArtworkPresentation {
    Loaded(Artwork),
    /// The current-item/artwork disclosure or handle is still loading.
    Loading,
    /// A Current item exists and its artwork is known to be absent.
    KnownMissing,
    /// There is no Current item; this is not a missing-artwork diagnosis.
    NoCurrent,
}

impl ArtworkPresentation {
    fn loaded(&self) -> Option<&Artwork> {
        match self {
            Self::Loaded(artwork) => Some(artwork),
            Self::Loading | Self::KnownMissing | Self::NoCurrent => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    pub title: &'a str,
    pub series: Option<&'a str>,
    /// Already-formatted canonical coordinates, for example S02E01.
    pub episode_code: Option<&'a str>,
}

/// The owner supplies truthful loading/empty/unavailable/source status. A
/// retained Current is independent of Next or source count and is never hidden.
#[derive(Debug, Clone, Copy)]
pub enum Programme<'a> {
    Item(Item<'a>),
    Status(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub enum PlaybackLabel {
    Play,
    Resume,
}

impl PlaybackLabel {
    fn text(self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Resume => "Resume",
        }
    }
}

pub struct Playback {
    pub label: PlaybackLabel,
    pub on_press: UiMessage,
}

pub struct Props<'a> {
    pub layout: Layout,
    pub title: &'a str,
    pub current: Programme<'a>,
    pub next: Programme<'a>,
    pub artwork: ArtworkPresentation,
    pub ids: Ids,
    /// Body Open is supplied independently of playback eligibility.
    pub open: Option<UiMessage>,
    pub playback: Option<Playback>,
    pub focus: Focus,
}

/// Continue Watching shares its wide slot with ordinary media. Artwork leads;
/// the channel and its resumable programme remain readable below the image.
pub fn view_continue<'a>(
    props: Props<'a>,
    artwork: Vec<Artwork>,
    size: iced::Size,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let scale = sizes.scale;
    let primary = surfaces.primary(PRIMARY);
    let muted = surfaces.secondary(MUTED);
    let ink = surfaces.background(INK);
    let focus_color = surfaces.focus(FOCUS);
    let focus = props.focus;
    // Let the channel identity sit on its artwork. Keep the same bounded slot
    // as ordinary Continue Watching cards, with a compact programme strip.
    let art_height = (size.height - sizes.scale(128.0)).max(sizes.scale(130.0));
    let body_height = size.height - sizes.scale(48.0);
    let current = match props.current {
        Programme::Item(item) => match (item.series, item.episode_code) {
            (Some(series), Some(code)) => {
                format!("{series} · {code}\n{}", item.title)
            }
            _ => item.title.to_owned(),
        },
        Programme::Status(status) => status.to_owned(),
    };
    let next = match props.next {
        Programme::Item(item) => format!("Next · {}", item.title),
        Programme::Status(status) => status.to_owned(),
    };
    let title = container(
        text(props.title)
            .size(sizes.scale_font(22.0))
            .line_height(1.15)
            .color(primary)
            .font(Font {
                weight: Weight::Semibold,
                ..Font::DEFAULT
            }),
    )
    .width(Length::Fill)
    .max_height(sizes.scale(54.0))
    .clip(true);
    let art = stack![
        collage(artwork, size.width, art_height, ink, scale),
        container(title)
            .padding([sizes.scale(12.0), sizes.scale(16.0)])
            .width(size.width)
            .height(art_height)
            .align_y(Alignment::End),
        container(Space::new())
            .width(size.width)
            .height(art_height)
            .style(move |_| container::Style {
                border: Border {
                    color: focus_color,
                    width: if focus == Focus::None {
                        0.0
                    } else {
                        2.0 * scale
                    },
                    radius: surfaces.card_radius(12.0 * scale).into()
                },
                ..Default::default()
            }),
    ]
    .width(size.width)
    .height(art_height);
    let art: Element<'a, UiMessage> = match props.open.clone() {
        Some(message) => {
            keyboard_action_with_id(art, message, scale, props.ids.body.clone())
        }
        None => container(art).id(props.ids.body.clone()).into(),
    };
    let reading = column![
        container(
            text(current)
                .size(sizes.scale_font(15.0))
                .line_height(1.25)
                .color(primary)
        )
        .width(Length::Fill)
        .height(sizes.scale(38.0))
        .clip(true),
        clipped_line_owned(next, sizes.scale_font(13.0), muted),
    ]
    .spacing(sizes.scale(4.0))
    .padding([sizes.scale(8.0), sizes.scale(16.0)]);
    let content = column![art, reading].width(size.width).height(body_height);
    let body = button(content)
        .padding(0)
        .width(size.width)
        .height(body_height)
        .clip(true)
        .on_press_maybe(props.open.clone())
        .style(move |_, status| button::Style {
            text_color: primary,
            background: matches!(status, button::Status::Hovered)
                .then_some(Color::from_rgba(1.0, 1.0, 1.0, 0.04).into()),
            border: Border {
                color: focus_color,
                width: 0.0,
                radius: surfaces.card_radius(12.0 * scale).into(),
            },
            ..Default::default()
        });
    let body: Element<'a, UiMessage> = body.into();
    let description = format!(
        "{}{}{}",
        props.title,
        programme_description("Current", props.current),
        programme_description("Next", props.next)
    );
    let body = hint_tooltip(
        body,
        text(description).size(sizes.scale_font(16.0)),
        tooltip::Position::Top,
        scale,
    )
    .snap_within_viewport(true);
    let controls = playback(
        props.playback,
        props.ids.playback,
        props.layout,
        focus,
        sizes,
        surfaces,
    );
    let foreground = column![body, controls]
        .width(size.width)
        .height(size.height);
    // Keep the composed card inside ordinary widget clipping. The legacy
    // reflected-poster shader can paint beyond a scrolled row's bounds.
    container(foreground)
        .id(props.ids.slot)
        .width(size.width)
        .height(size.height)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(ink.into()),
            text_color: Some(primary),
            border: Border {
                color: surfaces.surface(EDGE),
                width: scale,
                radius: surfaces.card_radius(12.0 * scale).into(),
            },
            ..Default::default()
        })
        .into()
}

fn clipped_line_owned<'a>(
    content: String,
    size: f32,
    color: Color,
) -> Element<'a, UiMessage> {
    container(
        text(content)
            .size(size)
            .color(color)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(size * 1.3)
    .clip(true)
    .into()
}

fn collage<'a>(
    artwork: Vec<Artwork>,
    width: f32,
    height: f32,
    ink: Color,
    scale: f32,
) -> Element<'a, UiMessage> {
    let count = artwork.len();
    let mut tiles = row![];
    for art in artwork {
        tiles = tiles.push(
            iced::widget::image(art.handle)
                .content_fit(iced::ContentFit::Cover)
                .width(width / count as f32)
                .height(height),
        );
    }
    let mut layers = stack![
        container(tiles)
            .width(width)
            .height(height)
            .style(move |_| container::Style {
                background: Some(ink.into()),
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

pub fn view<'a>(
    props: Props<'a>,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let size = props.layout.size(sizes);
    let focus = props.focus;
    let scale = sizes.scale;
    let footer_height = sizes.scale(48.0);
    let body_height = (size.height - footer_height).max(1.0);
    let ink = surfaces.background(INK);
    let primary = surfaces.primary(PRIMARY);
    let muted = surfaces.secondary(MUTED);
    let focus_color = surfaces.focus(FOCUS);
    let heading_size = match props.layout {
        Layout::Desktop => 18.0,
        Layout::TenFoot => 20.0,
    };
    let heading = row![
        clipped_line(props.title, sizes.scale_font(heading_size), primary),
        icon_text_with_size(
            lucide_icons::Icon::ChevronRight,
            sizes.scale_font(16.0)
        )
        .color(focus_color),
    ]
    .spacing(sizes.scale(8.0))
    .align_y(Alignment::Center);
    let body: Element<'a, UiMessage> = match props.layout {
        Layout::Desktop => column![
            heading,
            row![
                portrait(&props.artwork, 56.0, 84.0, 12.0, sizes, surfaces),
                programme(
                    "Current",
                    props.current,
                    props.layout,
                    sizes,
                    surfaces
                ),
                programme("Next", props.next, props.layout, sizes, surfaces),
            ]
            .spacing(sizes.scale(12.0)),
        ]
        .spacing(sizes.scale(8.0))
        .padding(
            Padding::ZERO
                .top(sizes.scale(12.0))
                .left(sizes.scale(12.0))
                .right(sizes.scale(12.0)),
        )
        .height(body_height)
        .into(),
        Layout::TenFoot => column![
            container(portrait(
                &props.artwork,
                88.0,
                132.0,
                14.0,
                sizes,
                surfaces
            ))
            .width(Length::Fill)
            .height(sizes.scale(146.0))
            .padding(
                Padding::ZERO.top(sizes.scale(8.0)).bottom(sizes.scale(6.0))
            )
            .align_x(Alignment::Center),
            container(heading)
                .padding([0.0, sizes.scale(10.0)])
                .height(sizes.scale(28.0)),
            container(
                column![
                    programme(
                        "Current",
                        props.current,
                        props.layout,
                        sizes,
                        surfaces
                    ),
                    programme(
                        "Next",
                        props.next,
                        props.layout,
                        sizes,
                        surfaces
                    ),
                ]
                .spacing(sizes.scale(6.0))
            )
            .padding([0.0, sizes.scale(10.0)]),
        ]
        .height(body_height)
        .into(),
    };
    let body = button(body)
        .width(Length::Fill)
        .height(body_height)
        .padding(0)
        .clip(true)
        .on_press_maybe(props.open.clone())
        .style(move |_, status| button::Style {
            text_color: primary,
            background: matches!(status, button::Status::Hovered)
                .then_some(Color::from_rgba(1.0, 1.0, 1.0, 0.035).into()),
            border: Border {
                color: if focus == Focus::Body {
                    focus_color
                } else {
                    Color::TRANSPARENT
                },
                width: if focus == Focus::Body {
                    2.0 * scale
                } else {
                    0.0
                },
                radius: 0.0.into(),
            },
            ..Default::default()
        });
    let body: Element<'a, UiMessage> = match props.open {
        Some(message) => {
            keyboard_action_with_id(body, message, scale, props.ids.body)
        }
        None => container(body).id(props.ids.body).into(),
    };
    let mut full_text = props.title.to_owned();
    full_text.push_str(&programme_description("Current", props.current));
    full_text.push_str(&programme_description("Next", props.next));
    // Keep full native text and a full-title tooltip; only the reading plane is
    // clipped. No destructive title truncation or fabricated shortened identity.
    let body = hint_tooltip(
        body,
        text(full_text).size(sizes.scale_font(16.0)).color(primary),
        tooltip::Position::Top,
        scale,
    )
    .snap_within_viewport(true);
    let playback = playback(
        props.playback,
        props.ids.playback,
        props.layout,
        focus,
        sizes,
        surfaces,
    );
    let foreground = column![body, playback]
        .width(size.width)
        .height(size.height);
    let plane = reflection(&props.artwork, size, sizes, ink);
    let edge = container(Space::new())
        .width(size.width)
        .height(size.height)
        .style(move |_| container::Style {
            border: Border {
                color: if focus != Focus::None {
                    focus_color
                } else {
                    EDGE
                },
                width: scale,
                radius: surfaces.card_radius(4.0 * scale).into(),
            },
            ..Default::default()
        });
    container(stack![plane, foreground, edge])
        .id(props.ids.slot)
        .width(size.width)
        .height(size.height)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(surfaces.surface(READING).into()),
            text_color: Some(muted),
            border: Border {
                color: if focus != Focus::None {
                    focus_color
                } else {
                    EDGE
                },
                width: scale,
                radius: surfaces.card_radius(4.0 * scale).into(),
            },
            ..Default::default()
        })
        .into()
}

fn clipped_line<'a>(
    content: &'a str,
    size: f32,
    color: Color,
) -> Element<'a, UiMessage> {
    container(
        text(content)
            .size(size)
            .color(color)
            .line_height(1.2)
            .wrapping(text::Wrapping::None)
            .font(Font {
                weight: Weight::Semibold,
                ..Font::DEFAULT
            }),
    )
    .width(Length::Fill)
    .height(size * 1.2)
    .clip(true)
    .into()
}

fn programme<'a>(
    cue: &'static str,
    programme: Programme<'a>,
    layout: Layout,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let primary = surfaces.primary(PRIMARY);
    let muted = surfaces.secondary(MUTED);
    let (title, item) = match programme {
        Programme::Item(item) => (item.title, Some(item)),
        Programme::Status(status) => (status, None),
    };
    let (title_size, meta_size, cue_size) = match layout {
        Layout::Desktop => (16.0, 12.0, 11.0),
        Layout::TenFoot => (18.0, 14.0, 12.0),
    };
    let title_size = sizes.scale_font(title_size);
    let title_color = if item.is_some() { primary } else { muted };
    let caption: Element<'a, UiMessage> = match layout {
        Layout::TenFoot => row![
            text(cue).size(sizes.scale_font(cue_size)).color(muted),
            clipped_line(title, title_size, title_color),
        ]
        .spacing(sizes.scale(5.0))
        .align_y(Alignment::Center)
        .into(),
        Layout::Desktop => column![
            text(cue).size(sizes.scale_font(cue_size)).color(muted),
            container(
                text(title)
                    .size(title_size)
                    .line_height(1.25)
                    .color(title_color)
                    .font(Font {
                        weight: Weight::Semibold,
                        ..Font::DEFAULT
                    })
            )
            .width(Length::Fill)
            .height(title_size * 2.5)
            .clip(true),
        ]
        .spacing(sizes.scale(3.0))
        .into(),
    };
    let meta_size = sizes.scale_font(meta_size);
    let identity: Element<'a, UiMessage> = if let Some(item) = item {
        let mut identity = iced::widget::Row::new().align_y(Alignment::Center);
        if let Some(series) = item.series {
            identity = identity.push(clipped_line(series, meta_size, muted));
        }
        if let Some(code) = item.episode_code {
            if item.series.is_some() {
                identity =
                    identity.push(text(" · ").size(meta_size).color(muted));
            }
            identity = identity.push(
                text(code)
                    .size(meta_size)
                    .color(muted)
                    .wrapping(text::Wrapping::None),
            );
        }
        container(identity)
            .height(meta_size * 1.35)
            .width(Length::Fill)
            .clip(true)
            .into()
    } else {
        Space::new().height(meta_size * 1.35).into()
    };
    column![caption, identity]
        .spacing(sizes.scale(1.0))
        .width(Length::Fill)
        .into()
}

fn programme_description(cue: &str, programme: Programme<'_>) -> String {
    match programme {
        Programme::Item(item) => format!(
            "\n{cue}: {}{}{}",
            item.title,
            item.series
                .map_or_else(String::new, |series| format!(" · {series}")),
            item.episode_code
                .map_or_else(String::new, |code| format!(" · {code}"))
        ),
        Programme::Status(status) => format!("\n{cue}: {status}"),
    }
}

fn portrait<'a>(
    artwork: &ArtworkPresentation,
    width: f32,
    height: f32,
    caption_size: f32,
    sizes: &SizeProvider,
    surfaces: SurfaceTokens,
) -> Element<'a, UiMessage> {
    let width = sizes.scale(width);
    let height = sizes.scale(height);
    if let Some(artwork) = artwork.loaded() {
        poster(artwork.handle.clone(), Some(artwork.poster_id))
            .with_tight_bounds(AnimatedPosterBounds::new(width, height))
            .radius(sizes.scale(2.0))
            .with_animation(PosterAnimationType::None)
            .hover_scale_enabled(false)
            .into()
    } else {
        let known_missing =
            matches!(artwork, ArtworkPresentation::KnownMissing);
        let content: Element<'a, UiMessage> = if known_missing {
            text("Missing\nposter")
                .size(sizes.scale_font(caption_size))
                .line_height(1.4)
                .color(surfaces.secondary(MUTED))
                .align_x(iced::alignment::Horizontal::Center)
                .into()
        } else {
            Space::new().into()
        };
        container(content)
            .width(width)
            .height(height)
            .center_x(width)
            .center_y(height)
            .style(move |_| container::Style {
                background: Some(
                    surfaces
                        .surface(if known_missing {
                            Color::from_rgb8(34, 52, 59)
                        } else {
                            READING
                        })
                        .into(),
                ),
                ..Default::default()
            })
            .into()
    }
}

fn reflection<'a>(
    artwork: &ArtworkPresentation,
    size: iced::Size,
    sizes: &SizeProvider,
    ink: Color,
) -> Element<'a, UiMessage> {
    let Some(artwork) = artwork.loaded() else {
        return container(Space::new())
            .width(size.width)
            .height(size.height)
            .style(move |_| container::Style {
                background: Some(ink.into()),
                ..Default::default()
            })
            .into();
    };
    // Pin only the reflected half of the existing material into the reading
    // plane. Its sharp source remains the same 2:3 crop as the visible poster.
    let extent = size.width * 1.5;
    let plane = shader(ReflectedArtwork {
        handle: artwork.handle.clone(),
        id: artwork.reflection_id,
        axis: ReflectionAxis::Below,
        extent,
        blur_radius: sizes.scale(24.0),
        fallback: ink,
    })
    .width(size.width)
    .height(extent + size.height);
    container(pin(plane).y(-extent).width(size.width).height(size.height))
        .width(size.width)
        .height(size.height)
        .clip(true)
        .into()
}

fn playback<'a>(
    playback: Option<Playback>,
    id: Id,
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
    let label_size = sizes.scale_font(match layout {
        Layout::Desktop => 13.0,
        Layout::TenFoot => 18.0,
    });
    let control = button(
        row![
            icon_text_with_size(
                lucide_icons::Icon::Play,
                sizes.scale_font(15.0)
            ),
            text(playback.label.text()).size(label_size),
        ]
        .spacing(sizes.scale(6.0))
        .align_y(Alignment::Center),
    )
    .on_press(playback.on_press.clone())
    .height(sizes.scale(36.0))
    .padding([sizes.scale(6.0), sizes.scale(10.0)])
    .style(move |_, status| button::Style {
        text_color: primary,
        background: Some(
            if status == button::Status::Hovered {
                accent().scale_alpha(0.88)
            } else {
                accent().scale_alpha(0.72)
            }
            .into(),
        ),
        border: Border {
            color: if focus == Focus::Playback {
                focus_color
            } else {
                EDGE
            },
            width: if focus == Focus::Playback {
                2.0 * scale
            } else {
                scale
            },
            radius: surfaces.control_radius(2.0 * scale).into(),
        },
        ..Default::default()
    });
    let control = keyboard_action_with_id(
        container(control).height(height).center_y(height),
        playback.on_press,
        scale,
        id,
    );
    container(control)
        .width(Length::Fill)
        .height(height)
        .padding([0.0, sizes.scale(10.0)])
        .align_x(match layout {
            Layout::Desktop => Alignment::End,
            Layout::TenFoot => Alignment::Start,
        })
        .into()
}
