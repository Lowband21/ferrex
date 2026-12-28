use iced::{
    Background, Border, Color, Shadow, Theme, Vector,
    overlay::menu,
    theme,
    widget::{
        button, checkbox, container, pick_list, progress_bar, scrollable,
        slider, text_input,
    },
};

use crate::infra::design_tokens::SurfaceTokens;
use crate::infra::theme::{
    accent,
    accent::{focus_on_slate, no_lighter_than},
};
use crate::state::State;
use ferrex_player_kit::{color::mix, tone, word};

/// Wrap an existing component style; absent preview values leave it intact.
pub fn resolved_button_style(
    surfaces: SurfaceTokens,
    variant: Button,
) -> impl Fn(&Theme, button::Status) -> button::Style + Copy {
    let secondary = matches!(variant, Button::Secondary);
    let primary = matches!(variant, Button::Primary);
    let original = variant.style();
    move |theme, status| {
        let mut style = original(theme, status);
        if !primary {
            style.text_color = surfaces.primary(style.text_color);
        }
        style.border.radius =
            surfaces.control_radius(style.border.radius.top_left).into();
        if secondary {
            let hot = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            if let Some(Background::Color(color)) = style.background {
                style.background = Some(Background::Color(if hot {
                    surfaces.surface_hover(color)
                } else {
                    surfaces.surface(color)
                }));
            }
            style.border.color = if hot {
                surfaces.focus(style.border.color)
            } else {
                surfaces.border(style.border.color)
            };
        }
        style
    }
}

pub fn resolved_input_style(
    surfaces: SurfaceTokens,
    original: fn(&Theme, text_input::Status) -> text_input::Style,
) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + Copy {
    move |theme, status| {
        let mut style = original(theme, status);
        if let Background::Color(color) = style.background {
            style.background = Background::Color(surfaces.background(color));
        }
        style.value = surfaces.primary(style.value);
        style.placeholder = surfaces.secondary(style.placeholder);
        style.selection = surfaces.focus(style.selection);
        style.border.color =
            if matches!(status, text_input::Status::Focused { .. }) {
                surfaces.focus(style.border.color)
            } else {
                surfaces.border(style.border.color)
            };
        style.border.radius =
            surfaces.control_radius(style.border.radius.top_left).into();
        style
    }
}

pub fn resolved_modal_style(
    surfaces: SurfaceTokens,
) -> impl Fn(&Theme) -> container::Style + Copy {
    move |theme| {
        let mut style = Container::Modal.style()(theme);
        style.text_color =
            Some(surfaces.primary(style.text_color.unwrap_or(word::text())));
        if let Some(Background::Color(color)) = style.background {
            style.background = Some(Background::Color(surfaces.surface(color)));
        }
        style.border.color = surfaces.border(style.border.color);
        style.border.radius =
            surfaces.card_radius(style.border.radius.top_left).into();
        style
    }
}

pub fn resolved_modal_backdrop(
    surfaces: SurfaceTokens,
) -> impl Fn(&Theme) -> container::Style + Copy {
    move |theme| {
        let mut style = Container::ModalOverlay.style()(theme);
        if let Some(Background::Color(color)) = style.background {
            style.background =
                Some(Background::Color(surfaces.backdrop(color, 0.7)));
        }
        style
    }
}

/// What Iced draws by itself, in the colors of the palette in use. The dark
/// teal one was approved first and is what everybody starts with.
#[derive(Debug, Clone, Copy)]
pub struct MediaServerTheme;

impl MediaServerTheme {
    pub fn theme() -> Theme {
        let mut palette = theme::Palette::DARK;
        // Default to an opaque background to avoid app-wide transparency.
        palette.background = tone::canvas();
        palette.text = word::text();
        palette.primary = accent();
        palette.success = word::good();
        palette.danger = word::danger();

        built(palette)
    }

    /// Choose a theme based on application state and window.
    ///
    /// - Uses an opaque background everywhere by default.
    /// - Gives the dedicated native-player overlay an explicitly transparent
    ///   surface.
    pub fn theme_for_state(
        state: &State,
        window: Option<iced::window::Id>,
    ) -> Theme {
        let mut palette = theme::Palette::DARK;

        let use_transparent_bg = window.is_some_and(|window| {
            state.windows.is_player_overlay_window(window)
        });
        palette.background = if use_transparent_bg {
            Color::TRANSPARENT
        } else {
            tone::canvas()
        };
        palette.text = word::text();
        palette.primary = if state
            .design_preview
            .as_ref()
            .is_some_and(|p| p.bundle.is_some())
        {
            accent()
        } else {
            state.domains.settings.theme.effective_accent()
        };
        palette.success = word::good();
        palette.danger = word::danger();

        built(palette)
    }
}

/// Iced mixes more greys from the background, and they come out blue. Of all
/// that is drawn with them only the plain scroll bars are left.
fn built(palette: theme::Palette) -> Theme {
    Theme::custom_with_fn("Ferrex Dark", palette, |palette| {
        let mut all = theme::palette::Extended::generate(palette);
        all.background.weak.color = tone::canvas();
        all.background.strongest.color = mix(tone::canvas(), word::dim(), 0.3);
        all
    })
}

/// Foreground for a filled action, including arbitrary saved user accents.
pub fn accent_foreground(background: Color) -> Color {
    iced::theme::palette::readable(background, word::text())
}

/// The accent for words, lines and marks on the panels of the app. A dark one
/// is lightened until it can be seen there.
pub fn design_accent() -> Color {
    focus_on_slate(accent())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domains::ui::windows::WindowKind, infra::theme::DEFAULT_ACCENT,
    };

    #[test]
    fn selected_text_can_be_read_with_every_accent() {
        for accent in [
            DEFAULT_ACCENT,
            Color::WHITE,
            Color::BLACK,
            Color::from_rgb8(0, 0, 255),
            Color::from_rgb8(255, 240, 0),
        ] {
            let selection = TextInput::selection(accent);
            assert!(selection.relative_contrast(tone::well()) >= 3.);
            assert!(selection.relative_contrast(word::text()) >= 4.5);
        }
    }

    #[test]
    fn filled_action_text_has_contrast_for_light_and_dark_user_accents() {
        for background in [
            DEFAULT_ACCENT,
            Color::WHITE,
            Color::from_rgb8(0, 40, 90),
            Color::from_rgb8(230, 180, 20),
        ] {
            assert!(
                accent_foreground(background).relative_contrast(background)
                    >= 4.5
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ordinary_theme_preserves_explicit_accent_preferences() {
        let mut state = State::default();
        state.domains.settings.theme.accent_color.primary_hue = 315.0;
        state.domains.settings.theme.accent_color.primary_saturation = 75.0;
        state.domains.settings.theme.accent_color.lightness = 65.0;
        let expected = state.domains.settings.theme.effective_accent();
        assert!(state.design_preview.is_none());
        assert_eq!(
            MediaServerTheme::theme_for_state(&state, None)
                .palette()
                .primary,
            expected
        );
        assert_eq!(
            state.domains.settings.theme.accent_color.primary_hue,
            315.0
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dedicated_player_overlay_has_explicit_surface_alpha() {
        let mut state = State::default();
        let main = iced::window::Id::unique();
        let overlay = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, main);
        state.windows.set(WindowKind::PlayerOverlay, overlay);

        assert_eq!(
            MediaServerTheme::theme_for_state(&state, Some(overlay))
                .palette()
                .background,
            Color::TRANSPARENT
        );
        assert_eq!(
            MediaServerTheme::theme_for_state(&state, Some(main))
                .palette()
                .background,
            tone::canvas()
        );
    }
}

/// A line around something square, or none.
fn outline(line: Option<Color>) -> Border {
    Border {
        color: line.unwrap_or(Color::TRANSPARENT),
        width: if line.is_some() { 1.0 } else { 0.0 },
        ..Border::default()
    }
}

/// The line around an input that the pointer is on.
fn under_pointer() -> Color {
    mix(tone::seam_strong(), word::dim(), 0.5)
}

/// A square surface.
fn surface(fill: Color, line: Option<Color>) -> container::Style {
    container::Style {
        text_color: Some(word::text()),
        background: Some(fill.into()),
        border: outline(line),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// The shadow of something that floats.
fn falling(strength: f32, down: f32, blur_radius: f32) -> Shadow {
    Shadow {
        color: Color::BLACK.scale_alpha(strength),
        offset: Vector::new(0.0, down),
        blur_radius,
    }
}

/// What a surface is for. All of them are square, and tones set them apart.
/// Only a [`cover`] is round.
#[derive(Debug)]
pub enum Container {
    Default,
    Card,
    Header,
    HeaderAccent,
    /// Floats above a page: a menu or a hint.
    Raised,
    Modal,
    ModalOverlay,
}

impl Container {
    pub fn style(&self) -> fn(&Theme) -> container::Style {
        match self {
            Container::Default => |_| surface(Color::TRANSPARENT, None),
            Container::Card => |_| surface(tone::panel(), Some(tone::seam())),
            Container::Header => |_| surface(tone::track(), None),
            Container::HeaderAccent => |_| surface(tone::panel(), None),
            Container::Raised => |_| container::Style {
                shadow: falling(0.5, 8.0, 24.0),
                ..surface(tone::raised(), Some(tone::seam_strong()))
            },
            Container::Modal => |_| container::Style {
                shadow: falling(0.7, 12.0, 40.0),
                ..surface(tone::raised(), Some(tone::seam_strong()))
            },
            Container::ModalOverlay => {
                |_| surface(Color::BLACK.scale_alpha(0.7), None)
            }
        }
    }
}

/// A card that stands for a title, as round as a cover.
pub fn cover(corner: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let mut style = surface(tone::panel(), Some(tone::seam()));
        style.border.radius = corner.into();
        style
    }
}

/// What a button is for. `ControlRole` says when one has a ground.
#[derive(Debug)]
pub enum Button {
    /// The one that most people came for, in copper. A surface has at most
    /// one of them.
    Primary,
    /// One of several.
    Secondary,
    /// The choice that holds now, in the user's accent.
    Chosen,
    /// Stops or deletes something.
    Destructive,
    /// The same as [`Button::Destructive`].
    Danger,
    /// A poster or a still, which answers the pointer itself.
    MediaCard,
    /// A word without a surface.
    Text,
    /// A sign without a surface, until the pointer is on it.
    Icon,
    /// Cannot be pressed now.
    Disabled,
}

/// The square look of a button.
fn pressable(
    fill: Option<Color>,
    words: Color,
    line: Option<Color>,
) -> button::Style {
    button::Style {
        text_color: words,
        background: fill.map(Background::Color),
        border: outline(line),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// How the tone of a button answers the pointer.
fn answering(rest: Option<Color>, status: button::Status) -> Option<Color> {
    match status {
        button::Status::Hovered => Some(tone::hover()),
        button::Status::Pressed => Some(tone::pressed()),
        button::Status::Active | button::Status::Disabled => rest,
    }
}

/// Words on something that cannot be pressed.
fn faded() -> Color {
    mix(tone::panel(), word::dim(), 0.7)
}

impl Button {
    pub fn style(&self) -> fn(&Theme, button::Status) -> button::Style {
        match self {
            Button::Primary => |_, status| {
                let (fill, words) = match status {
                    button::Status::Active => (word::lead(), word::on_lead()),
                    button::Status::Hovered => {
                        (mix(word::lead(), Color::WHITE, 0.14), word::on_lead())
                    }
                    // Darker, and its word would be hard to read.
                    button::Status::Pressed => (
                        mix(word::lead(), tone::canvas(), 0.08),
                        word::on_lead(),
                    ),
                    button::Status::Disabled => {
                        (mix(tone::panel(), word::lead(), 0.22), word::dim())
                    }
                };
                pressable(Some(fill), words, None)
            },
            Button::Secondary => |_, status| {
                let words = match status {
                    button::Status::Disabled => faded(),
                    _ => word::text(),
                };
                let fill = answering(Some(tone::track()), status);
                pressable(fill, words, Some(tone::seam_strong()))
            },
            Button::Chosen => |_, status| {
                let fill = match status {
                    button::Status::Hovered => {
                        mix(tone::pressed(), Color::WHITE, 0.06)
                    }
                    _ => tone::pressed(),
                };
                let line = match status {
                    button::Status::Disabled => tone::seam_strong(),
                    _ => focus_on_slate(accent()),
                };
                pressable(Some(fill), word::text(), Some(line))
            },
            Button::Destructive | Button::Danger => |_, status| {
                let (words, line) = match status {
                    button::Status::Disabled => (faded(), tone::seam_strong()),
                    button::Status::Active => {
                        (word::danger(), tone::danger_seam())
                    }
                    _ => (word::danger(), word::danger()),
                };
                let fill = match status {
                    // The usual tone is too light below red words.
                    button::Status::Pressed => {
                        Some(mix(tone::track(), word::danger(), 0.2))
                    }
                    _ => answering(Some(tone::track()), status),
                };
                pressable(fill, words, Some(line))
            },
            Button::MediaCard => {
                |_, _| pressable(Some(Color::TRANSPARENT), word::text(), None)
            }
            Button::Text => |_, status| {
                let words = match status {
                    button::Status::Disabled => faded(),
                    button::Status::Active => word::soft(),
                    _ => word::text(),
                };
                pressable(None, words, None)
            },
            Button::Icon => |_, status| {
                let words = match status {
                    button::Status::Disabled => faded(),
                    _ => word::text(),
                };
                pressable(answering(None, status), words, None)
            },
            Button::Disabled => |_, _| {
                pressable(
                    Some(tone::track()),
                    faded(),
                    Some(tone::seam_strong()),
                )
            },
        }
    }
}

// Scrollable style
#[derive(Debug)]
pub struct Scrollable;

impl Scrollable {
    pub fn style() -> fn(&Theme, scrollable::Status) -> scrollable::Style {
        |_, status| {
            // Quiet beside the work, and plain to see for a hand near it.
            let strength = match status {
                scrollable::Status::Dragged { .. }
                | scrollable::Status::Hovered {
                    is_vertical_scrollbar_hovered: true,
                    ..
                }
                | scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: true,
                    ..
                } => 1.0,
                scrollable::Status::Hovered { .. } => 0.45,
                scrollable::Status::Active { .. } => 0.3,
            };
            let handle = word::dim().scale_alpha(strength);
            let rail = scrollable::Rail {
                background: None,
                border: Border::default(),
                scroller: scrollable::Scroller {
                    background: handle.into(),
                    border: Border::default(),
                },
            };
            scrollable::Style {
                container: container::Style::default(),
                vertical_rail: rail,
                horizontal_rail: rail,
                gap: None,
                auto_scroll: scrollable::AutoScroll {
                    background: tone::raised().into(),
                    border: outline(Some(tone::seam_strong())),
                    shadow: Shadow::default(),
                    icon: word::text(),
                },
            }
        }
    }
}

/// How far something has come.
#[derive(Debug)]
pub struct Progress;

impl Progress {
    pub fn style() -> fn(&Theme) -> progress_bar::Style {
        |_| progress_bar::Style {
            background: tone::seam_strong().into(),
            bar: focus_on_slate(accent()).into(),
            border: Border::default(),
        }
    }
}

/// A choice from a list, which looks like an input until it opens.
#[derive(Debug)]
pub struct PickList;

impl PickList {
    pub fn style() -> fn(&Theme, pick_list::Status) -> pick_list::Style {
        |_, status| {
            let line = match status {
                pick_list::Status::Active => tone::seam_strong(),
                pick_list::Status::Hovered => under_pointer(),
                pick_list::Status::Opened { .. } => focus_on_slate(accent()),
            };
            pick_list::Style {
                text_color: word::text(),
                placeholder_color: word::dim(),
                handle_color: word::soft(),
                background: tone::well().into(),
                border: outline(Some(line)),
            }
        }
    }

    /// The list itself, which floats above the page.
    pub fn menu() -> fn(&Theme) -> menu::Style {
        |_| menu::Style {
            background: tone::raised().into(),
            border: outline(Some(tone::seam_strong())),
            text_color: word::text(),
            selected_text_color: word::text(),
            selected_background: tone::pressed().into(),
            shadow: falling(0.5, 8.0, 24.0),
        }
    }
}

// Slider style
#[derive(Debug)]
pub struct Slider;

impl Slider {
    pub fn style() -> fn(&Theme, slider::Status) -> slider::Style {
        |_, status| {
            // Iced paints the first rail up to the current value. Keep
            // the rest visible on both the panel and the dark page.
            let mark = focus_on_slate(accent());
            let held = !matches!(status, slider::Status::Active);
            slider::Style {
                rail: slider::Rail {
                    backgrounds: (
                        mark.into(),
                        Color::from_rgb8(95, 123, 130).into(),
                    ),
                    width: 4.,
                    border: Border::default(),
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Rectangle {
                        width: 10,
                        border_radius: 0.0.into(),
                    },
                    background: if held { mark } else { word::text() }.into(),
                    border_width: 2.,
                    border_color: tone::panel(),
                },
            }
        }
    }
}

// Checkbox style
#[derive(Debug)]
pub struct Checkbox;

impl Checkbox {
    pub fn style() -> fn(&Theme, checkbox::Status) -> checkbox::Style {
        |_, status| {
            let mark = focus_on_slate(accent());
            let (fill, line, words) = match status {
                checkbox::Status::Active { is_checked: true }
                | checkbox::Status::Hovered { is_checked: true } => {
                    (mark, mark, word::text())
                }
                checkbox::Status::Active { .. } => {
                    (tone::well(), word::dim(), word::soft())
                }
                checkbox::Status::Hovered { .. } => {
                    (tone::hover(), word::soft(), word::text())
                }
                checkbox::Status::Disabled { is_checked } => {
                    let fill = if is_checked {
                        mix(tone::panel(), mark, 0.45)
                    } else {
                        tone::panel()
                    };
                    (fill, tone::seam_strong(), faded())
                }
            };
            checkbox::Style {
                background: fill.into(),
                icon_color: accent_foreground(fill),
                border: outline(Some(line)),
                text_color: Some(words),
            }
        }
    }
}

// Text input style
#[derive(Debug)]
pub struct TextInput;

impl Default for TextInput {
    fn default() -> Self {
        Self
    }
}

impl TextInput {
    /// Iced keeps the same text colour inside a selection. Tint the
    /// highlight to a luminance between the dark field and light text.
    fn selection(accent: Color) -> Color {
        // At 0.14 the highlight clears 3:1 against the field while the
        // text clears 4.5:1 against the highlight, even for a white accent.
        no_lighter_than(focus_on_slate(accent), 0.14)
    }

    pub fn style() -> fn(&Theme, text_input::Status) -> text_input::Style {
        |_, status| {
            let (line, width) = match status {
                text_input::Status::Hovered => (under_pointer(), 1.0),
                text_input::Status::Focused { .. } => {
                    (focus_on_slate(accent()), 2.0)
                }
                text_input::Status::Active | text_input::Status::Disabled => {
                    (tone::seam_strong(), 1.0)
                }
            };
            // An input is cut into the panel around it.
            let (fill, value) = match status {
                text_input::Status::Disabled => (tone::track(), word::soft()),
                _ => (tone::well(), word::text()),
            };
            text_input::Style {
                background: fill.into(),
                border: Border {
                    color: line,
                    width,
                    ..Border::default()
                },
                icon: word::soft(),
                placeholder: word::dim(),
                value,
                selection: Self::selection(accent()),
            }
        }
    }
}
