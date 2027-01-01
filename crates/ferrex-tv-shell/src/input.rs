//! Decode SDL2 and LG's extended keyboard events. Don't borrow the union or
//! expose raw pointers to the Iced side of the bridge.
use iced_program::core::{
    Event as UiEvent, Point, SmolStr, input_method,
    keyboard::{
        self, Key, Location, Modifiers,
        key::{self, Named},
    },
    mouse, window,
};

#[derive(Debug)]
pub(crate) enum Event {
    Iced(UiEvent),
    Visibility(bool),
    MemoryPressure,
    Button {
        position: Point,
        button: mouse::Button,
        pressed: bool,
    },
    Expose,
}

/// Native SDL_Keycode values. A scancode with the keycode mask is a
/// non-printing key. Both key-down and key-up travel the same path.
const MASK: i32 = 1 << 30;
pub(crate) fn key_event(
    sym: i32,
    mods: u16,
    down: bool,
    repeat: bool,
    typing: bool,
) -> Option<UiEvent> {
    let mut modifiers = Modifiers::empty();
    modifiers.set(Modifiers::SHIFT, mods & 3 != 0);
    modifiers.set(Modifiers::CTRL, mods & 0xc0 != 0);
    modifiers.set(Modifiers::ALT, mods & 0x300 != 0);
    modifiers.set(Modifiers::LOGO, mods & 0xc00 != 0);
    let mut text = None;
    let key = if sym & MASK != 0 {
        Key::Named(match sym & !MASK {
            79 => Named::ArrowRight,
            80 => Named::ArrowLeft,
            81 => Named::ArrowDown,
            82 => Named::ArrowUp,
            88 => Named::Enter,
            101 | 118 => Named::ContextMenu,
            74 => Named::Home,
            77 => Named::End,
            75 => Named::PageUp,
            78 => Named::PageDown,
            268 => Named::BrowserSearch,
            270 => Named::Escape,
            258 => Named::MediaTrackNext,
            259 => Named::MediaTrackPrevious,
            260 => Named::MediaStop,
            261 => Named::MediaPlayPause,
            72 => Named::MediaPause,
            450 => Named::MediaPlay,
            285 => Named::MediaRewind,
            286 => Named::MediaFastForward,
            _ => return None,
        })
    } else {
        match sym {
            8 => Key::Named(Named::Backspace),
            9 => Key::Named(Named::Tab),
            13 => Key::Named(Named::Enter),
            27 => Key::Named(Named::Escape),
            32 => Key::Named(Named::Space),
            127 => Key::Named(Named::Delete),
            33..=126 => {
                let ch = SmolStr::new((sym as u8 as char).to_string());
                if !typing
                    && !modifiers.control()
                    && !modifiers.alt()
                    && !modifiers.logo()
                {
                    text = Some(ch.clone());
                }
                Key::Character(ch)
            }
            _ => return None,
        }
    };
    let physical_key =
        key::Physical::Unidentified(key::NativeCode::Unidentified);
    let location = Location::Standard;
    Some(UiEvent::Keyboard(if down {
        keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key,
            location,
            modifiers,
            text,
            repeat,
        }
    } else {
        keyboard::Event::KeyReleased {
            modified_key: key.clone(),
            key,
            physical_key,
            location,
            modifiers,
        }
    }))
}

/// Handle unmodified navigation and transport keys on the TV remote.
/// Editing keys and desktop shortcuts stay with Iced.
pub fn remote(event: &UiEvent) -> Option<(crate::Remote, bool, bool)> {
    use crate::Remote;
    let (key, modifiers, pressed, repeat) = match event {
        UiEvent::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) => (key, modifiers, true, *repeat),
        UiEvent::Keyboard(keyboard::Event::KeyReleased {
            key,
            modifiers,
            ..
        }) => (key, modifiers, false, false),
        _ => return None,
    };
    if !modifiers.is_empty() {
        return None;
    }
    let Key::Named(key) = key else { return None };
    let button = match key {
        Named::ArrowUp => Remote::Up,
        Named::ArrowDown => Remote::Down,
        Named::ArrowRight => Remote::Right,
        Named::ArrowLeft => Remote::Left,
        Named::Enter => Remote::Enter,
        Named::Escape => Remote::Back,
        Named::ContextMenu => Remote::Menu,
        Named::BrowserSearch => Remote::Search,
        Named::MediaPlay => Remote::Play,
        Named::MediaPause => Remote::Pause,
        Named::MediaPlayPause => Remote::PlayPause,
        Named::MediaStop => Remote::Stop,
        _ => return None,
    };
    Some((button, pressed, repeat))
}

// SDL_Event is padded to 56 bytes for ILP32 and LP64. The last four
// bytes contain the selection length on LG's text editing events.
#[repr(C, align(8))]
pub(crate) struct RawEvent([u8; 56]);
impl Default for RawEvent {
    fn default() -> Self {
        Self([0; 56])
    }
}
impl RawEvent {
    pub fn visibility(visible: bool) -> Self {
        let mut raw = Self::default();
        let kind = if visible { 0x106u32 } else { 0x103u32 };
        raw.0[..4].copy_from_slice(&kind.to_ne_bytes());
        raw
    }
    pub fn button(
        id: u32,
        key: crate::Remote,
        pressed: bool,
        lg: bool,
    ) -> Self {
        let mut raw = Self::default();
        let kind = if pressed { 0x300u32 } else { 0x301u32 };
        let (scan, sym): (i32, i32) = match key {
            crate::Remote::Back if lg => (461, 0),
            crate::Remote::Enter => (40, 13),
            crate::Remote::Back => (41, 27),
            _ => (key.code() & !MASK, key.code()),
        };
        raw.0[..4].copy_from_slice(&kind.to_ne_bytes());
        raw.0[8..12].copy_from_slice(&id.to_ne_bytes());
        let state = if lg { 16 } else { 12 };
        raw.0[state] = u8::from(pressed);
        raw.0[state + 4..state + 8].copy_from_slice(&scan.to_ne_bytes());
        raw.0[state + 8..state + 12].copy_from_slice(&sym.to_ne_bytes());
        raw
    }

    /// The system library adds a 32-bit input source after the window ID
    /// on keyboard, composition and text input events only. See the open
    /// webOS Homebrew NDK's "SDL struct fixes" release. Keep the layout
    /// difference local so modifiers and UTF-8 use the ordinary SDL path.
    pub fn unpack_webos_input(&mut self) {
        let kind = self.int(0);
        if !(0x300..=0x303).contains(&kind) {
            return;
        }
        self.0.copy_within(16..56, 12);
        if kind >= 0x302 {
            return;
        }
        // Some handset buttons carry only the TV scancode. In particular
        // Back is navigation even with a text editor open.
        let scan = self.int(16);
        let sym = self.int(20);
        let symbol = match scan {
            461 | 482 => 27,
            412 => MASK | 80,
            417 => MASK | 79,
            413 => MASK | 260,
            72 | 450 => MASK | scan,
            40 | 88 if sym == 0 => 13,
            41 | 270 if sym == 0 => 27,
            79..=82 if sym == 0 => MASK | scan,
            _ => return,
        };
        self.0[20..24].copy_from_slice(&symbol.to_ne_bytes());
    }
    fn int(&self, at: usize) -> i32 {
        i32::from_ne_bytes(self.0[at..at + 4].try_into().unwrap())
    }

    fn position(&self, width: i32, height: i32) -> Point {
        Point::new(
            self.int(20) as f32 * super::SIZE.width / width as f32,
            self.int(24) as f32 * super::SIZE.height / height as f32,
        )
    }

    fn text(&self) -> Option<&str> {
        let bytes = self.0[12..44].split(|byte| *byte == 0).next()?;
        std::str::from_utf8(bytes).ok()
    }

    pub fn decode(
        &self,
        (width, height): (i32, i32),
        typing: bool,
    ) -> Option<Event> {
        let ui = match self.int(0) {
            0x100 | 0x101 => UiEvent::Window(window::Event::CloseRequested),
            0x102 => return Some(Event::MemoryPressure),
            0x103 | 0x104 => return Some(Event::Visibility(false)),
            0x106 => return Some(Event::Visibility(true)),
            0x200 => match self.0[12] {
                1 | 9 => return Some(Event::Visibility(true)),
                2 | 7 => return Some(Event::Visibility(false)),
                3 | 5 | 6 => return Some(Event::Expose),
                11 => UiEvent::Mouse(mouse::Event::CursorLeft),
                12 => UiEvent::Window(window::Event::Focused),
                13 => UiEvent::Window(window::Event::Unfocused),
                14 => UiEvent::Window(window::Event::CloseRequested),
                _ => return None,
            },
            // When the keyboard is active, printable input comes from
            // TEXTINPUT. Key symbols are layout dependent and would also
            // activate shortcuts underneath the editor.
            0x300 | 0x301
                if typing
                    && (32..=126).contains(&self.int(20))
                    && u16::from_ne_bytes([self.0[24], self.0[25]]) & 0xfc0
                        == 0 =>
            {
                return None;
            }
            kind @ (0x300 | 0x301) => key_event(
                self.int(20),
                u16::from_ne_bytes([self.0[24], self.0[25]]),
                kind == 0x300,
                self.0[13] != 0,
                typing,
            )?,
            0x302 if typing => {
                let text = self.text()?;
                let from = self.int(44);
                let length = self.int(48);
                // SDL counts characters and Iced expects UTF-8 byte indices.
                let at = |n: i32| {
                    text.char_indices()
                        .nth(n as usize)
                        .map_or(text.len(), |(index, _)| index)
                };
                let selection = (from >= 0 && length >= 0)
                    .then(|| at(from)..at(from.saturating_add(length)));
                UiEvent::InputMethod(input_method::Event::Preedit(
                    text.to_owned(),
                    selection,
                ))
            }
            0x303 if typing => {
                let text = self.text()?;
                if text.is_empty() {
                    return None;
                }
                UiEvent::InputMethod(input_method::Event::Commit(
                    text.to_owned(),
                ))
            }
            0x400 if width > 0 && height > 0 => {
                UiEvent::Mouse(mouse::Event::CursorMoved {
                    position: self.position(width, height),
                })
            }
            kind @ (0x401 | 0x402) if width > 0 && height > 0 => {
                let button = match self.0[16] {
                    1 => mouse::Button::Left,
                    2 => mouse::Button::Middle,
                    3 => mouse::Button::Right,
                    _ => return None,
                };
                return Some(Event::Button {
                    position: self.position(width, height),
                    button,
                    pressed: kind == 0x401,
                });
            }
            0x403 => {
                let sign = if self.int(24) == 1 { -1.0 } else { 1.0 };
                UiEvent::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines {
                        x: sign * self.int(16) as f32,
                        y: sign * self.int(20) as f32,
                    },
                })
            }
            _ => return None,
        };
        Some(Event::Iced(ui))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lg_handset_has_a_source_word_and_separate_scan_and_symbol() {
        use crate::Remote::*;
        for (scan, sym, key) in [
            (461i32, 0i32, Back),
            (482, 8, Back),
            (79, MASK | 79, Right),
            (80, 0, Left),
            (81, MASK | 81, Down),
            (82, MASK | 82, Up),
            (40, 13, Enter),
            (412, 0, Left),
            (417, 0, Right),
            (450, 0, Play),
            (72, 0, Pause),
            (413, 0, Stop),
            (261, MASK | 261, PlayPause),
        ] {
            for (kind, down, repeat) in [
                (0x300i32, true, false),
                (0x300, true, true),
                (0x301, false, false),
            ] {
                // A literal TV event, independent of the test driver.
                let mut raw = RawEvent::default();
                raw.0[..4].copy_from_slice(&kind.to_ne_bytes());
                raw.0[12..16].copy_from_slice(&513u32.to_ne_bytes());
                raw.0[16] = u8::from(down);
                raw.0[17] = u8::from(repeat);
                raw.0[20..24].copy_from_slice(&scan.to_ne_bytes());
                raw.0[24..28].copy_from_slice(&sym.to_ne_bytes());
                raw.unpack_webos_input();
                let Some(Event::Iced(ui)) = raw.decode((1920, 1080), true)
                else {
                    panic!("Lost key {scan}")
                };
                assert_eq!(remote(&ui), Some((key, down, repeat)));
            }
        }
    }

    #[test]
    fn driver_exercises_both_keyboard_layouts() {
        use crate::Remote::*;
        for key in [
            Up, Down, Left, Right, Enter, Back, Menu, Search, Play, Pause,
            PlayPause, Stop,
        ] {
            for lg in [true, false] {
                let mut raw = RawEvent::button(7, key, true, lg);
                if lg {
                    assert_eq!(raw.0[16], 1);
                    raw.unpack_webos_input();
                }
                let Some(Event::Iced(ui)) = raw.decode((1920, 1080), false)
                else {
                    panic!("No event")
                };
                assert_eq!(remote(&ui), Some((key, true, false)));
            }
        }
    }

    #[test]
    fn lg_composition_selection_reaches_the_last_word_of_the_event() {
        let mut raw = RawEvent::default();
        raw.0[..4].copy_from_slice(&0x302i32.to_ne_bytes());
        raw.0[12..16].copy_from_slice(&1i32.to_ne_bytes());
        raw.0[16..22].copy_from_slice("한글".as_bytes());
        raw.0[48..52].copy_from_slice(&1i32.to_ne_bytes());
        raw.0[52..56].copy_from_slice(&1i32.to_ne_bytes());
        let mut commit = RawEvent(raw.0);
        commit.0[..4].copy_from_slice(&0x303i32.to_ne_bytes());
        raw.unpack_webos_input();
        assert!(matches!(
            raw.decode((1920,1080),true),
            Some(Event::Iced(UiEvent::InputMethod(input_method::Event::Preedit(text,Some(range)))))
            if text=="한글" && range==(3..6)
        ));
        commit.unpack_webos_input();
        assert!(matches!(
            commit.decode((1920,1080),true),
            Some(Event::Iced(UiEvent::InputMethod(input_method::Event::Commit(text))))
            if text=="한글"
        ));
        assert!(commit.decode((1920, 1080), false).is_none());
    }

    #[test]
    fn lg_modifiers_and_pointer_stay_in_their_own_fields() {
        let mut shifted = RawEvent::button(1, crate::Remote::Right, true, true);
        shifted.0[28] = 1;
        shifted.unpack_webos_input();
        let Some(Event::Iced(event)) = shifted.decode((1, 1), false) else {
            panic!("Lost keyboard event")
        };
        assert_eq!(remote(&event), None);
        let mut mouse = RawEvent::default();
        mouse.0[..4].copy_from_slice(&0x401i32.to_ne_bytes());
        mouse.0[16] = 1;
        mouse.0[20..24].copy_from_slice(&1920i32.to_ne_bytes());
        mouse.0[24..28].copy_from_slice(&1080i32.to_ne_bytes());
        let original = mouse.0;
        mouse.unpack_webos_input();
        assert_eq!(mouse.0, original);
    }

    #[test]
    fn app_notifications_are_distinct_from_keyboard_focus() {
        let decode = |kind: i32| {
            let mut raw = RawEvent::default();
            raw.0[..4].copy_from_slice(&kind.to_ne_bytes());
            raw.decode((1920, 1080), false)
        };
        assert!(matches!(decode(0x102), Some(Event::MemoryPressure)));
        for event in [0x103, 0x104] {
            assert!(matches!(decode(event), Some(Event::Visibility(false))));
        }
        assert!(matches!(decode(0x106), Some(Event::Visibility(true))));
    }
    #[test]
    fn magic_remote_click_without_preceding_motion_uses_logical_coordinates() {
        let mut raw = RawEvent::default();
        raw.0[..4].copy_from_slice(&0x401i32.to_ne_bytes());
        raw.0[16] = 1;
        raw.0[20..24].copy_from_slice(&1920i32.to_ne_bytes());
        raw.0[24..28].copy_from_slice(&1080i32.to_ne_bytes());
        assert!(
            matches!(raw.decode((3840,2160),false),Some(Event::Button{position,button:mouse::Button::Left,pressed:true}) if position==Point::new(960.,540.))
        );
        assert!(raw.decode((0, 0), false).is_none());
    }
    #[test]
    fn composition_uses_whole_characters_and_suppresses_the_physical_key() {
        let mut raw = RawEvent::default();
        raw.0[..4].copy_from_slice(&0x302i32.to_ne_bytes());
        raw.0[12..18].copy_from_slice("한글".as_bytes());
        raw.0[44..48].copy_from_slice(&1i32.to_ne_bytes());
        raw.0[48..52].copy_from_slice(&1i32.to_ne_bytes());
        assert!(
            matches!(raw.decode((1920,1080),true),Some(Event::Iced(UiEvent::InputMethod(input_method::Event::Preedit(text,Some(range))))) if text=="한글" && range==(3..6))
        );
        raw.0[..4].copy_from_slice(&0x300i32.to_ne_bytes());
        raw.0[20..24].copy_from_slice(&115i32.to_ne_bytes());
        assert!(raw.decode((1920, 1080), true).is_none());
        assert!(raw.decode((1920, 1080), false).is_some());
    }
    #[test]
    fn remote_repeats_and_keyup_remain_distinct() {
        let mut raw = RawEvent::default();
        raw.0[0..4].copy_from_slice(&0x300_i32.to_ne_bytes());
        raw.0[20..24].copy_from_slice(&(MASK | 80).to_ne_bytes());
        raw.0[13] = 1;
        assert!(matches!(
            raw.decode((0, 0), false),
            Some(Event::Iced(UiEvent::Keyboard(
                keyboard::Event::KeyPressed {
                    key: Key::Named(Named::ArrowLeft),
                    repeat: true,
                    ..
                }
            )))
        ));
        raw.0[0..4].copy_from_slice(&0x301_i32.to_ne_bytes());
        assert!(matches!(
            raw.decode((0, 0), false),
            Some(Event::Iced(UiEvent::Keyboard(
                keyboard::Event::KeyReleased {
                    key: Key::Named(Named::ArrowLeft),
                    ..
                }
            )))
        ));
        assert!(key_event(i32::MAX, 0, true, false, false).is_none());
    }
    #[test]
    fn dedicated_navigation_is_separate_from_editing() {
        use crate::Remote::*;
        for button in [Up, Down, Left, Right, Back, Enter, Search, Menu] {
            for pressed in [true, false] {
                let event =
                    key_event(button.code(), 0, pressed, true, true).unwrap();
                assert_eq!(remote(&event), Some((button, pressed, pressed)));
            }
        }
        assert_eq!(
            remote(&key_event(MASK | 270, 0, true, false, true).unwrap()),
            Some((Back, true, false))
        );
        for sym in [8, 47, 115, 127] {
            assert!(
                remote(&key_event(sym, 0, true, false, true).unwrap())
                    .is_none()
            );
        }
        assert!(
            remote(&key_event(MASK | 80, 3, true, false, true).unwrap())
                .is_none()
        );
    }

    #[test]
    fn text_is_committed_once() {
        let mut raw = RawEvent::default();
        raw.0[..4].copy_from_slice(&0x303_i32.to_ne_bytes());
        raw.0[12..14].copy_from_slice("é".as_bytes());
        assert!(raw.decode((1920, 1080), false).is_none());
        assert!(
            matches!(raw.decode((1920,1080),true),Some(Event::Iced(UiEvent::InputMethod(input_method::Event::Commit(text)))) if text=="é")
        );
        assert!(matches!(
            key_event(101, 0, true, false, true),
            Some(UiEvent::Keyboard(keyboard::Event::KeyPressed {
                text: None,
                ..
            }))
        ));
        raw.0[12] = 255;
        assert!(raw.decode((1920, 1080), true).is_none());
    }
}
