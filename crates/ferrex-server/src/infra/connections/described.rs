//! What became of connections, for the record of changes.

use super::{
    FILE,
    file::{Contents, Entries, Entry},
};
use ferrex_core::domain::server_changes::{Change, Target};
use serde_json::json;
use std::collections::BTreeSet;

/// Something new, with what it is.
pub(super) fn added<T: Entry>(id: &str, new: &T, words: String) -> Change {
    let [came, ..] = T::ACTIONS;
    Change::new(came, new.target(id), words).after(new.values())
}

/// What is different now, if anything is. `words` get the names of that.
pub(super) fn changed<T: Entry>(
    id: &str,
    before: &T,
    after: &T,
    words: impl FnOnce(&str) -> String,
) -> Option<Change> {
    let [_, changed, _] = T::ACTIONS;
    let (mut was, mut is) = (before.values(), after.values());
    let secrets = before.secrets_in(after).into_iter();
    for (name, _) in secrets.filter(|(_, is_new)| *is_new) {
        was[name] = false.into();
        is[name] = true.into();
    }
    Change::edit(changed, after.target(id), was, is, words)
}

/// What somebody wrote into the file by hand, one change for each entry.
pub(super) fn by_hand(before: &Contents, after: &Contents) -> Vec<Change> {
    let mut all = edits(&before.keys, &after.keys);
    all.extend(edits(&before.targets, &after.targets));
    all.extend(edits(&before.programs, &after.programs));
    all
}

fn edits<T: Entry>(before: &Entries<T>, after: &Entries<T>) -> Vec<Change> {
    let ids: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    let edits = ids.into_iter().filter_map(|id| {
        let said = |did: &str, one: &T| {
            format!("Edited {FILE}: {did} {}", one.called())
        };
        match (before.get(id), after.get(id)) {
            (None, Some(new)) => Some(added(id, new, said("added", new))),
            (Some(old), None) => {
                let [.., went] = T::ACTIONS;
                let words = said("removed", old);
                let gone = Change::new(went, old.target(id), words);
                Some(gone.before(old.values()))
            }
            (Some(old), Some(new)) => changed(id, old, new, |what| {
                format!("{} ({what})", said("changed", new))
            }),
            (None, None) => None,
        }
    });
    edits.collect()
}

/// Keys that came with a backup and that the server did not have. Somebody
/// may have revoked them since it was made.
pub fn restored_keys(
    before: &Contents,
    after: &Contents,
    backup: &str,
) -> Option<Change> {
    let had: BTreeSet<_> = before.keys.values().map(|key| &key.hash).collect();
    let came = after.keys.values().filter(|key| !had.contains(&key.hash));
    let names: Vec<_> = came.map(|key| &*key.name).collect();
    if names.is_empty() {
        return None;
    }
    let words = format!(
        "Restored keys that the server did not have: {}. Revoke those that \
         nobody should use",
        names.join(", ")
    );
    let backup = Target::backup(backup);
    let change = Change::new("connection.restore_keys", backup, words);
    Some(change.after(json!({ "keys": names })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::connections::{
        keys::{self, Key},
        notify::Target,
        programs::Program,
    };
    use ferrex_console::connections::{By, May, Wish};

    #[test]
    fn what_opens_something_never_gets_on_record() {
        let contents = |secret: &str, host: &str| {
            let key = Key {
                name: "Homepage".into(),
                may: May::Look,
                hash: keys::hash(secret),
                made_at: None,
                made_by: None,
            };
            let phone = Target {
                name: "Phone".into(),
                by: By::Webhook,
                address: format!("https://{host}/hooks/{secret}"),
                user: "anna@example.org".into(),
                password: secret.into(),
                from: String::new(),
                to: Vec::new(),
                wants: [Wish::Needs].into(),
            };
            let finder = Program {
                name: "Film finder".into(),
                address: format!("http://{host}:8080"),
                key: secret.into(),
                reach: String::new(),
                hash: keys::hash(secret),
                folders: [("/movies".into(), format!("/{secret}"))].into(),
            };
            let script = Program {
                name: "Script".into(),
                address: String::new(),
                key: String::new(),
                ..finder.clone()
            };
            Contents {
                keys: [("a".into(), key)].into(),
                targets: [("b".into(), phone)].into(),
                programs: [("c".into(), finder), ("d".into(), script)].into(),
            }
        };
        let (old, new) = ("0123456789abcdef0", "fedcba98765432100");
        let (one, other) = (contents(old, "nas"), contents(new, "nas"));
        let nothing = Contents::default();
        let mut all = by_hand(&nothing, &one);
        all.extend(by_hand(&one, &other));
        all.extend(by_hand(&other, &nothing));
        assert_eq!((all.len(), by_hand(&one, &one)), (12, vec![]));
        // The same entry has another key in the backup.
        let back = |before| restored_keys(before, &other, "a.tar");
        assert_eq!(back(&other), None);
        all.extend([back(&nothing), back(&one)].map(Option::unwrap));
        let said = format!("{all:?}");
        for secret in [old, new, "anna@", &*keys::hash(old), "/movies"] {
            assert!(!said.contains(secret), "{secret}: {said}");
        }
        for words in [
            "Edited connections.toml: added the key Homepage",
            "changed the key Homepage (new key)",
            "changed Phone (new address, new sign in)",
            "changed Film finder (new folders, new key)",
            "changed Script (new folders, new key)",
            "removed Film finder",
            "that the server did not have: Homepage. Revoke",
        ] {
            assert!(said.contains(words), "{words}: {said}");
        }
        let elsewhere = by_hand(&one, &contents(old, "attic"));
        let said = format!("{elsewhere:?}");
        assert!(said.contains("changed Phone (address)"), "{said}");
        assert!(said.contains("https://attic/[hidden]"), "{said}");

        // Whoever knows a topic reads along, also if it is a common word.
        let topic = |topic: &str| {
            let mut all = contents(old, "nas");
            let phone = all.targets.get_mut("b").unwrap();
            phone.by = By::Ntfy;
            phone.address = format!("https://ntfy.sh/{topic}");
            all
        };
        let other = by_hand(&topic("films"), &topic("our-films"));
        let said = format!("{other:?}");
        assert!(said.contains("changed Phone (new address)"), "{said}");
        assert!(!said.contains("films"), "{said}");
    }
}
