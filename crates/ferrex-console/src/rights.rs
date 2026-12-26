//! What people may do: every right there is, who has which of them in the end,
//! and why.

use crate::{
    capital,
    people::{Account, People, Role},
};
use serde::{Deserialize, Serialize};

/// Something that a role or a single person can be allowed to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Right {
    /// Its name, which stays the same, such as `libraries:scan`.
    pub name: String,
    /// What to call it.
    pub title: String,
    /// What it allows, in a sentence.
    pub help: String,
    /// What it has to do with. Those that belong together follow each other.
    pub group: String,
}

/// A right that somebody has or lacks, whatever their roles say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exception {
    /// The name of the right.
    pub right: String,
    /// Whether they have it.
    pub allowed: bool,
    /// Why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Who decided it. The server finds that out itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// What can be decided about a right of one person.
pub const CHOICES: [(Option<bool>, &str); 3] = [
    (None, "As the role says"),
    (Some(true), "Allow"),
    (Some(false), "Deny"),
];

const WATCHING: &str = "Watching and sharing";
const PEOPLE: &str = "People";
const LIBRARIES: &str = "Libraries";
const SERVER: &str = "Server";

const RIGHTS: [(&str, &str, &str, &str); 18] = [
    (
        WATCHING,
        "media:stream",
        "Play films and series",
        "Play everything in the libraries they see.",
    ),
    (
        WATCHING,
        "sync:create",
        "Host watch parties",
        "Invite others to watch the same thing at the same time.",
    ),
    (
        WATCHING,
        "sync:join",
        "Join watch parties",
        "Watch along when somebody else invites them.",
    ),
    (
        WATCHING,
        "users:share_with",
        "Share with specific users",
        "See the names of the others, and choose who may open their \
         collections and channels.",
    ),
    (
        PEOPLE,
        "users:read",
        "See accounts",
        "See everybody with an account, their devices and their rights.",
    ),
    (
        PEOPLE,
        "users:create",
        "Add accounts",
        "Add accounts for people who watch.",
    ),
    (
        PEOPLE,
        "users:update",
        "Change accounts",
        "Change names, switch accounts off and sign people out.",
    ),
    (
        PEOPLE,
        "users:delete",
        "Delete accounts",
        "Delete accounts with everything that belongs to them.",
    ),
    (
        PEOPLE,
        "users:manage_roles",
        "Choose roles and rights",
        "Choose what others may do and see, but never more than they may \
         themselves.",
    ),
    (
        LIBRARIES,
        "libraries:create",
        "Add libraries",
        "Add libraries from folders of the server.",
    ),
    (
        LIBRARIES,
        "libraries:update",
        "Change libraries",
        "Change names, folders and regular scans, and choose the right title \
         for a file.",
    ),
    (
        LIBRARIES,
        "libraries:delete",
        "Delete libraries",
        "Delete libraries, or have them scanned from the start.",
    ),
    (
        LIBRARIES,
        "libraries:scan",
        "Scan libraries",
        "Start, pause and stop scans, and see how they go.",
    ),
    (
        SERVER,
        "server:read_settings",
        "See settings and activity",
        "See the settings, how the server is, and who watches what.",
    ),
    (
        SERVER,
        "server:update_settings",
        "Change settings",
        "Change every setting of the server.",
    ),
    (
        SERVER,
        "server:manage_tasks",
        "Run jobs",
        "See jobs and backups and start them, test the hardware, and stop \
         what somebody watches.",
    ),
    (
        SERVER,
        "server:read_logs",
        "Read the log",
        "Read the log, and who changed what.",
    ),
    (
        SERVER,
        "server:reset_database",
        "Erase the server",
        "Erase accounts, libraries and all that is known about films.",
    ),
];

/// Every right there is, in the order in which people read them. The server
/// sends them along, so that an older console knows the newer ones too.
pub fn all() -> Vec<Right> {
    let rights = RIGHTS.iter().map(|(group, name, title, help)| Right {
        name: (*name).into(),
        title: (*title).into(),
        help: (*help).into(),
        group: (*group).into(),
    });
    rights.collect()
}

/// What to call the right with this name.
pub fn title(name: &str) -> Option<&'static str> {
    let right = RIGHTS.iter().find(|(_, one, ..)| *one == name);
    right.map(|(_, _, title, _)| *title)
}

/// A right as somebody has it, or lacks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held<'a> {
    /// The right.
    pub right: &'a Right,
    /// Whether they may do it in the end.
    pub allowed: bool,
    /// Why, as in `From the role Viewer`.
    pub why: String,
    /// What was decided for them alone.
    pub exception: Option<&'a Exception>,
}

impl Held<'_> {
    /// Which of the [`CHOICES`] was made.
    pub fn choice(&self) -> Option<bool> {
        self.exception.map(|one| one.allowed)
    }
}

/// All rights as somebody has them, or lacks them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rights<'a> {
    /// What there is to say about all of them, if none was decided for this
    /// person alone.
    pub said: Option<String>,
    /// Those that were.
    pub own: Vec<Held<'a>>,
    /// All others, by what they have to do with.
    pub others: Vec<(&'a str, Vec<Held<'a>>)>,
}

impl<'a> Rights<'a> {
    /// `on_top` picks the ones to show first.
    pub(crate) fn of(
        rights: &'a [Right],
        roles: &[&Role],
        exceptions: &'a [Exception],
        on_top: impl Fn(&str) -> bool,
    ) -> Self {
        // An older server does not tell.
        if rights.is_empty() {
            return Self::default();
        }
        if roles.iter().any(|role| role.is_admin()) {
            let said = Some("An administrator may do everything.".into());
            return Self {
                said,
                ..Self::default()
            };
        }
        let mut own = Vec::new();
        let mut others: Vec<(&str, Vec<_>)> = Vec::new();
        for right in rights {
            let mut exceptions = exceptions.iter();
            let exception = exceptions.find(|one| one.right == right.name);
            let (allowed, why) = decide(right, roles, exception);
            let held = Held {
                right,
                allowed,
                why,
                exception,
            };
            if on_top(&right.name) {
                own.push(held);
                continue;
            }
            match others.last_mut() {
                Some((group, some)) if *group == right.group => some.push(held),
                _ => others.push((&right.group, vec![held])),
            }
        }
        let said = own.is_empty().then(|| match roles {
            [] => "Nothing, as long as they have no role.".into(),
            [role] => format!("What the role {} allows.", role.title()),
            _ => "What their roles allow.".into(),
        });
        Self { said, own, others }
    }

    /// The word on the button that shows the others, or puts them away again.
    pub fn more(&self, open: bool) -> Option<&'static str> {
        let word = if open { "Fewer rights" } else { "All rights" };
        (!self.others.is_empty()).then_some(word)
    }
}

/// Whether somebody may do something, and why. The server decides the same
/// way: a decision for one person comes before their roles, and one role that
/// allows something is enough.
fn decide(
    right: &Right,
    roles: &[&Role],
    exception: Option<&Exception>,
) -> (bool, String) {
    if let Some(one) = exception {
        return (one.allowed, one.why());
    }
    let named = |roles: &[&Role]| {
        let names: Vec<_> = roles.iter().map(|role| role.title()).collect();
        let word = if names.len() == 1 { "role" } else { "roles" };
        format!("the {word} {}", names.join(", "))
    };
    let mut giving = roles.to_vec();
    giving.retain(|role| role.rights.contains(&right.name));
    if !giving.is_empty() {
        return (true, format!("From {}", named(&giving)));
    }
    match roles {
        [] => (false, "No role allows it".into()),
        roles => (false, format!("Not in {}", named(roles))),
    }
}

impl Exception {
    /// `Allowed by Anna: helps with the scans`.
    fn why(&self) -> String {
        let word = if self.allowed { "Allowed" } else { "Denied" };
        let why = match &self.by {
            Some(by) => format!("{word} by {by}"),
            None => word.into(),
        };
        match &self.reason {
            Some(reason) => format!("{why}: {reason}"),
            None => why,
        }
    }
}

/// Whether both decide the same, in any order. Who did it does not matter.
pub fn same(one: &[Exception], other: &[Exception]) -> bool {
    let has = |all: &[Exception], this: &Exception| {
        all.iter().any(|one| {
            (&one.right, one.allowed, &one.reason)
                == (&this.right, this.allowed, &this.reason)
        })
    };
    one.iter().all(|this| has(other, this))
        && other.iter().all(|this| has(one, this))
}

impl Account {
    /// What they may do in the end, and why.
    pub fn rights<'a>(&'a self, all: &'a People) -> Rights<'a> {
        let roles = all.roles.iter();
        let roles: Vec<_> =
            roles.filter(|role| self.roles.contains(&role.id)).collect();
        let decided =
            |name: &str| self.exceptions.iter().any(|one| one.right == name);
        Rights::of(&all.rights, &roles, &self.exceptions, decided)
    }
}

impl People {
    /// What somebody gets with a role, for whoever chooses it. An older
    /// server does not tell.
    pub fn explained(&self, role: &Role) -> Option<String> {
        if self.rights.is_empty() {
            return None;
        }
        if role.is_admin() {
            let all = "May do everything, whatever else is chosen here.";
            return Some(all.into());
        }
        let given = self.rights.iter();
        let given = given.filter(|right| role.rights.contains(&right.name));
        let titles: Vec<_> = given.map(|right| lower(&right.title)).collect();
        if titles.is_empty() {
            return Some("Allows nothing by itself.".into());
        }
        Some(format!("{}.", capital(&titles.join(", "))))
    }
}

/// The same text without a capital letter in front.
fn lower(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters
        .next()
        .map(|letter| letter.to_lowercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn role(id: u128, name: &str, rights: &[&str]) -> Role {
        Role {
            id: Uuid::from_u128(id),
            name: name.into(),
            help: None,
            rights: rights.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn household() -> People {
        let watch = ["media:stream", "sync:join"];
        People {
            roles: vec![
                role(1, "admin", &[]),
                role(2, "user", &watch),
                role(3, "scan_helper", &["libraries:scan", "sync:join"]),
            ],
            rights: all(),
            ..People::default()
        }
    }

    fn exception(right: &str, allowed: bool) -> Exception {
        let right = right.into();
        Exception {
            right,
            allowed,
            reason: None,
            by: None,
        }
    }

    /// Why somebody with these roles may do something, or not.
    fn why(
        roles: &[u128],
        exceptions: &[Exception],
        right: &str,
    ) -> (bool, String) {
        let all = household();
        let roles: Vec<_> = roles
            .iter()
            .map(|id| all.roles.iter().find(|one| one.id.as_u128() == *id))
            .map(Option::unwrap)
            .collect();
        let rights = Rights::of(&all.rights, &roles, exceptions, |_| true);
        let held = rights.own.iter().find(|one| one.right.name == right);
        held.map(|held| (held.allowed, held.why.clone())).unwrap()
    }

    #[test]
    fn a_decision_for_one_person_comes_before_their_roles() {
        let said = |allowed, words: &str| (allowed, words.to_owned());
        let play = "media:stream";
        assert_eq!(why(&[2], &[], play), said(true, "From the role Viewer"));
        assert_eq!(
            why(&[3], &[], play),
            said(false, "Not in the role Scan helper")
        );
        assert_eq!(why(&[], &[], play), said(false, "No role allows it"));
        let both = why(&[2, 3], &[], "sync:join");
        assert_eq!(both, said(true, "From the roles Viewer, Scan helper"));
        let neither = why(&[2, 3], &[], "users:read");
        assert_eq!(
            neither,
            said(false, "Not in the roles Viewer, Scan helper")
        );

        let denied = [Exception {
            by: Some("Anna".into()),
            reason: Some("bed time".into()),
            ..exception(play, false)
        }];
        let words = "Denied by Anna: bed time";
        assert_eq!(why(&[2], &denied, play), said(false, words));
        assert!(why(&[2], &denied, "sync:join").0, "only that one");
        let allowed = [exception("users:read", true)];
        assert_eq!(why(&[2], &allowed, "users:read"), said(true, "Allowed"));
        // One of an account that is gone still says why.
        let reason = Some("helps with the scans".into());
        let allowed = [Exception {
            reason,
            ..exception(play, true)
        }];
        let words = "Allowed: helps with the scans";
        assert_eq!(why(&[], &allowed, play), said(true, words));
    }

    #[test]
    fn what_was_decided_for_somebody_stands_before_the_rest() {
        let all = household();
        let ben = Account {
            id: Uuid::from_u128(9),
            username: "ben".into(),
            name: "Ben".into(),
            active: true,
            you: false,
            created_at: String::new(),
            seen_at: None,
            roles: vec![Uuid::from_u128(2)],
            libraries: None,
            devices: Vec::new(),
            unlisted: 0,
            exceptions: vec![exception("libraries:scan", true)],
        };
        let rights = ben.rights(&all);
        let names = |some: &[Held<'_>]| {
            let names = some.iter().map(|one| one.right.name.clone());
            names.collect::<Vec<_>>()
        };
        assert_eq!(names(&rights.own), ["libraries:scan"]);
        assert_eq!(rights.said, None);
        let groups: Vec<_> =
            rights.others.iter().map(|(group, _)| *group).collect();
        assert_eq!(groups, [WATCHING, PEOPLE, LIBRARIES, SERVER]);
        let count: usize =
            rights.others.iter().map(|(_, some)| some.len()).sum();
        assert_eq!(count, 17, "none is shown twice");

        let usual = Account {
            exceptions: Vec::new(),
            ..ben.clone()
        };
        let said = usual.rights(&all).said;
        assert_eq!(said.as_deref(), Some("What the role Viewer allows."));
        // The server asks an administrator for nothing, not even for a right
        // that was denied.
        let boss = Account {
            roles: vec![Uuid::from_u128(1)],
            ..ben.clone()
        };
        let rights = boss.rights(&all);
        assert_eq!(rights.own.len() + rights.others.len(), 0);
        assert!(rights.said.unwrap().contains("everything"));
        let older = People {
            rights: Vec::new(),
            ..household()
        };
        assert_eq!(ben.rights(&older), Rights::default());
    }

    #[test]
    fn a_role_is_explained_by_what_it_allows() {
        let all = household();
        let words = |role: &Role| all.explained(role).unwrap();
        assert!(words(&all.roles[0]).starts_with("May do everything"));
        let viewer = "Play films and series, join watch parties.";
        assert_eq!(words(&all.roles[1]), viewer);
        let nothing = role(4, "nothing", &["gone:by"]);
        assert_eq!(words(&nothing), "Allows nothing by itself.");
        let older = People {
            rights: Vec::new(),
            ..household()
        };
        assert_eq!(older.explained(&nothing), None);
    }

    #[test]
    fn who_decided_something_does_not_make_it_another_decision() {
        let [scan, read] = ["libraries:scan", "users:read"]
            .map(|right| exception(right, true));
        let by = Some("Anna".into());
        let anna = Exception { by, ..scan.clone() };
        assert!(same(&[scan.clone(), read.clone()], &[read.clone(), anna]));
        assert!(!same(&[scan.clone(), read.clone()], &[read]));
        assert!(!same(
            &[scan.clone()],
            &[exception("libraries:scan", false)]
        ));
        let reason = Some("a reason".into());
        assert!(!same(&[scan.clone()], &[Exception { reason, ..scan }]));
    }
}
