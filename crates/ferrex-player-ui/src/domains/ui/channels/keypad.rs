//! A TV editor buffers input until the viewer accepts it. A keystroke
//! never starts a search, changes the draft or refreshes a preview.
use crate::domains::search::keyboard::TenFootKeyboardKey as K;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Press(K),
    Shift,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Name,
    Text,
    Search,
    Number,
    Minutes,
}

#[derive(Debug)]
pub struct Input {
    pub id: Uuid,
    pub title: &'static str,
    pub kind: Kind,
    pub text: String,
    pub upper: bool,
}

impl Input {
    pub fn new(title: &'static str, kind: Kind, value: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            title,
            kind,
            text: value.to_owned(),
            upper: kind == Kind::Name && value.trim().is_empty(),
        }
    }

    pub fn numeric(&self) -> bool {
        matches!(self.kind, Kind::Number | Kind::Minutes)
    }

    pub fn letter(&self, ch: char) -> char {
        if self.upper {
            ch.to_ascii_uppercase()
        } else {
            ch.to_ascii_lowercase()
        }
    }

    /// Search occupies the affirmative key in the shared keyboard. Done
    /// occupies Cancel. Only the former commits a completed value.
    pub fn press(&mut self, key: Key) -> Option<bool> {
        match key {
            Key::Press(K::Search) => return Some(true),
            Key::Press(K::Done) => return Some(false),
            Key::Press(K::Character(ch))
                if !ch.is_control()
                    && (!self.numeric()
                        || ch.is_ascii_digit()
                        || (ch == '.'
                            && self.kind == Kind::Minutes
                            && !self.text.contains('.'))) =>
            {
                self.text.push(self.letter(ch));
                if ch.is_alphabetic() {
                    self.upper = false;
                }
            }
            Key::Press(K::Space) if !self.numeric() => self.text.push(' '),
            Key::Press(K::Backspace) => {
                self.text.pop();
            }
            Key::Press(K::Clear) => self.text.clear(),
            Key::Shift if !self.numeric() => {
                self.upper = !self.upper;
                return None;
            }
            _ => {}
        }
        if self.text.is_empty() && self.kind == Kind::Name {
            self.upper = true;
        }
        None
    }
}
