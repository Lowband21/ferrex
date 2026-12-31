//! Takes a long JSON list apart while it arrives.
//!
//! Some catalogues are hundreds of megabytes. Only one entry of them is in
//! memory at a time, and one that makes no sense does not cost the others.

/// No entry of a catalogue is this long.
const LONGEST: usize = 1024 * 1024;

/// What was sent is no list, or one of its entries has no end.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NotAList;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Before the list.
    Before,
    /// Where the next entry can start.
    Between,
    /// In the number that stands for a place in the list.
    Key,
    /// Between that number and its entry.
    Colon,
    /// In an entry.
    Inside,
    /// After the list.
    After,
}

/// Splits a list into the bytes of its entries.
///
/// PHP writes a list with gaps as an object: `{"0":{..},"7":{..}}`. That is a
/// list too, as long as every key is a number.
#[derive(Debug)]
pub(crate) struct Entries {
    place: Place,
    keyed: bool,
    key: usize,
    entry: Vec<u8>,
    depth: u32,
    quoted: bool,
    escaped: bool,
}

impl Entries {
    pub(crate) fn new() -> Self {
        Self {
            place: Place::Before,
            keyed: false,
            key: 0,
            entry: Vec::new(),
            depth: 0,
            quoted: false,
            escaped: false,
        }
    }

    /// Hands every entry that ends within `bytes` to `each`.
    pub(crate) fn feed(
        &mut self,
        bytes: &[u8],
        mut each: impl FnMut(&[u8]),
    ) -> Result<(), NotAList> {
        for &byte in bytes {
            match self.place {
                Place::Before => match byte {
                    // With the mark that some servers put before UTF-8.
                    b' ' | b'\n' | b'\r' | b'\t' | 0xEF | 0xBB | 0xBF => {}
                    b'[' => self.place = Place::Between,
                    b'{' => {
                        self.keyed = true;
                        self.place = Place::Between;
                    }
                    _ => return Err(NotAList),
                },
                Place::Between => match byte {
                    b' ' | b'\n' | b'\r' | b'\t' | b',' => {}
                    b']' if !self.keyed => self.place = Place::After,
                    b'}' if self.keyed => self.place = Place::After,
                    b'"' if self.keyed => {
                        self.key = 0;
                        self.place = Place::Key;
                    }
                    _ if self.keyed => return Err(NotAList),
                    _ => self.start(byte),
                },
                Place::Key => match byte {
                    b'0'..=b'9' if self.key < 20 => self.key += 1,
                    b'"' if self.key > 0 => self.place = Place::Colon,
                    _ => return Err(NotAList),
                },
                Place::Colon => match byte {
                    b' ' | b'\n' | b'\r' | b'\t' | b':' => {}
                    _ => self.start(byte),
                },
                Place::Inside => self.inside(byte, &mut each)?,
                Place::After => match byte {
                    b' ' | b'\n' | b'\r' | b'\t' => {}
                    _ => return Err(NotAList),
                },
            }
        }
        Ok(())
    }

    fn start(&mut self, byte: u8) {
        self.entry.clear();
        self.entry.push(byte);
        self.quoted = byte == b'"';
        self.escaped = false;
        self.depth = u32::from(matches!(byte, b'{' | b'['));
        self.place = Place::Inside;
    }

    fn inside(
        &mut self,
        byte: u8,
        each: &mut impl FnMut(&[u8]),
    ) -> Result<(), NotAList> {
        if self.quoted {
            self.entry.push(byte);
            match byte {
                _ if self.escaped => self.escaped = false,
                b'\\' => self.escaped = true,
                b'"' => self.quoted = false,
                _ => {}
            }
            // A word on its own ends with its quotation mark.
        } else if self.depth == 0 && matches!(byte, b',' | b']' | b'}') {
            each(&self.entry);
            self.place = match byte {
                b',' => Place::Between,
                _ => Place::After,
            };
        } else {
            self.entry.push(byte);
            match byte {
                b'"' => self.quoted = true,
                b'{' | b'[' => self.depth += 1,
                b'}' | b']' => {
                    self.depth = self.depth.saturating_sub(1);
                    if self.depth == 0 {
                        each(&self.entry);
                        self.place = Place::Between;
                    }
                }
                _ => {}
            }
        }
        if self.entry.len() > LONGEST {
            return Err(NotAList);
        }
        Ok(())
    }

    /// Whether the list has come to its end. A connection that breaks off
    /// must not look like a catalogue that got shorter.
    pub(crate) fn is_complete(&self) -> bool {
        self.place == Place::After
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entries of `text`, which arrives `step` bytes at a time.
    fn entries(text: &str, step: usize) -> Result<Vec<String>, NotAList> {
        let mut entries = Entries::new();
        let mut found = Vec::new();
        for bytes in text.as_bytes().chunks(step) {
            entries.feed(bytes, |entry| {
                found.push(String::from_utf8_lossy(entry).trim().to_owned());
            })?;
        }
        if entries.is_complete() {
            Ok(found)
        } else {
            Err(NotAList)
        }
    }

    #[test]
    fn a_list_comes_apart_wherever_it_is_cut() {
        let text =
            r#" [ {"a":"]}, \" {","b":[1,{"c":2}]} ,{"d":{}}, 7 , "x,]" ] "#;
        let expected = [
            r#"{"a":"]}, \" {","b":[1,{"c":2}]}"#,
            r#"{"d":{}}"#,
            "7",
            r#""x,]""#,
        ];
        for step in 1..=text.len() {
            assert_eq!(
                entries(text, step).as_deref(),
                Ok(&expected.map(String::from)[..]),
                "{step}"
            );
        }
        assert_eq!(entries("[]", 1), Ok(vec![]));
        assert_eq!(entries("\u{feff}[ ]\n", 1), Ok(vec![]));
    }

    #[test]
    fn a_list_with_gaps_is_one_too() {
        let text = r#"{"0":{"a":1}, "17" : {"b":"}"}}"#;
        for step in 1..=text.len() {
            let found = entries(text, step);
            let expected = [r#"{"a":1}"#, r#"{"b":"}"}"#].map(String::from);
            assert_eq!(found.as_deref(), Ok(&expected[..]), "{step}");
        }
        assert_eq!(entries("{}", 1), Ok(vec![]));
    }

    #[test]
    fn anything_else_is_not() {
        for text in [
            r#"{"user_info":{"auth":0}}"#,
            r#"{"error":"Unauthorized"}"#,
            "<html></html>",
            "null",
            "",
            // Broken off.
            r#"[{"a":1},{"b""#,
            r#"[{"a":1},"#,
            // Something follows.
            "[] []",
        ] {
            assert_eq!(entries(text, 3), Err(NotAList), "{text}");
        }
        let endless = format!("[\"{}", "x".repeat(LONGEST + 2));
        assert_eq!(entries(&endless, 4096), Err(NotAList));
    }
}
