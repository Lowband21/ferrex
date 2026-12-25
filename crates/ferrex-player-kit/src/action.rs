//! Buttons.

use crate::arrange::{Joined, joined};
use crate::color::mix;
use crate::label::{icon, label};
use crate::paint::{Edges, Paint, Side};
use crate::press::{Press, Status, press};
use crate::surface::{Surface, surface};
use crate::tip::{Place, tip};
use crate::tokens::{Ink, Kit, Type, height, space, tone};
use iced::advanced::text::IntoFragment;
use iced::advanced::widget::Id;
use iced::widget::Row;
use iced::{Alignment, Color, Element, Length, Padding};
use lucide_icons::Icon;
use std::borrow::Cow;

/// What an action is to the surface it lies on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    /// One of several.
    #[default]
    Plain,
    /// The one most people came for. A surface has at most one.
    Lead,
    /// Seldom needed. It shows no outline.
    Quiet,
    /// Stops or deletes something.
    Danger,
}

/// A button with a word on it.
pub fn action<'a, Message: 'a>(
    kit: &Kit,
    word: impl IntoFragment<'a>,
) -> Action<'a, Message> {
    Action {
        kit: *kit,
        word: word.into_fragment(),
        icon: None,
        only_icon: false,
        role: Role::Plain,
        on_press: None,
        id: None,
        busy: false,
        disabled: false,
        width: Length::Shrink,
        place: Place::Below,
    }
}

/// See [`action`].
#[derive(Clone)]
pub struct Action<'a, Message> {
    kit: Kit,
    word: Cow<'a, str>,
    icon: Option<Icon>,
    only_icon: bool,
    role: Role,
    on_press: Option<Message>,
    id: Option<Id>,
    busy: bool,
    disabled: bool,
    width: Length,
    place: Place,
}

crate::opaque_debug!(Action);

/// Where an action lies, which decides about its outline and height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    /// By itself.
    Alone,
    /// In a group that has its own outline.
    Grouped,
    /// In a bar, as high as the bar.
    Bar,
    /// In the low strip at the bottom of the window, with smaller words.
    Foot,
    /// In a bar that asks for attention.
    WarmBar,
}

impl<'a, Message> Action<'a, Message> {
    /// Makes it the leading action, in copper.
    #[must_use]
    pub fn lead(self) -> Self {
        self.role(Role::Lead)
    }

    /// Takes its outline away.
    #[must_use]
    pub fn quiet(self) -> Self {
        self.role(Role::Quiet)
    }

    /// Marks it as one that stops or deletes, in red.
    #[must_use]
    pub fn danger(self) -> Self {
        self.role(Role::Danger)
    }

    /// Sets its role.
    #[must_use]
    pub fn role(self, role: Role) -> Self {
        Self { role, ..self }
    }

    /// Puts a sign before the word.
    #[must_use]
    pub fn icon(self, icon: Icon) -> Self {
        Self {
            icon: Some(icon),
            ..self
        }
    }

    /// Shows only the sign. The word becomes a hint.
    #[must_use]
    pub fn only_icon(self, icon: Icon) -> Self {
        Self {
            only_icon: true,
            ..self.icon(icon)
        }
    }

    /// Sends a message when it is pressed. Without one it is disabled.
    #[must_use]
    pub fn on_press(self, message: Message) -> Self {
        self.on_press_maybe(Some(message))
    }

    /// Sends a message when it is pressed, or disables it.
    #[must_use]
    pub fn on_press_maybe(self, message: Option<Message>) -> Self {
        Self {
            on_press: message,
            ..self
        }
    }

    /// Shows that its work is going on. It cannot be pressed again.
    #[must_use]
    pub fn busy(self, busy: bool) -> Self {
        Self { busy, ..self }
    }

    /// Shows that it cannot be pressed now.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    /// Names it, so that the keyboard can be sent here.
    #[must_use]
    pub fn id(self, id: impl Into<Id>) -> Self {
        Self {
            id: Some(id.into()),
            ..self
        }
    }

    /// Its width. By default it is as wide as its word.
    #[must_use]
    pub fn width(self, width: impl Into<Length>) -> Self {
        Self {
            width: width.into(),
            ..self
        }
    }

    /// Where its hint opens.
    #[must_use]
    pub fn hint(self, place: Place) -> Self {
        Self { place, ..self }
    }

    pub(crate) fn is_lead(&self) -> bool {
        self.role == Role::Lead
    }
}

impl<'a, Message: Clone + 'static> Action<'a, Message> {
    pub(crate) fn view(self, setting: Setting) -> Element<'a, Message> {
        let kit = self.kit;
        let (role, busy) = (self.role, self.busy);
        let usable = !busy && !self.disabled;
        let sign = self.icon.map(|sign| icon(&kit, sign));
        let content: Element<'a, Message> = if self.only_icon {
            Row::new().push(sign).into()
        } else {
            let word = label(&kit, self.word.clone());
            let word = if setting == Setting::Foot {
                word.size(Type::Small)
            } else {
                word
            };
            let word = if role == Role::Lead {
                word.strong()
            } else {
                word.medium()
            };
            Row::new()
                .push(sign)
                .push(word)
                .spacing(kit.px(space::SMALL))
                .align_y(Alignment::Center)
                .into()
        };
        let side = match (self.only_icon, role, setting) {
            (true, ..) => 9.0,
            (_, Role::Lead, Setting::Bar) => 26.0,
            _ => 16.0,
        };
        let control: Press<'a, Message> = press(&kit, content, move |status| {
            paint(&kit, role, setting, busy, status)
        })
        .padding(kit.pad(0.0, side))
        .width(self.width)
        .height(match setting {
            Setting::Alone => Length::Fixed(kit.px(height::CONTROL)),
            _ => Length::Fill,
        })
        // Warnings below each other line up their actions.
        .no_narrower(if setting == Setting::WarmBar {
            kit.px(132.0)
        } else {
            0.0
        })
        .align_x(Alignment::Center)
        .named(self.word.clone())
        .busy(busy.then(|| match role {
            Role::Lead => kit.ink(Ink::OnLead),
            _ => kit.mark(),
        }))
        .on_press_maybe(self.on_press.filter(|_| usable));
        let control = match self.id {
            Some(id) => control.id(id),
            None => control,
        };
        if self.only_icon {
            tip(&kit, control, self.word).place(self.place).into()
        } else {
            control.into()
        }
    }
}

fn paint(
    kit: &Kit,
    role: Role,
    setting: Setting,
    busy: bool,
    status: Status,
) -> Paint {
    // Working is not the same as unavailable, so a busy action keeps its look.
    let disabled = status.disabled && !busy;
    if role == Role::Lead {
        let copper = kit.ink(Ink::Lead);
        let (fill, text) = if disabled {
            (mix(tone::PANEL, copper, 0.22), kit.ink(Ink::Dim))
        } else if status.pressed {
            // Darker, and its word would be hard to read.
            (mix(copper, tone::CANVAS, 0.08), kit.ink(Ink::OnLead))
        } else if status.hovered {
            (mix(copper, Color::WHITE, 0.14), kit.ink(Ink::OnLead))
        } else {
            (copper, kit.ink(Ink::OnLead))
        };
        return Paint::fill(fill).text(text);
    }
    let rest = match (setting, role) {
        (Setting::Alone, Role::Quiet) | (Setting::Bar | Setting::Foot, _) => {
            None
        }
        (Setting::WarmBar, _) => Some(tone::WARM_RAISED),
        _ => Some(tone::TRACK),
    };
    let warm = setting == Setting::WarmBar;
    let fill = if disabled {
        rest
    } else if status.pressed {
        Some(if role == Role::Danger {
            // The usual tone is too light below red words.
            mix(tone::TRACK, kit.ink(Ink::Danger), 0.2)
        } else if warm {
            mix(tone::WARM_RAISED, kit.ink(Ink::Attention), 0.22)
        } else {
            tone::PRESSED
        })
    } else if status.hovered {
        Some(if warm {
            mix(tone::WARM_RAISED, kit.ink(Ink::Attention), 0.12)
        } else {
            tone::HOVER
        })
    } else {
        rest
    };
    let text = match (role, setting) {
        _ if disabled => mix(tone::PANEL, kit.ink(Ink::Dim), 0.7),
        (Role::Danger, _) => kit.ink(Ink::Danger),
        (Role::Quiet, _) | (_, Setting::Bar | Setting::Foot) => {
            kit.ink(Ink::Soft)
        }
        _ => kit.ink(Ink::Text),
    };
    let edges = match (setting, role) {
        (Setting::Alone, Role::Danger) if !disabled => {
            Edges::all(tone::DANGER_SEAM)
        }
        (Setting::Alone, Role::Plain | Role::Danger) => {
            Edges::all(tone::SEAM_STRONG)
        }
        _ => Edges::NONE,
    };
    Paint {
        fill,
        edges,
        text: Some(text),
        ..Paint::default()
    }
}

impl<'a, Message: Clone + 'static> From<Action<'a, Message>>
    for Element<'a, Message>
{
    fn from(action: Action<'a, Message>) -> Self {
        action.view(Setting::Alone)
    }
}

/// Actions that belong together, joined to one control.
pub fn actions<'a, Message: Clone + 'static>(
    kit: &Kit,
    group: impl IntoIterator<Item = Action<'a, Message>>,
) -> Joined<'a, Message> {
    joined(group.into_iter().map(|one| one.view(Setting::Grouped)))
        .line(tone::SEAM_STRONG)
        .around()
        .height(kit.px(height::CONTROL))
}

/// Actions along the bottom of an inspector or a dialog, all of one width. A
/// line parts them from what lies above.
pub fn footer<'a, Message: Clone + 'static>(
    kit: &Kit,
    group: impl IntoIterator<Item = Action<'a, Message>>,
) -> Surface<'a, Message> {
    let actions = joined(group.into_iter().map(|one| one.view(Setting::Bar)))
        .line(tone::SEAM)
        .even()
        .height(kit.px(height::ACTIONS));
    surface(Paint::none(), actions)
        .width(Length::Fill)
        .padding(Padding::ZERO.top(1.0))
        .edge(Side::Top, tone::SEAM_STRONG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_on_an_action_stays_readable_while_it_is_used() {
        let kit = Kit::new(1.0);
        let settings = [
            Setting::Alone,
            Setting::Bar,
            Setting::Foot,
            Setting::WarmBar,
        ];
        for role in [Role::Plain, Role::Lead, Role::Quiet, Role::Danger] {
            for setting in settings {
                for (hovered, pressed) in
                    [(false, false), (true, false), (true, true)]
                {
                    let status = Status {
                        hovered,
                        pressed,
                        disabled: false,
                    };
                    let paint = paint(&kit, role, setting, false, status);
                    let fill = paint.fill.unwrap_or(tone::PANEL);
                    let word = paint.text.unwrap_or(kit.ink(Ink::Text));
                    assert!(
                        word.relative_contrast(fill) >= 4.5,
                        "{role:?} {setting:?} {status:?}"
                    );
                }
            }
        }
    }
}
