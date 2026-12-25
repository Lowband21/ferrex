//! The settings file, which people may also edit by hand.

use crate::{
    catalog::{self, Setting},
    settings::{Layer, Problem},
    value::Value,
};
use std::collections::BTreeSet;
use toml_edit::{
    Array, Decor, Document, DocumentMut, Item, Table, TableLike, Value as Toml,
};

/// Stands at the top of a new file.
const HEADER: &str = "\
# The settings of this Ferrex server.
#
# The console writes this file, and you may edit it as well. Ferrex notices
# and checks every change. A line it cannot use is reported in the console,
# and the setting keeps the value it had.
";

/// The entry that names settings the console must not change.
const LOCKED: &str = "locked";

/// What a file says.
#[derive(Debug, Default, PartialEq)]
pub struct Reading {
    /// The values that can be used.
    pub layer: Layer,
    /// Settings that the file locks. Only a declared file may do that.
    pub locked: BTreeSet<&'static str>,
    /// The lines that cannot be used.
    pub problems: Vec<Problem>,
    /// The settings those lines were meant for, which keep their value.
    pub refused: BTreeSet<&'static str>,
}

/// Reads a settings file. `place` is what people call it.
///
/// Fails when the file as a whole is not TOML. Lines that cannot be used are
/// reported one by one, and the rest is used.
pub fn read(text: &str, place: &str) -> Result<Reading, Problem> {
    let document = Document::parse(text).map_err(|error| {
        let line = error.span().map(|span| line(text, span.start));
        Problem {
            place: at(place, line),
            message: format!("cannot be read: {}", error.message()),
        }
    })?;
    let mut reader = Reader {
        text,
        place,
        reading: Reading::default(),
    };
    reader.table(document.as_table(), "");
    Ok(reader.reading)
}

struct Reader<'a> {
    text: &'a str,
    place: &'a str,
    reading: Reading,
}

impl Reader<'_> {
    fn table(&mut self, table: &dyn TableLike, prefix: &str) {
        for (name, item) in table.iter() {
            let key = format!("{prefix}{name}");
            let place = item
                .span()
                .or_else(|| table.key(name).and_then(|key| key.span()))
                .map(|span| line(self.text, span.start));
            let mut refuse = |message: String| {
                let place = at(self.place, place);
                self.reading.problems.push(Problem { place, message });
            };
            if key == LOCKED {
                match texts(item) {
                    Some(names) => self.lock(&names),
                    None => refuse("`locked` has to be a list of names".into()),
                }
            } else if let Some(setting) = catalog::find(&key) {
                let value = value(item)
                    .ok_or_else(|| "has another kind of value".to_owned())
                    .and_then(|value| setting.kind.check(&value));
                match value {
                    Ok(value) => self.reading.layer.set(setting, Some(value)),
                    Err(message) => {
                        refuse(format!("`{key}` {message}"));
                        self.reading.refused.insert(setting.key);
                    }
                }
            } else if catalog::has_group(&key)
                && let Some(inner) = item.as_table_like()
            {
                self.table(inner, &format!("{key}."));
            } else {
                refuse(unknown(&key));
            }
        }
    }

    /// A lock names one setting or everything under a name.
    fn lock(&mut self, names: &[String]) {
        for name in names {
            let below = format!("{name}.");
            let keys = catalog::settings()
                .map(|setting| setting.key)
                .filter(|key| key == name || key.starts_with(&below));
            let before = self.reading.locked.len();
            self.reading.locked.extend(keys);
            if self.reading.locked.len() == before
                && !self.reading.locked.contains(name.as_str())
            {
                let place = format!("{}, `{LOCKED}`", self.place);
                let message = unknown(name);
                self.reading.problems.push(Problem { place, message });
            }
        }
    }
}

fn unknown(key: &str) -> String {
    match catalog::nearest(key) {
        Some(near) => {
            format!("there is no setting `{key}`. Did you mean `{near}`?")
        }
        None => format!("there is no setting `{key}`"),
    }
}

fn line(text: &str, position: usize) -> usize {
    let before = text.get(..position).unwrap_or(text);
    before.matches('\n').count() + 1
}

fn at(place: &str, line: Option<usize>) -> String {
    line.map_or_else(
        || place.to_owned(),
        |line| format!("{place}, line {line}"),
    )
}

fn value(item: &Item) -> Option<Value> {
    let value = item.as_value()?;
    Some(match value {
        Toml::Boolean(on) => Value::Switch(*on.value()),
        Toml::Integer(number) => Value::Number(*number.value()),
        Toml::Float(number) => Value::Decimal(*number.value()),
        Toml::String(text) => Value::Text(text.value().clone()),
        Toml::Array(_) => Value::List(texts(item)?),
        Toml::Datetime(_) | Toml::InlineTable(_) => return None,
    })
}

fn texts(item: &Item) -> Option<Vec<String>> {
    let entries = item.as_array()?.iter();
    entries
        .map(|entry| entry.as_str().map(str::to_owned))
        .collect()
}

/// Writes changes into the text of a file. Comments, order and everything
/// else that people wrote stay as they are. `None` removes a setting.
pub fn rewrite(
    text: &str,
    changes: &[(&'static Setting, Option<Value>)],
) -> Result<String, Problem> {
    let blank = text.trim().is_empty();
    let mut document: DocumentMut =
        text.parse()
            .map_err(|error: toml_edit::TomlError| Problem {
                place: at("", error.span().map(|span| line(text, span.start))),
                message: format!("cannot be read: {}", error.message()),
            })?;
    for (setting, value) in changes {
        let path: Vec<&str> = setting.key.split('.').collect();
        match value {
            Some(value) => write(document.as_table_mut(), &path, value),
            None => {
                remove(document.as_table_mut(), &path);
            }
        }
    }
    let text = document.to_string();
    Ok(if blank && !text.trim().is_empty() {
        format!("{HEADER}\n{}", text.trim_start())
    } else {
        text
    })
}

/// A new file with everything that a layer has. `head` is what it says about
/// itself first.
pub fn write_all(head: &str, layer: &Layer) -> String {
    let mut document = DocumentMut::new();
    for (key, value) in layer.iter() {
        let path: Vec<&str> = key.split('.').collect();
        write(document.as_table_mut(), &path, value);
    }
    format!("{head}\n{}", document.to_string().trim_start())
}

fn write(table: &mut dyn TableLike, path: &[&str], value: &Value) {
    let (name, rest) = path.split_first().expect("a key has a name");
    if rest.is_empty() {
        let mut new = toml(value);
        if let Some(Item::Value(old)) = table.get(name) {
            *new.decor_mut() = old.decor().clone();
        }
        table.insert(name, Item::Value(new));
        return;
    }
    let is_group = |item: &Item| item.is_table_like();
    if !table.get(name).is_some_and(is_group) {
        let mut group = Table::new();
        // Its heading is only written when it has values of its own.
        group.set_implicit(true);
        table.insert(name, Item::Table(group));
    }
    let group = table.get_mut(name).and_then(Item::as_table_like_mut);
    write(group.expect("it was just made one"), rest, value);
}

/// Returns whether the table is empty afterwards.
fn remove(table: &mut dyn TableLike, path: &[&str]) -> bool {
    let (name, rest) = path.split_first().expect("a key has a name");
    let gone = rest.is_empty()
        || table
            .get_mut(name)
            .and_then(Item::as_table_like_mut)
            .is_some_and(|group| remove(group, rest));
    if gone {
        table.remove(name);
    }
    table.is_empty()
}

fn toml(value: &Value) -> Toml {
    let mut new = match value {
        Value::Switch(on) => Toml::from(*on),
        Value::Number(number) => Toml::from(*number),
        Value::Decimal(number) => Toml::from(*number),
        Value::Text(text) => Toml::from(text.as_str()),
        Value::List(texts) => {
            Toml::from(texts.iter().map(String::as_str).collect::<Array>())
        }
    };
    *new.decor_mut() = Decor::new(" ", "");
    new
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::scanning::{WATCH_EVERY, WATCH_MODE};

    fn text(text: &str) -> Option<Value> {
        Some(Value::Text(text.into()))
    }

    #[test]
    fn one_bad_line_does_not_spoil_the_others() {
        let file = "\
[scanning.watch]
mode = \"timer\"
every = \"often\"
evry = \"5m\"

[skaning]
x = 1
";
        let reading = read(file, "ferrex.toml").unwrap();
        assert_eq!(
            reading.layer.get(WATCH_MODE.name()),
            text("timer").as_ref()
        );
        assert_eq!(reading.layer.iter().count(), 1);
        let said: Vec<_> = reading
            .problems
            .iter()
            .map(|problem| format!("{}: {}", problem.place, problem.message))
            .collect();
        assert_eq!(
            said[0],
            "ferrex.toml, line 3: `scanning.watch.every` has to be a time \
             such as 30s or 5m"
        );
        assert_eq!(
            said[1],
            "ferrex.toml, line 4: there is no setting `scanning.watch.evry`. \
             Did you mean `scanning.watch.every`?"
        );
        assert!(said[2].starts_with("ferrex.toml, line 6: "), "{}", said[2]);
        assert_eq!(said.len(), 3);
        assert!(reading.refused.contains(WATCH_EVERY.name()));

        let broken = read("[scanning.watch\nmode = 1", "ferrex.toml");
        assert!(broken.unwrap_err().place.starts_with("ferrex.toml, line 1"));
    }

    #[test]
    fn a_change_leaves_everything_else_as_it_was() {
        let file = "\
# mine
[scanning.watch]
every = \"2m\" # the share is slow
mode = \"timer\"
";
        let (every, mode) = (WATCH_EVERY.setting(), WATCH_MODE.setting());
        let changed = rewrite(file, &[(every, text("5m"))]).unwrap();
        assert_eq!(changed, file.replace("2m", "5m"));

        let less = rewrite(file, &[(mode, None)]).unwrap();
        assert_eq!(less, file.replace("mode = \"timer\"\n", ""));
        let none = rewrite(&less, &[(every, None)]).unwrap();
        assert!(!none.contains("scanning"), "{none}");
    }

    #[test]
    fn a_new_file_explains_itself_and_reads_back() {
        let new = rewrite("", &[(WATCH_EVERY.setting(), text("5m"))]).unwrap();
        assert!(new.starts_with("# The settings of this Ferrex server."));
        assert!(new.contains("[scanning.watch]\nevery = \"5m\"\n"), "{new}");
        let reading = read(&new, "ferrex.toml").unwrap();
        assert!(reading.problems.is_empty());
        assert_eq!(reading.layer.get(WATCH_EVERY.name()), text("5m").as_ref());
        let own = write_all("# Mine.\n", &reading.layer);
        assert_eq!(own, "# Mine.\n\n[scanning.watch]\nevery = \"5m\"\n");
        // Dotted keys and inline tables are other ways to write the same.
        for file in [
            "scanning.watch.every = \"2m\"",
            "scanning = { watch = { every = \"2m\" } }",
        ] {
            let changed =
                rewrite(file, &[(WATCH_EVERY.setting(), text("5m"))]).unwrap();
            assert_eq!(changed.trim(), file.replace("2m", "5m"));
        }
    }

    #[test]
    fn a_lock_covers_one_setting_or_a_whole_group() {
        let file =
            "locked = [\"scanning.watch\", \"metadata.language\", \"x\"]";
        let reading = read(file, "declared.toml").unwrap();
        assert!(reading.locked.contains(WATCH_EVERY.name()));
        assert!(reading.locked.contains("metadata.language"));
        assert!(!reading.locked.contains("metadata.region"));
        assert_eq!(reading.problems.len(), 1, "{:?}", reading.problems);
    }
}
