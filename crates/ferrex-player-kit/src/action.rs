//! Buttons.

use crate::arrange::{Arranged, Joined, joined, lines};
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
use iced::{Alignment, Color, Element, Length, Padding, Rectangle, Size};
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
    /// Helps beside what a page shows, or stands there many times. Only its
    /// bright word says that it can be pressed.
    Bare,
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
        name: None,
        icon: None,
        only_icon: false,
        role: Role::Plain,
        on: false,
        on_press: None,
        id: None,
        busy: false,
        disabled: false,
        width: Length::Shrink,
        more: None,
        place: Place::Below,
    }
}

/// See [`action`].
#[derive(Clone)]
pub struct Action<'a, Message> {
    kit: Kit,
    word: Cow<'a, str>,
    name: Option<Cow<'a, str>>,
    icon: Option<Icon>,
    only_icon: bool,
    role: Role,
    on: bool,
    on_press: Option<Message>,
    id: Option<Id>,
    busy: bool,
    disabled: bool,
    width: Length,
    more: Option<Cow<'a, str>>,
    place: Place,
}

crate::opaque_debug!(Action);

/// The room in units on each side of its word.
const SIDE: f32 = 16.0;

/// The same without a ground, where more would look like a gap.
const BARE_SIDE: f32 = 10.0;

/// Where an action lies, which decides about its outline and height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    /// By itself.
    Alone,
    /// In a group that has its own outline.
    Grouped,
    /// In a bar, as high as the bar.
    Bar,
    /// In the tall bar on top of a page, as high as the bar.
    Head,
    /// In the low strip at the bottom of the window, with smaller words.
    Foot,
    /// In a bar that asks for attention.
    WarmBar,
}

impl<'a, Message> Action<'a, Message> {
    /// Makes it the leading action, in the second color.
    #[must_use]
    pub fn lead(self) -> Self {
        self.role(Role::Lead)
    }

    /// Leaves only its word, or its sign and its word.
    #[must_use]
    pub fn bare(self) -> Self {
        self.role(Role::Bare)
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

    /// Shows that what it switches is on, or that what it opens is open. Its
    /// sign has the accent, or its word where it has no sign.
    #[must_use]
    pub fn on(self, on: bool) -> Self {
        Self { on, ..self }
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

    /// Says what it does in full, where the word on it only makes sense beside
    /// what stands around it. It is found by this name.
    #[must_use]
    pub fn named(self, name: impl IntoFragment<'a>) -> Self {
        Self {
            name: Some(name.into_fragment()),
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

    /// Says more about it in a hint, such as what follows from it.
    #[must_use]
    pub fn explained(self, words: impl IntoFragment<'a>) -> Self {
        Self {
            more: Some(words.into_fragment()),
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

    /// How far its word stands in from where it seems to begin.
    pub(crate) fn inset(&self) -> f32 {
        if self.role == Role::Bare {
            BARE_SIDE
        } else {
            0.0
        }
    }
}

impl<'a, Message: Clone + 'static> Action<'a, Message> {
    pub(crate) fn view(self, setting: Setting) -> Element<'a, Message> {
        let kit = self.kit;
        let (role, busy) = (self.role, self.busy);
        let usable = !busy && !self.disabled;
        let on = self.on && usable && self.on_press.is_some();
        let sign = self.icon.map(|sign| {
            let sign = icon(&kit, sign);
            if on { sign.ink(Ink::Live) } else { sign }
        });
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
            let word = if on && sign.is_none() {
                word.ink(Ink::Live)
            } else {
                word
            };
            Row::new()
                .push(sign)
                .push(word)
                .spacing(kit.px(space::SMALL))
                .align_y(Alignment::Center)
                .into()
        };
        let side = match (self.only_icon, role, setting) {
            (true, _, Setting::Head) => space::TINY,
            (true, ..) => 9.0,
            (_, Role::Lead, Setting::Bar | Setting::Head) => 26.0,
            (_, Role::Bare, Setting::Alone) => BARE_SIDE,
            _ => SIDE,
        };
        let least = match (self.only_icon, setting) {
            // A square where there is room. The sign stays whole without it.
            (true, Setting::Head) => kit.px(height::HEADER) - 1.0,
            // Warnings below each other line up their actions.
            (_, Setting::WarmBar) => kit.px(132.0),
            _ => 0.0,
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
        .no_narrower(least)
        .align_x(Alignment::Center)
        .named(self.name.unwrap_or_else(|| self.word.clone()))
        .busy(busy.then(|| match role {
            Role::Lead => kit.ink(Ink::OnLead),
            _ => kit.mark(),
        }))
        .on_press_maybe(self.on_press.filter(|_| usable));
        let control = match self.id {
            Some(id) => control.id(id),
            None => control,
        };
        let hint = self.more.or(self.only_icon.then_some(self.word));
        // Also without a hint. Otherwise an action that gives up its word in a
        // narrow row would be a new control there, without the keyboard.
        tip(&kit, control, hint.unwrap_or_default())
            .place(self.place)
            .into()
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
        let lead = kit.ink(Ink::Lead);
        let (fill, text) = if disabled {
            (mix(tone::panel(), lead, 0.22), kit.ink(Ink::Dim))
        } else if status.pressed {
            // Darker, and its word would be hard to read.
            (mix(lead, tone::canvas(), 0.08), kit.ink(Ink::OnLead))
        } else if status.hovered {
            (mix(lead, Color::WHITE, 0.14), kit.ink(Ink::OnLead))
        } else {
            (lead, kit.ink(Ink::OnLead))
        };
        return Paint::fill(fill).text(text);
    }
    let flat = matches!(setting, Setting::Bar | Setting::Head | Setting::Foot);
    let rest = match (setting, role) {
        (Setting::Alone, Role::Quiet) | (_, Role::Bare) => None,
        _ if flat => None,
        (Setting::WarmBar, _) => Some(tone::warm_raised()),
        _ => Some(tone::track()),
    };
    let warm = setting == Setting::WarmBar;
    let fill = if disabled {
        rest
    } else if status.pressed {
        Some(if role == Role::Danger {
            // The usual tone is too light below red words.
            mix(tone::track(), kit.ink(Ink::Danger), 0.2)
        } else if warm {
            mix(tone::warm_raised(), kit.ink(Ink::Attention), 0.22)
        } else {
            tone::pressed()
        })
    } else if status.hovered {
        Some(if warm {
            mix(tone::warm_raised(), kit.ink(Ink::Attention), 0.12)
        } else {
            tone::hover()
        })
    } else {
        rest
    };
    let text = match role {
        _ if disabled => mix(tone::panel(), kit.ink(Ink::Dim), 0.7),
        Role::Danger => kit.ink(Ink::Danger),
        Role::Quiet => kit.ink(Ink::Soft),
        _ if flat => kit.ink(Ink::Soft),
        _ => kit.ink(Ink::Text),
    };
    let edges = match (setting, role) {
        (Setting::Alone, Role::Danger) if !disabled => {
            Edges::all(tone::danger_seam())
        }
        (Setting::Alone, Role::Plain | Role::Danger) => {
            Edges::all(tone::seam_strong())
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
        .line(tone::seam_strong())
        .around()
        .height(kit.px(height::CONTROL))
}

/// Actions along the bottom of an inspector or a dialog. They are equally
/// wide, or go on several lines where that would cut one of them. In a panel
/// much wider than they need they stay together at its end. A line parts them
/// from what lies above.
pub fn footer<'a, Message: Clone + 'static>(
    kit: &Kit,
    group: impl IntoIterator<Item = Action<'a, Message>>,
) -> Surface<'a, Message> {
    let group = group.into_iter().map(|one| one.view(Setting::Bar));
    let actions = Arranged {
        kit: *kit,
        children: group.collect(),
        rule: share,
        cells: Some((0, tone::seam())),
    };
    surface(Paint::none(), actions)
        .width(Length::Fill)
        .padding(Padding::ZERO.top(1.0))
        .edge(Side::Top, tone::seam_strong())
}

/// The most room in units that the actions along the bottom fill. Stretched
/// any further, they would not look like something to press.
const TOGETHER: f32 = 520.0;

/// Where the actions along the bottom go.
fn share(kit: &Kit, sizes: &[Size], room: f32) -> Vec<Rectangle> {
    let count = sizes.len() as f32;
    let between = count - 1.0;
    let widest = sizes.iter().map(|one| one.width).fold(0.0, f32::max);
    let needed = widest * count + between;
    if needed > room {
        return lines(kit, sizes, room, 0.0);
    }
    let filled = needed.max(kit.px(TOGETHER)).min(room);
    // A rest too narrow for one more of them looks like one without its word.
    let more = ((filled - between) / count).min(kit.px(TOGETHER / 2.0));
    let filled = if room - filled < more { room } else { filled };
    let same = Size::new((filled - between) / count, 0.0);
    let mut places = lines(kit, &vec![same; sizes.len()], filled, 0.0);
    for place in &mut places {
        place.x += (room - filled).round();
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_along_the_bottom_take_another_line_before_a_word_is_cut() {
        for scale in [1.0, 1.5] {
            let kit = Kit::new(scale);
            let at = |room: f32| {
                let sizes = [150.0, 76.0, 90.0];
                let sizes = sizes.map(|one| Size::new(one * scale, 20.0));
                share(&kit, &sizes, room * scale)
            };
            let ends = |line: &[Rectangle], room: f32| {
                let last = line.last().unwrap();
                assert_eq!(line[0].x, 0.0);
                assert_eq!(last.x + last.width, room * scale, "it is filled");
            };
            // Equally wide, to the pixel that the lines between them take.
            let wide = at(500.0);
            ends(&wide, 500.0);
            assert!(wide.iter().all(|one| one.y == 0.0));
            assert!((wide[0].width - wide[2].width).abs() <= 1.0);
            // The long one needs more than a third.
            let tight = at(360.0);
            ends(&tight, 360.0);
            assert!(tight.iter().all(|one| one.y == 0.0));
            assert!(tight[0].width >= 150.0 * scale);
            // The last one, which goes ahead, gets a line of its own.
            let narrow = at(260.0);
            ends(&narrow[..2], 260.0);
            ends(&narrow[2..], 260.0);
            assert_eq!(narrow[0].y, narrow[1].y);
            assert!(narrow[2].y > narrow[0].y + narrow[0].height);
        }
    }

    #[test]
    fn actions_stay_together_at_the_end_of_a_wide_panel() {
        let kit = Kit::new(1.0);
        let places = share(&kit, &[Size::new(90.0, 20.0); 2], 1500.0);
        let [clear, apply] = places.as_slice() else {
            panic!("there are two of them")
        };
        assert_eq!(apply.x + apply.width, 1500.0);
        assert_eq!(apply.x + apply.width - clear.x, TOGETHER);
        assert_eq!(clear.x + clear.width + 1.0, apply.x);
        // Too little room for a third one is filled from end to end.
        for room in [540.0, 700.0] {
            let places = share(&kit, &[Size::new(90.0, 20.0); 2], room);
            assert_eq!(places[0].x, 0.0);
            assert_eq!(places[1].x + places[1].width, room);
        }
        let one = |room| share(&kit, &[Size::new(90.0, 20.0)], room)[0].width;
        assert_eq!((one(680.0), one(900.0)), (680.0, TOGETHER));
        // Long words get what they need.
        let places = share(&kit, &[Size::new(400.0, 20.0); 2], 1500.0);
        assert!(places.iter().all(|one| one.width >= 400.0));
    }

    #[test]
    fn the_word_on_an_action_stays_readable_while_it_is_used() {
        let kit = Kit::new(1.0);
        let settings = [
            Setting::Alone,
            Setting::Bar,
            Setting::Head,
            Setting::Foot,
            Setting::WarmBar,
        ];
        let roles = [
            Role::Plain,
            Role::Lead,
            Role::Bare,
            Role::Quiet,
            Role::Danger,
        ];
        for role in roles {
            for setting in settings {
                let below = match setting {
                    Setting::WarmBar => tone::warm(),
                    _ => tone::panel(),
                };
                for (hovered, pressed) in
                    [(false, false), (true, false), (true, true)]
                {
                    let status = Status {
                        hovered,
                        pressed,
                        disabled: false,
                    };
                    let paint = paint(&kit, role, setting, false, status);
                    let fill = paint.fill.unwrap_or(below);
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
