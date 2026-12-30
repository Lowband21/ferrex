//! Distance presentation only. Media, actions and image authority stay owned by
//! the caller and the ordinary native poster/library components.
pub mod editor;
pub mod input_scope;
pub mod measure;
pub mod navigation;
pub mod poster_reveal;
use crate::{
    domains::ui::{
        messages::UiMessage,
        views::components::primitives::{ControlRole, couch_choice},
        widgets::{
            image_for::ImageFor,
            keyboard_action::{couch_action, couch_cover},
        },
    },
    infra::shader_widgets::poster::{PosterInstanceKey, PosterOwner},
    state::State,
};
use ferrex_core::player_prelude::{ImageSize, MediaID, Priority};
use ferrex_player_kit::{color::mix, picture, tone, word};
use iced::{
    Border, Color, Element, Length, Size,
    widget::{button, column, container, text},
};

/// The line around a control. It is seen from across the room, so it is a
/// little lighter than on a desk.
pub fn edge() -> Color {
    mix(tone::seam_strong(), word::dim(), 0.12)
}

/// Fallback until a couch route measures its own content viewport.
pub fn content_height(state: &State) -> f32 {
    state.window_size.height.max(1.0)
}

fn poster_caption_height(scale: f32) -> f32 {
    // Two native title lines, one metadata line and their inner gap.
    (54.0 + 22.0 + 2.0) * scale
}

pub fn poster_actions_height(scale: f32) -> f32 {
    56.0 * scale
}

/// The same reservation is used by rendering, focus and viewport demand.
pub fn portrait_card_height(width: f32, scale: f32) -> f32 {
    let focus_padding = 4.0 * scale;
    let art_height = (width - 2.0 * focus_padding).max(1.0) * 1.5;
    art_height
        + poster_caption_height(scale)
        + 2.0 * 4.0 * scale
        + 2.0 * focus_padding
}

fn poster_caption<'a>(
    title: String,
    metadata: String,
    width: f32,
    scale: f32,
    browse: bool,
) -> Element<'a, UiMessage> {
    let subtitle: Element<'a, UiMessage> = if browse {
        crate::domains::ui::views::library_surface::card_text::facts(
            None,
            metadata,
            18.0 * scale,
            word::soft(),
        )
    } else {
        label(metadata, 18.0 * scale)
            .line_height(1.2)
            .wrapping(iced::widget::text::Wrapping::None)
            .color(word::soft())
            .into()
    };
    column![
        container(
            label(title, 22.0 * scale)
                .line_height(1.2)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
        )
        .width(width)
        .height(54.0 * scale)
        .clip(true),
        container(subtitle)
            .width(width)
            .height(22.0 * scale)
            .clip(true),
    ]
    .spacing(2.0 * scale)
    .width(width)
    .height(poster_caption_height(scale))
    .into()
}

/// A Home row measures its actual tallest native caption rather than reserving
/// empty metadata or a second title line on every poster.
fn natural_poster_caption<'a>(
    title: String,
    metadata: String,
    width: f32,
    scale: f32,
) -> Element<'a, UiMessage> {
    let mut caption = column![
        label(title, 22.0 * scale)
            .line_height(1.2)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
            .width(width)
            .align_x(iced::Alignment::Center),
    ]
    .spacing(2.0 * scale)
    .width(width);
    if !metadata.trim().is_empty() {
        caption = caption.push(
            container(
                label(metadata, 18.0 * scale)
                    .line_height(1.2)
                    .wrapping(iced::widget::text::Wrapping::None)
                    .color(word::soft()),
            )
            .center_x(width)
            .clip(true),
        );
    }
    caption.into()
}

pub fn label<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
    size: f32,
) -> iced::widget::Text<'a> {
    text(value)
        .font(iced::Font::with_name("Inter"))
        .size(size)
        .color(word::text())
}

/// How round a [`frame`] around a cover of this size is.
pub fn frame_corner(cover: Size, scale: f32) -> f32 {
    picture::corner(cover) + 4.0 * scale
}

/// Focus is a sharp neutral outline. It does not change the artwork or the
/// selected/saved paint supplied by an existing component. It lies around a
/// cover, so it has a [corner](frame_corner) as well.
pub fn frame<'a>(
    content: Element<'a, UiMessage>,
    focused: bool,
    corner: f32,
    scale: f32,
) -> Element<'a, UiMessage> {
    container(content)
        .padding(4.0 * scale)
        .style(move |_| container::Style {
            border: Border {
                color: if focused {
                    word::text()
                } else {
                    Color::TRANSPARENT
                },
                width: 3.0 * scale,
                radius: corner.into(),
            },
            ..Default::default()
        })
        .into()
}

/// The trailing action on Home collections and long person rows occupies
/// exactly one art slot. Each caller retains its own button and focus id.
pub fn see_all<'a>(
    width: f32,
    height: f32,
    scale: f32,
    focused: bool,
) -> Element<'a, UiMessage> {
    use crate::common::ui_utils::icon_text_with_size;
    let ink = if focused { word::text() } else { word::soft() };
    let size = (width / 6.0).min(height / 4.0).min(21.0 * scale);
    let corner = picture::corner(Size::new(width, height));
    container(
        column![
            icon_text_with_size(lucide_icons::Icon::ChevronRight, size * 2.)
                .color(crate::domains::ui::theme::design_accent()),
            label("See all", size).color(ink),
        ]
        .spacing(4.0 * scale)
        .align_x(iced::Alignment::Center),
    )
    .center_x(width)
    .center_y(height)
    .style(move |_| container::Style {
        background: Some(
            (if focused {
                tone::selected()
            } else {
                tone::raised()
            })
            .scale_alpha(0.9)
            .into(),
        ),
        border: Border {
            color: edge(),
            width: scale,
            radius: corner.into(),
        },
        ..Default::default()
    })
    .into()
}

/// Wide cards keep their own caption/actions while the primary native target
/// and focus outline remain bounded to the leading artwork plane, whose
/// corners are those of the card.
pub fn artwork_action_overlay<'a>(
    content: Element<'a, UiMessage>,
    art: Size,
    corner: f32,
    message: UiMessage,
    id: String,
    focused: bool,
    scale: f32,
) -> Element<'a, UiMessage> {
    let outline = container(iced::widget::Space::new())
        .width(art.width)
        .height(art.height)
        .style(move |_| container::Style {
            border: Border {
                color: if focused {
                    word::text()
                } else {
                    Color::TRANSPARENT
                },
                width: 3.0 * scale,
                radius: corner.into(),
            },
            ..Default::default()
        });
    container(iced::widget::stack![
        content,
        couch_cover(outline, message, scale, id, corner),
    ])
    .padding(4.0 * scale)
    .into()
}

pub fn action<'a>(
    title: impl Into<String>,
    id: impl Into<iced::widget::Id>,
    message: UiMessage,
    selected: bool,
    focused: bool,
    scale: f32,
) -> Element<'a, UiMessage> {
    action_slot(title, id, Some(message), selected, focused, scale)
}

/// The one command that most people come to a page for.
pub fn leading_action<'a>(
    title: impl Into<String>,
    id: impl Into<iced::widget::Id>,
    message: UiMessage,
    focused: bool,
    scale: f32,
) -> Element<'a, UiMessage> {
    command(
        title.into(),
        id.into(),
        Some(message),
        Rest::Leading,
        focused,
        scale,
    )
}

/// A temporarily unavailable button keeps its native dimensions, but loses
/// both its pointer command and its keyboard binding.
pub(super) fn action_slot<'a>(
    title: impl Into<String>,
    id: impl Into<iced::widget::Id>,
    message: Option<UiMessage>,
    selected: bool,
    focused: bool,
    scale: f32,
) -> Element<'a, UiMessage> {
    let rest = if selected { Rest::Chosen } else { Rest::Bare };
    command(title.into(), id.into(), message, rest, focused, scale)
}

/// What a command looks like while neither the remote nor the pointer is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rest {
    /// Only a word.
    Bare,
    /// On a plate.
    Leading,
    /// One of several, of which this one is shown. It has a ground, and the
    /// line in the accent below it.
    Chosen,
}

/// A frame shows where the remote is.
fn command<'a>(
    title: String,
    id: iced::widget::Id,
    message: Option<UiMessage>,
    rest: Rest,
    focused: bool,
    scale: f32,
) -> Element<'a, UiMessage> {
    let ink = if message.is_some() {
        word::text()
    } else {
        word::soft()
    };
    let word = label(title, 22.0 * scale)
        .font(ControlRole::Quiet.font())
        .color(ink);
    let control = button(word)
        .padding([10.0 * scale, 16.0 * scale])
        .on_press_maybe(message.clone())
        .style(move |_, status| {
            let answers = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            let line = match rest {
                _ if focused => word::text(),
                Rest::Leading => edge(),
                Rest::Bare | Rest::Chosen => Color::TRANSPARENT,
            };
            button::Style {
                text_color: word::text(),
                background: (rest != Rest::Bare || answers)
                    .then(|| tone::raised().into()),
                border: Border {
                    color: line,
                    width: if focused { 3.0 * scale } else { scale },
                    ..Default::default()
                },
                ..Default::default()
            }
        });
    let shown = rest == Rest::Chosen && !focused;
    let control = couch_choice(control, shown, scale);
    match message {
        Some(message) => couch_action(control, message, scale, id),
        None => control,
    }
}

pub struct Poster {
    pub media: MediaID,
    pub iid: Option<uuid::Uuid>,
    pub title: String,
    pub metadata: String,
    pub progress: Option<f32>,
    pub key: PosterInstanceKey,
    pub width: f32,
    pub height: f32,
    /// Home's bounded viewport planner prefetches posters; other callers use
    /// the ordinary authorized image request path for visible cards.
    pub skip_request: bool,
    pub primary: UiMessage,
    pub play: UiMessage,
    pub selected_menu: Option<crate::domains::ui::menu::MenuButton>,
    pub context_menu: bool,
    /// Wide cards already own their caption; portrait cards reserve one native
    /// caption here. Shader title/meta text is never enabled in either case.
    pub native_caption: bool,
}

pub fn poster<'a>(state: &'a State, card: Poster) -> Element<'a, UiMessage> {
    poster_with_play(state, card, true)
}

/// Keep the native poster while omitting an unavailable play affordance.
pub fn poster_with_play<'a>(
    state: &'a State,
    card: Poster,
    play_enabled: bool,
) -> Element<'a, UiMessage> {
    poster_with_play_and_art_focus(state, card, play_enabled, None)
}

/// Home names and frames only artwork, leaving the native caption outside the
/// focus target. Other poster compositions retain their existing owner.
pub fn poster_with_play_and_art_focus<'a>(
    state: &'a State,
    card: Poster,
    play_enabled: bool,
    focus: Option<(String, bool)>,
) -> Element<'a, UiMessage> {
    poster_presentation(state, card, play_enabled, focus, None)
}

/// Natural caption sizing is opt-in for measured Home rails. Browse and
/// Collections keep the fixed caption reservation used by their uniform grids.
pub fn poster_with_play_and_natural_caption<'a>(
    state: &'a State,
    card: Poster,
    play_enabled: bool,
    focus: Option<(String, bool)>,
    slot_width: f32,
) -> Element<'a, UiMessage> {
    poster_presentation(state, card, play_enabled, focus, Some(slot_width))
}

fn poster_presentation<'a>(
    state: &'a State,
    card: Poster,
    play_enabled: bool,
    focus: Option<(String, bool)>,
    slot_width: Option<f32>,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let primary = card.primary.clone();
    let art_focus_height = if focus.is_some() { 8.0 * scale } else { 0.0 };
    let caption = if card.native_caption {
        Some(if let Some(width) = slot_width {
            // The picture can be height-limited. Let names use all of the
            // space in the slot, keeping the focus outline on the artwork.
            natural_poster_caption(
                card.title,
                card.metadata,
                (width - art_focus_height).max(1.0),
                scale,
            )
        } else {
            poster_caption(
                card.title,
                card.metadata,
                card.width,
                scale,
                card.key.owner == PosterOwner::Browse,
            )
        })
    } else {
        None
    };
    let open =
        state.domains.ui.state.poster_menu_open.as_ref() == Some(&card.key);
    let menu_key = card.key.clone();
    let mut unavailable = state
        .domains
        .ui
        .state
        .home_rows
        .actions
        .unavailable(&menu_key);
    // Library MenuActions has no watch command. Match the controller's
    // available destinations and keep Home's own commands intact.
    if open
        && matches!(
            super::route(state),
            Some(super::Route::Browse(_) | super::Route::Collection(_))
        )
    {
        unavailable =
            unavailable.without(crate::domains::ui::menu::MenuButton::Watched);
    }
    let mut poster = ImageFor::for_instance(card.key)
        .iid(card.iid)
        .skip_request(card.skip_request || card.iid.is_none())
        .request_size(ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ))
        .display_size(card.width, card.height)
        .priority(Priority::Visible)
        .placeholder(if matches!(card.media, MediaID::Series(_)) {
            lucide_icons::Icon::Tv
        } else {
            lucide_icons::Icon::Film
        })
        // Tight bounds govern layout, not whether shader captions draw. Leave
        // title/meta unset so they cannot spill into the native caption below.
        .theme_color(tone::canvas())
        .reduce_motion(state.domains.settings.display.reduce_poster_motion)
        .selected_menu_button(card.selected_menu.filter(|_| open))
        .unavailable(unavailable)
        .hover_scale_enabled(false)
        .tight_bounds()
        .on_click(card.primary);
    if play_enabled {
        poster = poster.on_play(card.play);
    }
    if card.context_menu {
        poster = poster.pointer_menu(state);
    }
    if let Some(progress) = card.progress {
        poster = poster.progress(progress);
    }
    let image: Element<'a, UiMessage> = container(Element::from(poster))
        .width(Length::Fixed(card.width))
        .height(Length::Fixed(card.height))
        .into();
    let image = poster_reveal::observe(state, image, menu_key, open);
    let (image, width, caption) = if let Some((id, focused)) = focus {
        let corner = frame_corner(Size::new(card.width, card.height), scale);
        let image = frame(image, focused, corner, scale);
        let image = couch_cover(image, primary, scale, id, corner);
        (
            image,
            card.width + 8.0 * scale,
            caption.map(|caption| {
                container(caption)
                    .padding(
                        iced::Padding::ZERO
                            .left(4.0 * scale)
                            .right(4.0 * scale),
                    )
                    .into()
            }),
        )
    } else {
        (image, card.width, caption)
    };
    if let Some(caption) = caption {
        let content = column![image, caption].spacing(4.0 * scale);
        if let Some(slot_width) = slot_width {
            content
                .width(slot_width)
                .align_x(iced::Alignment::Center)
                .into()
        } else {
            content
                .width(width)
                .height(
                    card.height
                        + art_focus_height
                        + 4.0 * scale
                        + poster_caption_height(scale),
                )
                .into()
        }
    } else {
        image
    }
}
