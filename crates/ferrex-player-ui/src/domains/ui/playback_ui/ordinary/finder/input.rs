//! Arrow keys belong to the silent picker for its lifetime. Key repeats
//! cannot advance, and a release from a previous visit cannot select a point.
use super::*;
use crate::common::focus::{SpatialAction, SpatialDirection};
use iced::{
    event,
    keyboard::{self, Key, key::Named},
};

fn key(event: keyboard::Event) -> Option<Action> {
    match event {
        keyboard::Event::KeyReleased {
            key: Key::Named(Named::ArrowRight),
            ..
        } => Some(Action::Release),
        keyboard::Event::KeyPressed {
            key: Key::Named(n),
            repeat: false,
            modifiers,
            ..
        } if !modifiers.control() && !modifiers.alt() && !modifiers.logo() => {
            Some(match n {
                Named::ArrowRight => Action::Hold,
                Named::ArrowLeft => Action::Earlier,
                Named::ArrowUp => Action::Focus(true),
                Named::ArrowDown => Action::Focus(false),
                Named::Tab => Action::Focus(modifiers.shift()),
                Named::Space => Action::Scan,
                Named::Enter => Action::Activate,
                Named::Escape | Named::Backspace => Action::Close,
                _ => return None,
            })
        }
        _ => None,
    }
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    let Some(picker) = state.ordinary_playback.finder.as_ref() else {
        return Subscription::none();
    };
    let keys = event::listen_with(|event, _, window| match event {
        iced::Event::Keyboard(k) => key(k).map(|a| (window, a)),
        _ => None,
    })
    .with(picker.id)
    .map(|(id, (window, a))| event(Kind::Key(id, window, a)));
    if (picker.scanning || picker.held.is_some()) && picker.next().is_some() {
        return Subscription::batch([
            keys,
            iced::time::every(Duration::from_millis(60))
                .with(picker.id)
                .map(|(id, _)| event(Kind::Tick(id, Instant::now()))),
        ]);
    }
    keys
}
pub(crate) fn spatial(
    state: &mut State,
    action: SpatialAction,
) -> Option<DomainUpdateResult> {
    use SpatialDirection::*;
    let picker = state.ordinary_playback.finder.as_ref()?;
    let a = match action {
        SpatialAction::Move(Left) => Action::Earlier,
        SpatialAction::Move(Right) => Action::Next,
        SpatialAction::Move(Up) => Action::Focus(true),
        SpatialAction::Move(Down) => Action::Focus(false),
        SpatialAction::Activate => Action::Activate,
        SpatialAction::Back => Action::Close,
        SpatialAction::Menu => Action::More,
        SpatialAction::Search => {
            return Some(super::super::result(Task::none()));
        }
    };
    let id = picker.id;
    Some(update(state, Event(Kind::Press(id, a))))
}
