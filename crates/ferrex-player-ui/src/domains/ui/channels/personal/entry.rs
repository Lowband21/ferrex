//! Ten-foot text entry delegates accepted values to the same messages as
//! the desktop form. Opening the keypad is local to one draft and field.
use super::{
    Effect, Message, PersonalState, episodes, model::*, standard,
    visual::Context,
};
use crate::domains::ui::channels::keypad::{Input, Key, Kind};
use iced::{Element, widget::Id};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    Search(PickerTab),
    Episodes,
    Minutes,
    Window(episodes::Field),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    scene: Uuid,
    generation: Uuid,
    field: Field,
}

#[derive(Debug)]
pub(super) struct Entry {
    target: Target,
    input: Input,
}

impl Field {
    fn label(self) -> (&'static str, Kind) {
        use episodes::Field as Window;
        match self {
            Self::Name => ("Channel name", Kind::Name),
            Self::Search(PickerTab::Series) => ("Search series", Kind::Search),
            Self::Search(PickerTab::Collections) => {
                ("Search saved collections", Kind::Search)
            }
            Self::Episodes => ("Episodes per turn", Kind::Number),
            Self::Minutes => ("Minutes per turn", Kind::Minutes),
            Self::Window(Window::Season) => ("Season", Kind::Number),
            Self::Window(Window::Start) => ("First episode", Kind::Number),
            Self::Window(Window::End) => ("Last episode", Kind::Number),
        }
    }

    fn read(self, s: &PersonalState) -> Option<(Target, &str)> {
        let draft = s.draft.as_ref()?;
        if !s.visible || s.discard.is_some() || standard::following_entry(s) {
            return None;
        }
        let value = match (self, &s.presentation.route) {
            (Self::Name, Route::Sources(id))
                if *id == draft.id && s.episodes.is_none() =>
            {
                &draft.title
            }
            (Self::Search(tab), Route::Picker(id))
                if *id == draft.id && tab == s.presentation.picker_tab =>
            {
                match tab {
                    PickerTab::Series => &s.presentation.series_query,
                    PickerTab::Collections => &s.presentation.collections_query,
                }
            }
            (Self::Episodes, Route::TurnSettings(id))
                if *id == draft.id
                    && draft.turn_kind == TurnKind::EpisodeCount =>
            {
                &draft.episode_input
            }
            (Self::Minutes, Route::TurnSettings(id))
                if *id == draft.id
                    && draft.turn_kind == TurnKind::ApproximateTime =>
            {
                &draft.minute_input
            }
            (Self::Window(field), Route::Sources(id)) if *id == draft.id => {
                s.episodes.as_ref()?.input(s, field)?
            }
            _ => return None,
        };
        Some((
            Target {
                scene: s.scene,
                generation: draft.generation,
                field: self,
            },
            value,
        ))
    }

    fn accept(self, value: String) -> Message {
        match self {
            Self::Name => Message::NameChanged(value),
            Self::Search(_) => Message::PickerQuery(value),
            Self::Episodes => Message::EpisodeInput(value),
            Self::Minutes => Message::MinuteInput(value),
            Self::Window(field) => {
                Message::Episodes(episodes::Change::Type(field, value))
            }
        }
    }
}

impl Target {
    pub(super) fn id(&self) -> Id {
        Id::from(format!("channel-field:{:?}", self.field))
    }
    fn read(self, s: &PersonalState) -> Option<&str> {
        let (current, value) = self.field.read(s)?;
        (current == self).then_some(value)
    }
}

pub(super) fn field<'a>(
    s: &'a PersonalState,
    c: Context<'a>,
    field: Field,
    desktop: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    if !c.root.interface_mode.is_tenfoot() {
        return desktop.into();
    }
    let Some((target, value)) = field.read(s) else {
        return c.muted("Unavailable", 16.).into();
    };
    let label = field.label().0;
    let title = match field {
        Field::Window(_) if value.is_empty() => "Enter…".to_owned(),
        Field::Window(_) => value.to_owned(),
        _ if value.is_empty() => format!("{label}…"),
        _ => format!("{label}   ·   {value}"),
    };
    c.action(title, Message::EditField(target), true, false)
}

impl PersonalState {
    pub(crate) fn close_keypad(&mut self) {
        self.entry = None;
        self.last_entry = None;
    }

    pub(crate) fn keypad(&self) -> Option<&Input> {
        let entry = self.entry.as_ref()?;
        entry.target.read(self)?;
        Some(&entry.input)
    }

    pub(crate) fn editor_focus(&self) -> Option<Id> {
        if self.discard.is_some() {
            return Some(super::action_id(&Message::AskDiscard(false)));
        }
        if let Some(field) = self
            .last_entry
            .filter(|t| t.scene == self.scene)
            .map(|t| t.field)
            && let Some((target, _)) = field.read(self)
        {
            return Some(target.id());
        }
        if self.episodes.is_some() {
            return Some(super::action_id(&Message::Episodes(
                episodes::Change::Cancel,
            )));
        }
        let field = match self.presentation.route {
            Route::Sources(_)
                if matches!(
                    self.presentation.focus,
                    Some(FocusKey::Name(_))
                ) =>
            {
                Field::Name
            }
            Route::Picker(_) => Field::Search(self.presentation.picker_tab),
            _ => return None,
        };
        field.read(self).map(|(target, _)| target.id())
    }
}

pub(super) fn begin(s: &mut PersonalState, target: Target) -> Vec<Effect> {
    if s.keypad().is_none()
        && let Some(value) = target.read(s)
    {
        let (title, kind) = target.field.label();
        s.entry = Some(Entry {
            target,
            input: Input::new(title, kind, value),
        });
        s.last_entry = Some(target);
    }
    vec![]
}

pub(super) fn press(s: &mut PersonalState, id: Uuid, key: Key) -> Vec<Effect> {
    if s.keypad().is_none_or(|input| input.id != id) {
        return vec![];
    }
    let Some(apply) = s.entry.as_mut().and_then(|entry| entry.input.press(key))
    else {
        return vec![];
    };
    if let Some(entry) = s.entry.take()
        && apply
    {
        return super::update(s, entry.target.field.accept(entry.input.text));
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::super::{tests::ready, update};
    use super::*;
    use crate::domains::search::keyboard::TenFootKeyboardKey as K;

    fn open(s: &mut PersonalState, field: Field) -> Uuid {
        let (target, _) = field.read(s).unwrap();
        assert!(update(s, Message::EditField(target)).is_empty());
        s.keypad().unwrap().id
    }

    #[test]
    fn channel_draft_text_is_private_until_accepted_and_late_done_cannot_rename_another_field()
     {
        let mut s = ready();
        update(&mut s, Message::New);
        let id = open(&mut s, Field::Name);
        for ch in "CAT".chars() {
            assert!(
                update(
                    &mut s,
                    Message::Enter(id, Key::Press(K::Character(ch)))
                )
                .is_empty()
            );
        }
        assert!(s.draft.as_ref().unwrap().title.is_empty());
        update(&mut s, Message::Enter(id, Key::Press(K::Search)));
        assert_eq!(s.draft.as_ref().unwrap().title, "Cat");
        update(&mut s, Message::AddSource);
        let chooser = open(&mut s, Field::Search(PickerTab::Series));
        let apply = |id| Message::Enter(id, Key::Press(K::Search));
        assert!(
            update(
                &mut s,
                Message::Enter(chooser, Key::Press(K::Character('D')))
            )
            .is_empty()
        );
        assert!(update(&mut s, apply(id)).is_empty());
        assert_eq!(s.keypad().unwrap().text, "d");
        assert!(s.presentation.series_query.is_empty());
        update(&mut s, Message::Back);
        assert!(update(&mut s, apply(chooser)).is_empty());
        assert!(s.keypad().is_none() && s.presentation.series_query.is_empty());
        let next = open(&mut s, Field::Search(PickerTab::Series));
        update(&mut s, Message::Enter(next, Key::Press(K::Character('Z'))));
        update(&mut s, apply(next));
        assert_eq!(s.presentation.series_query, "z");
        update(&mut s, Message::PickerDone);
        assert_eq!(s.draft.as_ref().unwrap().title, "Cat");
        let generation = s.draft.as_ref().unwrap().generation;
        update(&mut s, Message::OpenTurnSettings);
        update(&mut s, Message::SetTurnKind(TurnKind::ApproximateTime));
        let minutes = open(&mut s, Field::Minutes);
        for key in [
            K::Clear,
            K::Character('4'),
            K::Character('Q'),
            K::Character('.'),
            K::Character('.'),
            K::Character('5'),
            K::Search,
        ] {
            update(&mut s, Message::Enter(minutes, Key::Press(key)));
        }
        assert_eq!(s.draft.as_ref().unwrap().minute_input, "4.5");
        update(&mut s, Message::SettingsCancel);
        let d = s.draft.as_ref().unwrap();
        assert_ne!(d.generation, generation);
        assert_eq!(d.minute_input, "45");
        assert!(s.writes.is_empty());
    }

    #[test]
    fn channel_settings_refuse_stale_discard_after_title_changes_or_a_return() {
        let mut s = ready();
        update(&mut s, Message::New);
        update(&mut s, Message::AskDiscard(true));
        let (draft, generation) = s.discard.unwrap();
        let old = Message::DiscardConfirmed {
            scene: s.scene,
            draft,
            generation,
        };
        update(&mut s, Message::Back);
        update(&mut s, Message::NameChanged("Weekends".to_owned()));
        update(&mut s, Message::AskDiscard(true));
        update(&mut s, old);
        assert_eq!(s.draft.as_ref().unwrap().title, "Weekends");
        let (draft, generation) = s.discard.unwrap();
        let scene = s.scene;
        update(
            &mut s,
            Message::DiscardConfirmed {
                scene,
                draft,
                generation,
            },
        );
        assert!(s.draft.is_none());
        assert_eq!(s.presentation.route, Route::Directory);
    }
}
