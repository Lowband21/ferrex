//! The looks of buttons, menus and inputs on the collection pages, and the
//! geometry of their card buttons. Callers own messages, eligibility, focus
//! IDs, keyboard wrapping and layout.
use crate::{common::ui_utils::icon_text_with_size, domains::ui::theme};
use iced::{
    Alignment, Color, Theme,
    widget::{Button, button, container, row, text, text_input},
};
use lucide_icons::Icon;

#[derive(Debug, Clone, Copy)]
pub enum SourceCardAction {
    Play,
    Details,
}

#[derive(Debug, Clone, Copy)]
pub struct SourceControlPaint {
    pub scale: f32,
    pub focus_accent: Color,
}

impl SourceControlPaint {
    /// Native button without a message or ID. Wrap enabled actions with the
    /// existing keyboard_action and retain the caller's exact focus container.
    pub fn card_button<'a, Message: 'a>(
        self,
        action: SourceCardAction,
        label: impl Into<String>,
    ) -> Button<'a, Message> {
        let scale = self.normalized_scale();
        let (icon, width, look) = match action {
            SourceCardAction::Play => {
                (Icon::Play, 92.0, theme::Button::Primary)
            }
            SourceCardAction::Details => {
                (Icon::Info, 114.0, theme::Button::Secondary)
            }
        };
        // Both label and icon inherit the foreground of this exact fill.
        let label = row![
            icon_text_with_size(icon, 16. * scale),
            text(label.into())
                .font(iced::Font::with_name("Inter"))
                .size(16. * scale)
                .wrapping(text::Wrapping::None)
        ]
        .spacing(8.0 * scale)
        .align_y(Alignment::Center);
        button(container(label).center(iced::Length::Fill))
            .width(width * scale)
            .height(38.0 * scale)
            .padding([6. * scale, 10. * scale])
            .style(look.style())
    }

    pub fn menu_heading(self) -> fn(&Theme, button::Status) -> button::Style {
        theme::Button::Icon.style()
    }

    pub fn filter_input(
        self,
    ) -> fn(&Theme, text_input::Status) -> text_input::Style {
        theme::TextInput::style()
    }

    pub fn dialog_action(
        self,
        lead: bool,
    ) -> fn(&Theme, button::Status) -> button::Style {
        if lead {
            theme::Button::Primary.style()
        } else {
            theme::Button::Secondary.style()
        }
    }

    pub fn dialog_input(
        self,
    ) -> fn(&Theme, text_input::Status) -> text_input::Style {
        theme::TextInput::style()
    }

    fn normalized_scale(self) -> f32 {
        if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            1.0
        }
    }

    /// The dialog that names a saved view.
    pub fn browse_naming_panel(style: &Theme) -> container::Style {
        theme::Container::Modal.style()(style)
    }
}
