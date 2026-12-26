//! What `connections.toml` says, and how it is written.
//!
//! People may edit the file. Every entry in it stands for itself: one that
//! cannot be used is reported and stays as it was, and the others go on.

use super::{keys::Key, notify::Target, programs::Program};
use ferrex_core::domain::server_changes;
use ferrex_settings::Problem;
use serde::{
    Serialize,
    de::{DeserializeOwned, IntoDeserializer},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use toml_edit::{
    Document, DocumentMut, Item, Table, TableLike, TomlError, Value, de, ser,
};

/// Stands at the top of a new file.
const HEADER: &str = "\
# The programs that work with this Ferrex server.
#
# The console writes this file, and you may edit it as well. Ferrex notices
# and checks every change. An entry it cannot use is reported in the console
# and stays as it was. An entry you remove is gone at once.
";

/// Entries of one kind. Each has a table of its own, and the last part of
/// the table's name is its id, as in `[keys.homepage-k3f9]`.
pub type Entries<T> = BTreeMap<String, T>;

/// Everything in the file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contents {
    /// Keys that other programs use here.
    pub keys: Entries<Key>,
    /// Places that messages go to.
    pub targets: Entries<Target>,
    /// Programs that put titles into the library.
    pub programs: Entries<Program>,
}

/// The groups of tables that the file may have.
const GROUPS: [&str; 3] = [Key::GROUP, Target::GROUP, Program::GROUP];

/// Something that has a table in the file.
pub(super) trait Entry:
    Clone + PartialEq + Serialize + DeserializeOwned
{
    /// The first part of the table's name.
    const GROUP: &'static str;
    /// What the record of changes says when one comes, changes and goes.
    const ACTIONS: [&'static str; 3] = [
        "connection.create",
        "connection.update",
        "connection.delete",
    ];

    /// Why it is of no use, although it can be read.
    fn check(&self) -> Result<(), String>;

    /// What to call it in a sentence.
    fn called(&self) -> String;

    /// What it is for the record of changes.
    fn target(&self, id: &str) -> server_changes::Target;

    /// What the record may say about it.
    fn values(&self) -> serde_json::Value;

    /// What the record must not show, and whether it is another one in
    /// `after`.
    fn secrets_in(&self, after: &Self) -> Vec<(&'static str, bool)>;
}

/// Where in the text something is, if that is known.
type Span = Option<Range<usize>>;

/// Reads the text of the file. What cannot be used keeps the value that it
/// has in `before`.
///
/// Fails when the text as a whole is not TOML.
pub(super) fn read(
    text: &str,
    name: &str,
    before: &Contents,
) -> Result<(Contents, Vec<Problem>), Problem> {
    let mut reader = Reader {
        text,
        name,
        problems: Vec::new(),
    };
    let document = Document::parse(text).map_err(|error| {
        let message = format!("cannot be read: {}", error.message());
        Problem {
            place: reader.place(error.span()),
            message,
        }
    })?;
    let root = document.as_table();
    for (group, item) in root.iter() {
        if !GROUPS.contains(&group) {
            let span = item.span().or_else(|| root.key(group)?.span());
            let known = GROUPS.join("`, `");
            let why = format!("`{group}` is not known here, only `{known}`");
            reader.tell(span, why);
        }
    }
    let stray = strays(root);
    let contents = Contents {
        keys: reader.group(root, &before.keys, &stray),
        targets: reader.group(root, &before.targets, &stray),
        programs: reader.group(root, &before.programs, &stray),
    };
    Ok((contents, reader.problems))
}

/// The ids of entries that may have lost their group, because its name has a
/// typo or is missing. Nobody removed those.
fn strays(root: &Table) -> BTreeSet<&str> {
    let mut all = BTreeSet::new();
    let unknown = root.iter().filter(|(name, _)| !GROUPS.contains(name));
    for (name, item) in unknown {
        let below = item.as_table_like().into_iter();
        let below = below.flat_map(|table| table.iter());
        all.insert(name);
        all.extend(below.map(|(id, _)| id));
    }
    all
}

struct Reader<'a> {
    text: &'a str,
    name: &'a str,
    problems: Vec<Problem>,
}

impl Reader<'_> {
    fn group<T: Entry>(
        &mut self,
        root: &Table,
        before: &Entries<T>,
        stray: &BTreeSet<&str>,
    ) -> Entries<T> {
        let kept = before.iter().filter(|(id, _)| stray.contains(id.as_str()));
        let mut entries: Entries<T> =
            kept.map(|(id, one)| (id.clone(), one.clone())).collect();
        let Some(item) = root.get(T::GROUP) else {
            return entries;
        };
        let Some(group) = item.as_table_like() else {
            let why = format!("`{}` has to be a group of tables", T::GROUP);
            self.tell(item.span(), why);
            return before.clone();
        };
        for (id, item) in group.iter() {
            match entry::<T>(item) {
                Ok(entry) => {
                    entries.insert(id.to_owned(), entry);
                }
                Err((span, why)) => {
                    let span = span
                        .or_else(|| item.span())
                        .or_else(|| group.key(id)?.span());
                    self.tell(span, format!("`{}.{id}`: {why}", T::GROUP));
                    if let Some(kept) = before.get(id) {
                        entries.insert(id.to_owned(), kept.clone());
                    }
                }
            }
        }
        entries
    }

    fn tell(&mut self, span: Span, message: String) {
        let place = self.place(span);
        self.problems.push(Problem { place, message });
    }

    /// `connections.toml, line 7`.
    fn place(&self, span: Span) -> String {
        let Some(before) = span.and_then(|at| self.text.get(..at.start)) else {
            return self.name.to_owned();
        };
        let line = before.matches('\n').count() + 1;
        format!("{}, line {line}", self.name)
    }
}

fn entry<T: Entry>(item: &Item) -> Result<T, (Span, String)> {
    let value = item.clone().into_value();
    let value = value.map_err(|_| (None, "it is empty".to_owned()))?;
    let entry: T =
        read_as(value).map_err(|error| (error.span(), explain(&error)))?;
    entry.check().map_err(|why| (None, why))?;
    Ok(entry)
}

/// What is wrong with an entry, without repeating any value. It can be a
/// password, and this goes into the log and to all who hear of trouble.
fn explain(error: &de::Error) -> String {
    let message = error.message();
    // What the entries check themselves begins with the name of the field.
    if message.starts_with('`') || message.starts_with("missing field") {
        return message.to_owned();
    }
    // The field is in the last line of the error, and nowhere else.
    let whole = error.to_string();
    let field = whole.trim_end().rsplit_once("\nin `");
    let field = field.map_or("it".into(), |(_, field)| format!("`{field}"));
    let expected = message.rsplit("expected ").next().unwrap_or_default();
    let known = [
        ("string", "has to be text in quotes"),
        ("sequence", "has to be a list in square brackets"),
        ("struct", "has to be a table"),
        ("map", "has to be a table"),
    ];
    let mut known = known.into_iter();
    let wrong = known.find(|(kind, _)| expected.contains(kind));
    let wrong = wrong.map_or("cannot be read", |(_, wrong)| wrong);
    format!("{field} {wrong}")
}

fn read_as<T: DeserializeOwned>(value: Value) -> Result<T, de::Error> {
    T::deserialize(value.into_deserializer())
}

/// Writes what differs between two contents into the text of the file.
/// Comments, order and everything else that people wrote stay as they are.
///
/// What somebody edited does not count while its entry has a mistake. If the
/// server changes such an entry `by_itself`, it leaves that alone.
pub(super) fn rewrite(
    text: &str,
    name: &str,
    from: &Contents,
    to: &Contents,
    by_itself: bool,
) -> Result<String, Problem> {
    let blank = text.trim().is_empty();
    let mut document: DocumentMut =
        text.parse().map_err(|error: TomlError| {
            let reader = Reader {
                text,
                name,
                problems: Vec::new(),
            };
            let message = format!("cannot be read: {}", error.message());
            Problem {
                place: reader.place(error.span()),
                message,
            }
        })?;
    write_all(document.as_table_mut(), from, to, by_itself);
    let text = document.to_string();
    Ok(if blank && !text.trim().is_empty() {
        format!("{HEADER}\n{}", text.trim_start())
    } else {
        text
    })
}

/// Everything that is in use, as the server writes it down for itself.
pub(super) fn in_use(all: &Contents) -> String {
    let mut document = DocumentMut::new();
    write_all(document.as_table_mut(), &Contents::default(), all, false);
    format!(
        "# The server keeps this for itself. Edit connections.toml.\n\
         {document}"
    )
}

fn write_all(
    root: &mut Table,
    from: &Contents,
    to: &Contents,
    by_itself: bool,
) {
    write(root, &from.keys, &to.keys, by_itself);
    write(root, &from.targets, &to.targets, by_itself);
    write(root, &from.programs, &to.programs, by_itself);
}

fn write<T: Entry>(
    root: &mut Table,
    from: &Entries<T>,
    to: &Entries<T>,
    by_itself: bool,
) {
    let changed = |id: &str| from.get(id) != to.get(id);
    if !from.keys().chain(to.keys()).any(|id| changed(id)) {
        return;
    }
    // With a mistake in the group itself, the text has none of its entries,
    // except for those that stand somewhere else because of a typo.
    let none = !root.get(T::GROUP).is_some_and(Item::is_table_like);
    if none && by_itself {
        return;
    }
    let stray = strays(root);
    let missing = |id: &str| none && !stray.contains(id);
    let new = to.iter().filter(|(id, _)| missing(id) || changed(id));
    let new: Vec<_> = new.collect();
    if !by_itself {
        // They would come back as soon as somebody corrects the typo.
        remove_strays(root, changed);
    }
    if none {
        let mut group = Table::new();
        // It only has tables, so its own heading would say nothing.
        group.set_implicit(true);
        root.insert(T::GROUP, Item::Table(group));
    }
    let group = root.get_mut(T::GROUP).and_then(Item::as_table_like_mut);
    let group = group.expect("it was just made one");
    for id in from.keys().filter(|id| !to.contains_key(*id)) {
        group.remove(id);
    }
    let mistaken = |item: &Item| entry::<T>(item).is_err();
    for (id, one) in new {
        let (was, new) = (from.get(id).map(table), table(one));
        let spare = by_itself && group.get(id).is_some_and(mistaken);
        match group.get_mut(id).and_then(Item::as_table_like_mut) {
            Some(old) => update(old, was.as_ref(), &new, spare),
            None if by_itself => {}
            None => {
                group.insert(id, Item::Table(new));
            }
        }
    }
    if group.is_empty() {
        root.remove(T::GROUP);
    }
}

/// Removes entries that have lost their group, if they are among the `old`.
fn remove_strays(root: &mut Table, old: impl Fn(&str) -> bool) {
    root.retain(|name, item| {
        if GROUPS.contains(&name) {
            return true;
        }
        if old(name) {
            return false;
        }
        let Some(table) = item.as_table_like_mut() else {
            return true;
        };
        let ids = table.iter().map(|(id, _)| id.to_owned());
        let ids: Vec<_> = ids.filter(|id| old(id)).collect();
        for id in &ids {
            table.remove(id);
        }
        ids.is_empty() || !table.is_empty()
    });
}

fn table<T: Entry>(entry: &T) -> Table {
    let document = ser::to_document(entry);
    document
        .expect("an entry is a table of simple values")
        .into_table()
}

/// Changes only what is different, and leaves notes beside it alone. With
/// `spare`, what somebody edited stays as well.
fn update(
    old: &mut dyn TableLike,
    was: Option<&Table>,
    new: &Table,
    spare: bool,
) {
    let known = |name: &str| was?.get(name).and_then(plain);
    let stays = |item: Option<&Item>, name: &str| {
        spare && item.and_then(plain) != known(name)
    };
    let gone = was.into_iter().flat_map(Table::iter);
    for (name, _) in gone.filter(|(name, _)| !new.contains_key(name)) {
        if !stays(old.get(name), name) {
            old.remove(name);
        }
    }
    for (name, item) in new.iter() {
        let before = old.get(name);
        if before.and_then(plain) == plain(item) || stays(before, name) {
            continue;
        }
        let mut item = item.clone();
        if let (Some(Item::Value(old)), Item::Value(new)) = (before, &mut item)
        {
            *new.decor_mut() = old.decor().clone();
        }
        old.insert(name, item);
    }
}

/// What something says, however it is written.
fn plain(item: &Item) -> Option<serde_json::Value> {
    read_as(item.clone().into_value().ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_console::connections::May;

    const NAME: &str = "connections.toml";
    /// What is right, a mistake in it, and the name that nobody knows then.
    const TYPOS: [(&str, &str, &str); 3] = [
        ("[keys.a]", "[key.a]", "key"),
        ("[keys.", "[key.", "key"),
        ("[keys.a]", "[a]", "a"),
    ];

    fn key(name: &str, may: May) -> Key {
        Key {
            name: name.into(),
            may,
            hash: format!("sha256:{}", "0".repeat(64)),
            made_at: None,
            made_by: None,
        }
    }

    fn contents(keys: &[(&str, Key)]) -> Contents {
        let keys = keys.iter().map(|(id, key)| ((*id).into(), key.clone()));
        Contents {
            keys: keys.collect(),
            ..Contents::default()
        }
    }

    fn read_fine(text: &str) -> Contents {
        let (contents, problems) =
            read(text, NAME, &Contents::default()).unwrap();
        assert_eq!(problems, []);
        contents
    }

    #[test]
    fn a_new_file_explains_itself_and_reads_back() {
        let nothing = Contents::default();
        let some = contents(&[
            ("homepage-k3f9", key("Homepage", May::Look)),
            ("script-7abc", key("My \"script\"", May::Everything)),
        ]);
        let text = rewrite("", NAME, &nothing, &some, false).unwrap();
        assert!(text.starts_with("# The programs that work with"), "{text}");
        assert!(text.contains("\n[keys.homepage-k3f9]\nname = \"Homepage\"\n"));
        assert_eq!(read_fine(&text), some);
        assert_eq!(read_fine(&in_use(&some)), some);
        let empty = rewrite(&text, NAME, &some, &nothing, false).unwrap();
        assert!(!empty.contains("[keys"), "{empty}");
        assert_eq!(read_fine(&empty), nothing);
    }

    #[test]
    fn one_mistake_does_not_spoil_the_others() {
        let before =
            contents(&[("a", key("A", May::Look)), ("b", key("B", May::Look))]);
        let nothing = Contents::default();
        let text = rewrite("", NAME, &nothing, &before, false).unwrap();
        let first = text.replacen("\"look\"", "\"lok\"", 1);
        let text = format!("{first}\n[keys.c]\nname = \"C\"\n\n[radar]\n");
        let (after, problems) = read(&text, NAME, &before).unwrap();
        assert_eq!(after, before, "A stays as it was, and C is of no use");
        let line = |of: &str| {
            let before = &text[..text.find(of).unwrap()];
            format!("{NAME}, line {}", before.matches('\n').count() + 1)
        };
        let places: Vec<_> = problems.iter().map(|p| &*p.place).collect();
        let wrong = [line("[radar]"), line("may = \"lok\""), line("[keys.c]")];
        assert_eq!(places, wrong, "{problems:?}");
        let why = &problems[2].message;
        assert_eq!(why, "`keys.c`: missing field `may`");

        let broken = read("[keys.a\n", NAME, &before).unwrap_err();
        assert!(broken.place.ends_with("line 1"), "{broken:?}");
    }

    #[test]
    fn a_typo_in_the_name_of_a_group_removes_nothing() {
        let before =
            contents(&[("a", key("A", May::Look)), ("b", key("B", May::Look))]);
        let nothing = Contents::default();
        let text = rewrite("", NAME, &nothing, &before, false).unwrap();
        for (right, wrong, name) in TYPOS {
            let text = text.replace(right, wrong);
            let (after, problems) = read(&text, NAME, &before).unwrap();
            assert_eq!(after, before, "{text}");
            let [problem] = &problems[..] else {
                panic!("{problems:?}")
            };
            let why = format!("`{name}` is not known here");
            assert!(problem.message.starts_with(&why), "{problem:?}");
        }
        let (_, b) = text.split_once("[keys.b]").unwrap();
        let without = format!("[keys.b]{b}\n[radar.c]\n");
        let (after, _) = read(&without, NAME, &before).unwrap();
        assert!(!after.keys.contains_key("a"), "somebody removed it");
    }

    #[test]
    fn a_corrected_typo_brings_back_nothing_that_is_gone() {
        let before =
            contents(&[("a", key("A", May::Look)), ("b", key("B", May::Look))]);
        let nothing = Contents::default();
        let text = rewrite("", NAME, &nothing, &before, false).unwrap();
        let (mut changed, mut removed) = (before.clone(), before.clone());
        changed.keys.get_mut("a").unwrap().may = May::Scan;
        removed.keys.remove("a");
        for (right, wrong, _) in TYPOS {
            let text = text.replace(right, wrong);
            for after in [&changed, &removed] {
                let write = |by_itself: bool| {
                    rewrite(&text, NAME, &before, after, by_itself).unwrap()
                };
                assert_eq!(write(true), text);
                let corrected = write(false).replace("[key.", "[keys.");
                assert_eq!(&read_fine(&corrected), after, "{corrected}");
            }
        }
    }

    #[test]
    fn no_value_is_repeated_when_it_is_wrong() {
        let why = |wrong: &str| {
            let text = format!("[keys.a]\nmay = \"look\"\n{wrong}\n");
            let (_, problems) =
                read(&text, NAME, &Contents::default()).unwrap();
            let [problem] = &problems[..] else {
                panic!("{problems:?}")
            };
            assert_eq!(problem.place, format!("{NAME}, line 3"));
            problem.message.clone()
        };
        for (wrong, what) in [
            ("name = 48213377", "`name` has to be text in quotes"),
            ("hash = 48213377.5", "`hash` has to be text in quotes"),
            (
                "made_by = \"anna@example.org\"",
                "`made_by` has to be a table",
            ),
            (
                "made_by = { name = 48213377 }",
                "`made_by.name` has to be text in quotes",
            ),
            ("made_at = \"48213377\"", "`made_at` cannot be read"),
        ] {
            assert_eq!(why(wrong), format!("`keys.a`: {what}"));
        }
    }

    #[test]
    fn a_change_leaves_everything_else_as_it_was() {
        let text = format!(
            "# mine\n\
             [keys.b] # the kitchen\n\
             may = \"look\" # no more than that\n\
             name = 'B'\n\
             note = \"ask Ben\"\n\
             hash = \"sha256:{0}\"\n\
             \n\
             [keys.a]\n\
             name = \"A\"\n\
             may = \"scan\"\n\
             hash = \"sha256:{0}\"\n",
            "0".repeat(64)
        );
        let before = read_fine(&text);
        let mut after = before.clone();
        after.keys.get_mut("b").unwrap().may = May::Scan;
        let changed = rewrite(&text, NAME, &before, &after, false).unwrap();
        assert_eq!(changed, text.replacen("\"look\"", "\"scan\"", 1));

        let (kept, _) = changed.split_once("\n[keys.a]").unwrap();
        after.keys.insert("c".into(), key("C", May::Look));
        after.keys.remove("a");
        let other = rewrite(&text, NAME, &before, &after, false).unwrap();
        assert!(other.starts_with(kept), "{other}");
        assert_eq!(read_fine(&other), after);
    }

    #[test]
    fn only_people_write_over_an_edit_with_a_mistake() {
        let before =
            contents(&[("a", key("A", May::Look)), ("b", key("B", May::Look))]);
        let nothing = Contents::default();
        let text = rewrite("", NAME, &nothing, &before, false).unwrap();
        let [old, new] = ["0", "1"].map(|digit| digit.repeat(64));
        let mut after = before.clone();
        after.keys.get_mut("a").unwrap().hash = format!("sha256:{new}");
        let write = |edited: &str, by_itself: bool| {
            let (known, _) = read(edited, NAME, &before).unwrap();
            assert_eq!(known, before, "nothing of it counts yet");
            rewrite(edited, NAME, &before, &after, by_itself).unwrap()
        };
        // The new name is no mistake, but there is one beside it.
        let renamed = text.replace("\"A\"", "\"C\"");
        let renamed = renamed.replacen("\"look\"", "\"lok\"", 1);
        assert_eq!(write(&renamed, true), renamed.replacen(&old, &new, 1));
        // These have nothing that the server could add to.
        let (_, b) = text.split_once("[keys.b]").unwrap();
        let (entry, group) =
            (format!("[keys]\na = 1\n\n[keys.b]{b}"), "keys = 1\n");
        for edited in [&*entry, group] {
            assert_eq!(write(edited, true), edited);
        }
        for edited in [&*renamed, &*entry, group] {
            assert_eq!(read_fine(&write(edited, false)), after);
        }
    }
}
