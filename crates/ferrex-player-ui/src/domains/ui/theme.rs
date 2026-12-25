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
use crate::infra::theme::{accent, accent::focus_on_slate};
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
        style.text_color = Some(surfaces.primary(
            style.text_color.unwrap_or(MediaServerTheme::TEXT_PRIMARY),
        ));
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

/// Approved dark teal foundation with an independently configurable accent.
#[derive(Debug, Clone, Copy)]
pub struct MediaServerTheme;

impl MediaServerTheme {
    pub const BLACK: Color = Color::BLACK;
    pub const ACCENT: Color = crate::infra::theme::DEFAULT_ACCENT;
    pub const ACCENT_GLOW: Color = crate::infra::theme::DEFAULT_ACCENT_GLOW;

    // Surfaces. The names are those of this app, the tones those of the kit.
    pub const BACKGROUND: Color = tone::CANVAS;
    pub const BACKGROUND_DARK: Color = tone::PANEL;
    pub const SURFACE_DIM: Color = tone::PANEL;
    pub const CARD_BG: Color = tone::PANEL;
    pub const CARD_HOVER: Color = tone::HOVER;
    pub const BORDER_COLOR: Color = tone::SEAM_STRONG;
    pub const SOFT_GREY_DARK: Color = tone::CANVAS;
    pub const SOFT_GREY_LIGHT: Color = tone::PANEL;
    pub const SOFT_GREY_MEDIUM: Color = tone::HOVER;

    pub const TEXT_PRIMARY: Color = word::TEXT;
    pub const TEXT_SECONDARY: Color = word::SOFT;
    pub const TEXT_DIMMED: Color = word::DIM;
    /// Between the two above: longer help that has to be read.
    pub const TEXT_SUBDUED: Color = Color::from_rgb8(151, 169, 174);

    pub const SUCCESS: Color = word::GOOD;
    pub const WARNING: Color = word::ATTENTION;
    pub const ERROR: Color = word::DANGER;
    pub const ERROR_COLOR: Color = word::DANGER;
    pub const INFO: Color = Color::from_rgb(0.2, 0.6, 1.0);

    // Default colors of the background, by the kind of view.
    pub const LIBRARY_BG_PRIMARY: Color = Self::SOFT_GREY_DARK;
    pub const LIBRARY_BG_SECONDARY: Color = Self::SOFT_GREY_LIGHT;

    pub fn theme() -> Theme {
        let mut palette = theme::Palette::DARK;
        // Default to an opaque background to avoid app-wide transparency.
        palette.background = Self::BACKGROUND;
        palette.text = Self::TEXT_PRIMARY;
        palette.primary = accent();
        palette.success = Self::SUCCESS;
        palette.danger = Self::ERROR;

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
            Self::BACKGROUND
        };
        palette.text = Self::TEXT_PRIMARY;
        palette.primary = if state
            .design_preview
            .as_ref()
            .is_some_and(|p| p.bundle.is_some())
        {
            accent()
        } else {
            state.domains.settings.theme.effective_accent()
        };
        palette.success = Self::SUCCESS;
        palette.danger = Self::ERROR;

        built(palette)
    }
}

/// Iced mixes more greys from the background, and they come out blue. Of all
/// that is drawn with them only the plain scroll bars are left.
fn built(palette: theme::Palette) -> Theme {
    Theme::custom_with_fn("Ferrex Dark", palette, |palette| {
        let mut all = theme::palette::Extended::generate(palette);
        all.background.weak.color = tone::CANVAS;
        all.background.strongest.color = mix(tone::CANVAS, word::DIM, 0.3);
        all
    })
}

/// Foreground for a filled action, including arbitrary saved user accents.
pub fn accent_foreground(background: Color) -> Color {
    iced::theme::palette::readable(background, MediaServerTheme::TEXT_PRIMARY)
}

/// Resolve the same explicit user/preview accent for ordinary detail controls.
pub fn design_accent() -> Color {
    accent()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::windows::WindowKind;

    #[test]
    fn form_selection_preserves_text_and_highlight_contrast() {
        for accent in [
            MediaServerTheme::ACCENT,
            Color::WHITE,
            Color::BLACK,
            Color::from_rgb8(0, 0, 255),
            Color::from_rgb8(255, 240, 0),
        ] {
            let selection = TextInput::form_selection(accent);
            assert!(
                selection.relative_contrast(MediaServerTheme::CARD_BG) >= 3.
            );
            assert!(
                selection.relative_contrast(MediaServerTheme::TEXT_PRIMARY)
                    >= 4.5
            );
        }
    }

    #[test]
    fn filled_action_text_has_contrast_for_light_and_dark_user_accents() {
        for background in [
            MediaServerTheme::ACCENT,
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
            MediaServerTheme::BACKGROUND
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
    mix(tone::SEAM_STRONG, word::DIM, 0.5)
}

/// A square surface.
fn surface(fill: Color, line: Option<Color>) -> container::Style {
    container::Style {
        text_color: Some(word::TEXT),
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
#[derive(Debug)]
pub enum Container {
    Default,
    Card,
    ProgressBar,
    ProgressBarBackground,
    Header,
    HeaderAccent,
    ErrorBox,
    SuccessBox,
    /// Floats above a page: a menu or a hint.
    Raised,
    Modal,
    ModalOverlay,
    TechDetail,
}

impl Container {
    pub fn style(&self) -> fn(&Theme) -> container::Style {
        match self {
            Container::Default => |_| surface(Color::TRANSPARENT, None),
            Container::Card => |_| surface(tone::PANEL, Some(tone::SEAM)),
            Container::ProgressBar => |_| surface(accent(), None),
            Container::ProgressBarBackground => |_| surface(tone::WELL, None),
            Container::Header => |_| surface(tone::TRACK, None),
            Container::HeaderAccent => |_| surface(tone::PANEL, None),
            Container::ErrorBox => |_| container::Style {
                text_color: Some(word::DANGER),
                ..surface(
                    mix(tone::PANEL, word::DANGER, 0.08),
                    Some(tone::DANGER_SEAM),
                )
            },
            Container::SuccessBox => |_| {
                surface(
                    mix(tone::PANEL, word::GOOD, 0.08),
                    Some(mix(tone::PANEL, word::GOOD, 0.4)),
                )
            },
            Container::Raised => |_| container::Style {
                shadow: falling(0.5, 8.0, 24.0),
                ..surface(tone::RAISED, Some(tone::SEAM_STRONG))
            },
            Container::Modal => |_| container::Style {
                shadow: falling(0.7, 12.0, 40.0),
                ..surface(tone::RAISED, Some(tone::SEAM_STRONG))
            },
            Container::ModalOverlay => {
                |_| surface(Color::BLACK.scale_alpha(0.7), None)
            }
            Container::TechDetail => {
                |_| surface(Color::WHITE.scale_alpha(0.02), None)
            }
        }
    }
}

/// What a button is for.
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
    /// A sign without a surface.
    Icon,
    /// A cell of the header, or a sign on a picture.
    HeaderIcon,
    BackdropControl,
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
        button::Status::Hovered => Some(tone::HOVER),
        button::Status::Pressed => Some(tone::PRESSED),
        button::Status::Active | button::Status::Disabled => rest,
    }
}

/// Words on something that cannot be pressed.
fn faded() -> Color {
    mix(tone::PANEL, word::DIM, 0.7)
}

impl Button {
    pub fn style(&self) -> fn(&Theme, button::Status) -> button::Style {
        match self {
            Button::Primary => |_, status| {
                let (fill, words) = match status {
                    button::Status::Active => (word::LEAD, word::ON_LEAD),
                    button::Status::Hovered => {
                        (mix(word::LEAD, Color::WHITE, 0.14), word::ON_LEAD)
                    }
                    // Darker, and its word would be hard to read.
                    button::Status::Pressed => {
                        (mix(word::LEAD, tone::CANVAS, 0.08), word::ON_LEAD)
                    }
                    button::Status::Disabled => {
                        (mix(tone::PANEL, word::LEAD, 0.22), word::DIM)
                    }
                };
                pressable(Some(fill), words, None)
            },
            Button::Secondary => |_, status| {
                let words = match status {
                    button::Status::Disabled => faded(),
                    _ => word::TEXT,
                };
                let fill = answering(Some(tone::TRACK), status);
                pressable(fill, words, Some(tone::SEAM_STRONG))
            },
            Button::Chosen => |_, status| {
                let fill = match status {
                    button::Status::Hovered => {
                        mix(tone::PRESSED, Color::WHITE, 0.06)
                    }
                    _ => tone::PRESSED,
                };
                let line = match status {
                    button::Status::Disabled => tone::SEAM_STRONG,
                    _ => focus_on_slate(accent()),
                };
                pressable(Some(fill), word::TEXT, Some(line))
            },
            Button::Destructive | Button::Danger => |_, status| {
                let (words, line) = match status {
                    button::Status::Disabled => (faded(), tone::SEAM_STRONG),
                    button::Status::Active => (word::DANGER, tone::DANGER_SEAM),
                    _ => (word::DANGER, word::DANGER),
                };
                let fill = match status {
                    // The usual tone is too light below red words.
                    button::Status::Pressed => {
                        Some(mix(tone::TRACK, word::DANGER, 0.2))
                    }
                    _ => answering(Some(tone::TRACK), status),
                };
                pressable(fill, words, Some(line))
            },
            Button::MediaCard => {
                |_, _| pressable(Some(Color::TRANSPARENT), word::TEXT, None)
            }
            Button::Text => |_, status| {
                let words = match status {
                    button::Status::Disabled => faded(),
                    button::Status::Active => word::SOFT,
                    _ => word::TEXT,
                };
                pressable(None, words, None)
            },
            Button::Icon => |_, status| {
                let words = match status {
                    button::Status::Disabled => faded(),
                    _ => word::TEXT,
                };
                pressable(answering(None, status), words, None)
            },
            Button::HeaderIcon | Button::BackdropControl => |_, status| {
                let (light, words) = match status {
                    button::Status::Active => (Some(0.02), word::TEXT),
                    button::Status::Hovered => (Some(0.05), word::TEXT),
                    button::Status::Pressed => {
                        (Some(0.08), focus_on_slate(accent()))
                    }
                    button::Status::Disabled => (None, word::SOFT),
                };
                // These lie on pictures, so they lighten what is below them.
                let fill = light.map(|light| Color::WHITE.scale_alpha(light));
                pressable(fill, words, None)
            },
            Button::Disabled => |_, _| {
                pressable(Some(tone::TRACK), faded(), Some(tone::SEAM_STRONG))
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
            let handle = word::DIM.scale_alpha(strength);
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
                    background: tone::RAISED.into(),
                    border: outline(Some(tone::SEAM_STRONG)),
                    shadow: Shadow::default(),
                    icon: word::TEXT,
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
            background: tone::SEAM_STRONG.into(),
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
                pick_list::Status::Active => tone::SEAM_STRONG,
                pick_list::Status::Hovered => under_pointer(),
                pick_list::Status::Opened { .. } => focus_on_slate(accent()),
            };
            pick_list::Style {
                text_color: word::TEXT,
                placeholder_color: word::DIM,
                handle_color: word::SOFT,
                background: tone::WELL.into(),
                border: outline(Some(line)),
            }
        }
    }

    /// The list itself, which floats above the page.
    pub fn menu() -> fn(&Theme) -> menu::Style {
        |_| menu::Style {
            background: tone::RAISED.into(),
            border: outline(Some(tone::SEAM_STRONG)),
            text_color: word::TEXT,
            selected_text_color: word::TEXT,
            selected_background: tone::PRESSED.into(),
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
                    background: if held { mark } else { word::TEXT }.into(),
                    border_width: 2.,
                    border_color: tone::PANEL,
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
                    (mark, mark, word::TEXT)
                }
                checkbox::Status::Active { .. } => {
                    (tone::WELL, word::DIM, word::SOFT)
                }
                checkbox::Status::Hovered { .. } => {
                    (tone::HOVER, word::SOFT, word::TEXT)
                }
                checkbox::Status::Disabled { is_checked } => {
                    let fill = if is_checked {
                        mix(tone::PANEL, mark, 0.45)
                    } else {
                        tone::PANEL
                    };
                    (fill, tone::SEAM_STRONG, faded())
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
    fn form_selection(accent: Color) -> Color {
        let tint = focus_on_slate(accent);
        let [r, g, b, _] = tint.into_linear();
        let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // At 0.14 the highlight clears 3:1 against CARD_BG while the
        // text clears 4.5:1 against the highlight, even for a white accent.
        let scale = 0.14 / luminance.max(0.14);
        Color::from_linear_rgba(scale * r, scale * g, scale * b, 1.0)
    }

    /// Entry fields sit between the dark input fill and a lighter form panel.
    /// Delineate both edges.
    pub(crate) fn form(
        tenfoot: bool,
    ) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + Copy {
        move |theme, status| {
            let mut field = Self::style()(theme, status);
            if !tenfoot {
                field.selection = Self::form_selection(field.selection);
                if status == text_input::Status::Active {
                    field.border.color = Color::from_rgb8(92, 122, 130);
                }
            }
            field
        }
    }
    pub fn style() -> fn(&Theme, text_input::Status) -> text_input::Style {
        |_, status| {
            let (line, width) = match status {
                text_input::Status::Hovered => (under_pointer(), 1.0),
                text_input::Status::Focused { .. } => {
                    (focus_on_slate(accent()), 2.0)
                }
                text_input::Status::Active | text_input::Status::Disabled => {
                    (tone::SEAM_STRONG, 1.0)
                }
            };
            // An input is cut into the panel around it.
            let (fill, value) = match status {
                text_input::Status::Disabled => (tone::TRACK, word::SOFT),
                _ => (tone::WELL, word::TEXT),
            };
            text_input::Style {
                background: fill.into(),
                border: Border {
                    color: line,
                    width,
                    ..Border::default()
                },
                icon: word::SOFT,
                placeholder: word::DIM,
                value,
                selection: accent(),
            }
        }
    }
}
