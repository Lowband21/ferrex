//! Keyboard commands for a focused desktop poster. Selection belongs to
//! the occurrence on screen, including duplicates in different Home rails.
use super::{MenuButton, PosterMenuMessage};
use crate::{
    domains::ui::{messages::UiMessage, widgets::image_for::ImageFor},
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use iced::keyboard::{Event, Key, Modifiers, key::Named};

pub(crate) struct DesktopMenu {
    key: PosterInstanceKey,
    open: bool,
    selected: Option<MenuButton>,
    unavailable: super::Unavailable,
}

impl DesktopMenu {
    pub(crate) fn for_poster(state: &State, poster: &ImageFor) -> Self {
        let mut menu = Self::new(state, poster.instance().clone());
        if poster.instance().owner
            == crate::infra::shader_widgets::poster::PosterOwner::Catalog
        {
            menu.unavailable = poster.unavailable_actions();
        }
        menu
    }

    fn new(state: &State, key: PosterInstanceKey) -> Self {
        let ui = &state.domains.ui.state;
        let open = ui.poster_menu_open.as_ref() == Some(&key);
        let selected = ui
            .poster_menu_states
            .get(&key)
            .filter(|_| open)
            .and_then(|m| m.selection);
        Self {
            unavailable: ui.home_rows.actions.unavailable(&key),
            key,
            open,
            selected,
        }
    }

    pub(crate) fn appearance(&self) -> super::MenuAppearance {
        super::MenuAppearance {
            menu_hint: true,
            selected: self.selected,
            unavailable: self.unavailable,
            ..Default::default()
        }
    }

    pub(crate) fn command(&self, event: &Event) -> Option<UiMessage> {
        let Event::KeyPressed {
            key: Key::Named(key),
            modifiers,
            repeat,
            ..
        } = event
        else {
            return None;
        };
        self.on_key(key, modifiers, *repeat)
    }

    fn on_key(
        &self,
        key: &Named,
        modifiers: &Modifiers,
        repeat: bool,
    ) -> Option<UiMessage> {
        let toggle = (*key == Named::ContextMenu && modifiers.is_empty())
            || (*key == Named::F10 && *modifiers == Modifiers::SHIFT);
        let message = if toggle && !repeat {
            if self.open {
                PosterMenuMessage::Close(self.key.clone())
            } else {
                PosterMenuMessage::Open(self.key.clone())
            }
        } else if !self.open
            || (!modifiers.is_empty()
                && !(*key == Named::Tab && *modifiers == Modifiers::SHIFT))
        {
            return None;
        } else {
            use MenuButton::{Connections, Details, Play, Save, Watched};
            let choices: Vec<_> = [Play, Details, Watched, Save, Connections]
                .into_iter()
                .filter(|button| self.unavailable.allows(*button))
                .collect();
            let index = choices
                .iter()
                .position(|button| Some(*button) == self.selected);
            match key {
                Named::ArrowDown | Named::ArrowUp if !choices.is_empty() => {
                    let next = if *key == Named::ArrowDown {
                        index.map_or(0, |i| (i + 1) % choices.len())
                    } else {
                        index
                            .unwrap_or(0)
                            .checked_sub(1)
                            .unwrap_or(choices.len() - 1)
                    };
                    PosterMenuMessage::Select(self.key.clone(), choices[next])
                }
                Named::Escape | Named::Tab => {
                    PosterMenuMessage::Close(self.key.clone())
                }
                Named::Enter | Named::Space if !repeat => {
                    PosterMenuMessage::ButtonClicked(
                        self.key.clone(),
                        self.selected.unwrap_or(Details),
                    )
                }
                _ => return None,
            }
        };
        Some(UiMessage::PosterMenu(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::ui::menu::poster_menu_update;

    #[test]
    fn unavailable_home_commands_cannot_receive_a_keyboard_selection() {
        let key = PosterInstanceKey::standalone(uuid::Uuid::from_u128(7));
        let menu = DesktopMenu {
            key,
            open: true,
            selected: Some(MenuButton::Details),
            unavailable: crate::domains::ui::menu::Unavailable::from_commands(
                &[
                    None,
                    Some(UiMessage::NoOp),
                    None,
                    None,
                    Some(UiMessage::NoOp),
                ],
            ),
        };
        for arrow in [Named::ArrowUp, Named::ArrowDown] {
            assert!(matches!(
                menu.on_key(&arrow, &Modifiers::empty(), false),
                Some(UiMessage::PosterMenu(PosterMenuMessage::Select(
                    _,
                    MenuButton::Connections
                )))
            ));
        }
    }

    #[tokio::test]
    async fn keyboard_can_open_connections_from_the_back_of_the_cover() {
        let mut state = State::default();
        state.domains.settings.display.reduce_poster_motion = true;
        let key = PosterInstanceKey::standalone(uuid::Uuid::from_u128(8));
        drop(poster_menu_update(
            &mut state,
            PosterMenuMessage::Open(key.clone()),
        ));
        let menu = DesktopMenu::new(&state, key.clone());
        assert_eq!(menu.selected, Some(MenuButton::Play));
        let Some(UiMessage::PosterMenu(up)) =
            menu.on_key(&Named::ArrowUp, &Modifiers::empty(), false)
        else {
            panic!("Up selects the last available row");
        };
        drop(poster_menu_update(&mut state, up));
        let menu = DesktopMenu::new(&state, key.clone());
        assert_eq!(menu.selected, Some(MenuButton::Connections));
        assert!(matches!(
            menu.on_key(&Named::Enter, &Modifiers::empty(), false),
            Some(UiMessage::PosterMenu(PosterMenuMessage::ButtonClicked(target, MenuButton::Connections))) if target == key
        ));
    }

    #[tokio::test]
    async fn keyboard_menu_tracks_the_poster_occurrence_and_wraps_to_connections()
     {
        let mut state = State::default();
        state.domains.settings.display.reduce_poster_motion = true;
        let key = PosterInstanceKey::standalone(uuid::Uuid::from_u128(9));
        let other = key.clone().with_item_identity(Some("second row".into()));
        let press = |state: &State, id: &PosterInstanceKey, key, mods| {
            match DesktopMenu::new(state, id.clone()).on_key(&key, &mods, false)
            {
                Some(UiMessage::PosterMenu(cmd)) => Some(cmd),
                None => None,
                _ => panic!("unexpected non-menu action"),
            }
        };
        let none = Modifiers::empty();
        assert!(press(&state, &key, Named::F10, none).is_none());
        for (keycode, mods, selection) in [
            (Named::F10, Modifiers::SHIFT, MenuButton::Play),
            (Named::ArrowUp, none, MenuButton::Connections),
            (Named::ArrowDown, none, MenuButton::Play),
            (Named::ArrowDown, none, MenuButton::Details),
        ] {
            let command = press(&state, &key, keycode, mods).unwrap();
            drop(poster_menu_update(&mut state, command));
            assert_eq!(
                DesktopMenu::new(&state, key.clone()).selected,
                Some(selection)
            );
            assert!(press(&state, &other, Named::ArrowDown, none).is_none());
        }
        assert!(matches!(press(&state,&key,Named::Enter,none),
            Some(PosterMenuMessage::ButtonClicked(target,MenuButton::Details)) if target==key));
        assert!(
            DesktopMenu::new(&state, key.clone())
                .on_key(&Named::Enter, &none, true)
                .is_none()
        );
        let close = press(&state, &key, Named::Tab, Modifiers::SHIFT).unwrap();
        drop(poster_menu_update(&mut state, close));
        assert!(state.domains.ui.state.poster_menu_open.is_none());
    }
}
