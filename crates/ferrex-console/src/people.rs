//! Accounts: who may sign in, what they may do and see, and which devices
//! they use.

use crate::{
    Facts, capital,
    clock::{Clock, many},
    meanwhile::{follow, merged},
    rights::{self, Exception, Right, Rights},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, mem};
use uuid::Uuid;

/// Everybody with an account. A POST with a [`Wanted`] adds one.
pub const PEOPLE: &str = "/api/v1/admin/people";
/// One of them. PUT with a [`Wanted`] changes and DELETE removes the account.
pub const PERSON: &str = "/api/v1/admin/people/{id}";
/// Signs somebody out everywhere.
pub const SIGN_OUT: &str = "/api/v1/admin/people/{id}/sign-out";
/// One device of somebody. DELETE signs it out and forgets it.
pub const DEVICE: &str = "/api/v1/admin/people/{id}/devices/{device}";

/// Everybody, and what can be chosen for them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct People {
    /// The accounts, by name.
    pub accounts: Vec<Account>,
    /// What people can be here.
    pub roles: Vec<Role>,
    /// What they can be allowed to see.
    pub libraries: Vec<Library>,
    /// What they can be allowed to do, in the order in which it is shown. An
    /// older server does not tell.
    #[serde(default)]
    pub rights: Vec<Right>,
}

/// One account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// Its id.
    pub id: Uuid,
    /// What they type to sign in.
    pub username: String,
    /// What they are called.
    pub name: String,
    /// Whether they may sign in.
    pub active: bool,
    /// Whether it is the account that looks at this.
    pub you: bool,
    /// When it was made.
    pub created_at: String,
    /// When they were here last.
    pub seen_at: Option<String>,
    /// Their roles.
    pub roles: Vec<Uuid>,
    /// The libraries they see. Everything if there is no list.
    pub libraries: Option<Vec<Uuid>>,
    /// Their devices, the last seen first. A browser counts as one while
    /// somebody is signed in with it.
    pub devices: Vec<Device>,
    /// How many more browsers and other programs they are signed in with,
    /// all seen longer ago than those in the list.
    #[serde(default)]
    pub unlisted: u64,
    /// Rights that were decided for them alone.
    #[serde(default)]
    pub exceptions: Vec<Exception>,
}

/// A device that somebody uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    /// Its id.
    pub id: Uuid,
    /// What it is called.
    pub name: String,
    /// What it is, such as `android-tv`.
    pub platform: Option<String>,
    /// The version of the app on it.
    pub version: Option<String>,
    /// When it was here last.
    pub seen_at: String,
    /// The address it signed in from the last time, if anybody knows.
    #[serde(default)]
    pub address: Option<String>,
    /// Whether it is the one that looks at this.
    #[serde(default)]
    pub here: bool,
}

/// What somebody can be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    /// Its id.
    pub id: Uuid,
    /// Its name, such as `admin`.
    pub name: String,
    /// What it is for, in a sentence.
    pub help: Option<String>,
    /// The names of the rights that come with it.
    #[serde(default)]
    pub rights: Vec<String>,
}

/// A library, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    /// Its id.
    pub id: Uuid,
    /// Its name.
    pub name: String,
}

/// An account as somebody wants it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    /// Only for a new account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// What they are called.
    pub name: String,
    /// A new password. Without it, the old one stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Their roles.
    pub roles: Vec<Uuid>,
    /// The libraries they see, or everything.
    pub libraries: Option<Vec<Uuid>>,
    /// Whether they may sign in.
    pub active: bool,
    /// Every right that is decided for them alone. Without a list, those that
    /// are there stay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exceptions: Option<Vec<Exception>>,
    /// The account as whoever changes it saw it. The server refuses the
    /// change if it is another one by now. An older console does not tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<Seen>,
}

/// What somebody sees of an account who changes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// What they are called.
    pub name: String,
    /// Whether they may sign in.
    pub active: bool,
    /// Their roles.
    pub roles: Vec<Uuid>,
    /// The libraries they see, or everything.
    pub libraries: Option<Vec<Uuid>>,
    /// The rights that were decided for them alone.
    #[serde(default)]
    pub exceptions: Vec<Exception>,
}

impl std::fmt::Debug for Wanted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wanted")
            .field("username", &self.username)
            .field("name", &self.name)
            .field("roles", &self.roles)
            .field("libraries", &self.libraries)
            .field("active", &self.active)
            .field("exceptions", &self.exceptions)
            .finish_non_exhaustive()
    }
}

impl People {
    /// `6 people, 2 of them were here today`.
    pub fn summary(&self, clock: &Clock) -> String {
        let all = many(self.accounts.len() as u64, "person", "people");
        let today = self.accounts.iter().filter(|one| {
            let seen = one.seen_at.as_ref().and_then(|at| clock.read(at));
            seen.is_some_and(|seen| seen.date_naive() == clock.today())
        });
        match today.count() {
            0 => all,
            1 => format!("{all}, one of them was here today"),
            some => format!("{all}, {some} of them were here today"),
        }
    }

    /// What a new account is if somebody adds it who may not decide about it.
    pub fn ordinary(&self) -> &'static str {
        let you = self.accounts.iter().find(|one| one.you);
        if you.is_some_and(|you| you.libraries.is_some()) {
            "They start as somebody who only watches, and see the libraries \
             that you see."
        } else {
            "They start as somebody who only watches, and see every library."
        }
    }

    /// The account with this id.
    pub fn account(&self, id: Uuid) -> Option<&Account> {
        self.accounts.iter().find(|one| one.id == id)
    }

    /// Whether the account with this id may do everything.
    pub fn is_administrator(&self, id: Uuid) -> bool {
        let one = self.account(id);
        let mut admins = self.roles.iter().filter(|role| role.is_admin());
        one.is_some_and(|one| admins.any(|role| one.roles.contains(&role.id)))
    }

    /// `Administrator` or `Viewer, Curator`.
    pub fn roles_of(&self, one: &Account) -> String {
        let names = self
            .roles
            .iter()
            .filter(|role| one.roles.contains(&role.id));
        let names: Vec<_> = names.map(|role| role.title()).collect();
        if names.is_empty() {
            "No role".into()
        } else {
            names.join(", ")
        }
    }

    /// `Everything`, `Films, Series` or `5 libraries`.
    pub fn sees(&self, one: &Account) -> String {
        let Some(some) = &one.libraries else {
            return "Everything".into();
        };
        let names = self.libraries.iter().filter(|lib| some.contains(&lib.id));
        let names: Vec<_> =
            names.map(|library| library.name.as_str()).collect();
        match names.len() {
            0 => "Nothing".into(),
            1..=3 => names.join(", "),
            more => format!("{more} libraries"),
        }
    }

    /// What there is to know about somebody.
    pub fn facts(&self, one: &Account, clock: &Clock) -> Facts {
        let seen = one.seen_at.as_ref();
        vec![
            ("Signs in as", one.username.clone()),
            ("Is", self.roles_of(one)),
            ("Sees", self.sees(one)),
            (
                "Last here",
                seen.map_or("Never".into(), |at| capital(&clock.ago(at))),
            ),
            ("Since", capital(&clock.say(&one.created_at))),
        ]
    }
}

impl Account {
    /// Roles, or that they may not sign in, for the line below the name.
    pub fn detail(&self, all: &People) -> String {
        if !self.active {
            return "May not sign in".into();
        }
        let devices = self.devices.len() as u64 + self.unlisted;
        let devices = many(devices, "device", "devices");
        format!("{}. {devices}", all.roles_of(self))
    }

    /// That not everything they are signed in with is in the list.
    pub fn not_listed(&self) -> Option<String> {
        let (is, end) = match self.unlisted {
            0 => return None,
            1 => ("is", "It ends"),
            _ => ("are", "They end"),
        };
        let more = many(self.unlisted, "more sign-in", "more sign-ins");
        let name = &self.name;
        Some(format!(
            "{more} {is} not listed. {end} when {name} is signed out \
             everywhere."
        ))
    }

    /// What somebody sees of it who changes it.
    pub fn seen(&self) -> Seen {
        Seen {
            name: self.name.clone(),
            active: self.active,
            roles: self.roles.clone(),
            libraries: self.libraries.clone(),
            exceptions: self.exceptions.clone(),
        }
    }
}

impl Device {
    /// When it was here last, and with which version.
    pub fn seen(&self, clock: &Clock) -> String {
        let seen = if self.here {
            "You are using it now".to_owned()
        } else {
            format!("Seen {}", clock.ago(&self.seen_at))
        };
        match &self.version {
            Some(version) => format!("{seen}, {version}"),
            None => seen,
        }
    }

    /// Where from, if the server knows.
    pub fn place(&self) -> Option<String> {
        let address = self.address.as_ref();
        address.map(|address| format!("Signed in from {address}"))
    }
}

impl Role {
    /// Whether nothing has to be allowed any more.
    pub fn is_admin(&self) -> bool {
        self.name == "admin"
    }

    /// Its name for people.
    pub fn title(&self) -> String {
        match self.name.as_str() {
            "admin" => "Administrator".into(),
            "user" => "Viewer".into(),
            other => capital(&other.replace(['_', '-'], " ")),
        }
    }
}

/// What somebody types about an account, a new one or one that is there.
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    /// The account, unless it is a new one.
    pub id: Option<Uuid>,
    /// Whether it is the account of whoever changes it.
    you: bool,
    /// What they type to sign in. It follows the name until somebody changes
    /// it.
    pub username: String,
    typed_username: bool,
    /// What they are called.
    pub name: String,
    /// A new password.
    pub password: String,
    /// Their roles.
    pub roles: BTreeSet<Uuid>,
    /// The libraries they see. Everything if there is no list.
    pub libraries: Option<BTreeSet<Uuid>>,
    /// Those that were chosen before they were let see everything.
    chosen: BTreeSet<Uuid>,
    /// Whether they may sign in.
    pub active: bool,
    /// Rights that are decided for them alone.
    pub exceptions: Vec<Exception>,
    /// What this began with: the account, or what a new one starts as.
    began: Seen,
    /// Whether the account is another one by now, as the server says.
    pub(crate) behind: bool,
    /// Why it was not saved.
    pub wrong: Option<String>,
    /// Whether it is on its way to the server.
    pub sending: bool,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Draft")
            .field("id", &self.id)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// Something that changes a [`Draft`].
#[derive(Clone, PartialEq, Eq)]
pub enum Edit {
    /// What they are called.
    Name(String),
    /// What they type to sign in.
    Username(String),
    /// A new password.
    Password(String),
    /// Gives or takes a role.
    Role(Uuid, bool),
    /// Lets them see everything, or only some libraries.
    Everything(bool),
    /// Lets them see a library, or not.
    Library(Uuid, bool),
    /// Lets them sign in, or not.
    Active(bool),
    /// Allows or denies a right, or leaves it to their roles.
    Right(String, Option<bool>),
    /// Says why a right was allowed or denied.
    Reason(String, String),
}

impl std::fmt::Debug for Edit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // One of them is a password.
        f.write_str("Edit")
    }
}

impl Draft {
    /// A new account, which starts as somebody who only watches.
    pub fn new(all: &People) -> Self {
        let viewer = all.roles.iter().find(|role| role.name == "user");
        Self::begin(Seen {
            name: String::new(),
            active: true,
            roles: viewer.map(|role| role.id).into_iter().collect(),
            libraries: None,
            exceptions: Vec::new(),
        })
    }

    /// An account that is there.
    pub fn of(one: &Account) -> Self {
        Self {
            id: Some(one.id),
            you: one.you,
            username: one.username.clone(),
            typed_username: true,
            ..Self::begin(one.seen())
        }
    }

    fn begin(began: Seen) -> Self {
        let some = began.libraries.as_ref();
        Self {
            id: None,
            you: false,
            username: String::new(),
            typed_username: false,
            name: began.name.clone(),
            password: String::new(),
            roles: began.roles.iter().copied().collect(),
            libraries: some.map(|some| some.iter().copied().collect()),
            chosen: BTreeSet::new(),
            active: began.active,
            exceptions: began.exceptions.clone(),
            began,
            behind: false,
            wrong: None,
            sending: false,
        }
    }

    /// The words above it.
    pub fn title(&self) -> String {
        match self.id {
            None => "New account".into(),
            Some(_) => format!("Change {}", self.began.name),
        }
    }

    /// What nobody has saved yet, if anything was typed or chosen.
    pub(crate) fn unsaved(&self) -> Option<String> {
        let set = |ids: &[Uuid]| ids.iter().copied().collect::<BTreeSet<_>>();
        let was = &self.began;
        let changed = !self.password.is_empty()
            || self.id.is_none() && self.typed_username
            || self.name != was.name
            || self.active != was.active
            || self.roles != set(&was.roles)
            || self.libraries != was.libraries.as_deref().map(set)
            || !rights::same(&self.exceptions, &was.exceptions);
        changed.then(|| match self.id {
            None => "The new account".into(),
            Some(_) => format!("What you changed about {}", was.name),
        })
    }

    /// What a new password leads to, once one was typed for an account that
    /// is there.
    pub fn after_password(&self) -> Option<&'static str> {
        let typed = self.id.is_some() && !self.password.is_empty();
        typed.then_some(if self.you {
            "Saving signs you out everywhere, also here."
        } else {
            "Saving signs them out everywhere."
        })
    }

    /// What it leads to if they may not sign in any more.
    pub fn after_switching_off(&self) -> Option<&'static str> {
        (self.began.active && !self.active && self.id.is_some())
            .then_some("Saving signs them out everywhere.")
    }

    /// Takes in what somebody typed or chose. While it is being saved it takes
    /// nothing, because the form closes after that.
    pub fn edit(&mut self, edit: Edit) {
        if self.sending {
            return;
        }
        let put = |set: &mut BTreeSet<Uuid>, id, on| {
            if on {
                set.insert(id)
            } else {
                set.remove(&id)
            };
        };
        self.wrong = None;
        match edit {
            Edit::Name(name) => {
                if !self.typed_username {
                    self.username = username(&name);
                }
                self.name = name;
            }
            Edit::Username(name) => {
                self.typed_username = !name.is_empty();
                self.username = name;
            }
            Edit::Password(password) => self.password = password,
            Edit::Role(role, on) => put(&mut self.roles, role, on),
            // Whoever goes back finds what was chosen before.
            Edit::Everything(true) => {
                if let Some(some) = self.libraries.take() {
                    self.chosen = some;
                }
            }
            Edit::Everything(false) => {
                let chosen = &mut self.chosen;
                self.libraries.get_or_insert_with(|| mem::take(chosen));
            }
            Edit::Library(library, on) => {
                if let Some(some) = &mut self.libraries {
                    put(some, library, on);
                }
            }
            Edit::Active(active) => self.active = active,
            Edit::Right(right, choice) => self.decide(right, choice),
            Edit::Reason(right, reason) => {
                let mut all = self.exceptions.iter_mut();
                if let Some(one) = all.find(|one| one.right == right) {
                    one.reason = Some(reason).filter(|why| !why.is_empty());
                    one.by = None;
                }
            }
        }
    }

    /// Somebody else changed the account, and this has to go on from there.
    /// What was typed or chosen here stays, and all the rest follows.
    pub(crate) fn catch_up(&mut self, all: &People) {
        let now = self.id.and_then(|id| all.account(id)).map(Account::seen);
        let (true, Some(now)) = (self.behind, now) else {
            return;
        };
        self.behind = false;
        let was = mem::replace(&mut self.began, now.clone());
        if self.libraries.is_none()
            && let (Some(was), Some(now)) = (&was.libraries, &now.libraries)
        {
            // Whoever goes back finds what is right by then.
            self.chosen = merged(mem::take(&mut self.chosen), was, now);
        }
        let decided = |all: &[Exception], right: &str| {
            let mut all = all.iter().filter(|one| one.right == right);
            all.next().map(|one| (one.allowed, one.reason.clone()))
        };
        let mine = mem::take(&mut self.exceptions);
        let is_mine = |one: &Exception| {
            let right = &one.right;
            decided(&mine, right) != decided(&was.exceptions, right)
        };
        let theirs = now.exceptions.iter().filter(|one| !is_mine(one));
        let kept = mine.iter().filter(|one| is_mine(one));
        self.exceptions = kept.chain(theirs).cloned().collect();

        follow(&mut self.name, &was.name, now.name);
        follow(&mut self.active, &was.active, now.active);
        self.roles = merged(mem::take(&mut self.roles), &was.roles, &now.roles);
        let set = |ids: Vec<Uuid>| ids.into_iter().collect::<BTreeSet<_>>();
        match (&mut self.libraries, was.libraries, now.libraries) {
            (Some(mine), Some(was), Some(now)) => {
                *mine = merged(mem::take(mine), &was, &now);
            }
            (mine, was, now) => follow(mine, &was.map(set), now.map(set)),
        }
    }

    fn decide(&mut self, right: String, choice: Option<bool>) {
        let Some(allowed) = choice else {
            self.exceptions.retain(|one| one.right != right);
            return;
        };
        // Whoever goes back to what it was finds the reason again.
        let mut known = self.began.exceptions.iter();
        let known =
            known.find(|one| one.right == right && one.allowed == allowed);
        let new = Exception {
            right,
            allowed,
            reason: None,
            by: None,
        };
        let new = known.cloned().unwrap_or(new);
        let all = &mut self.exceptions;
        match all.iter_mut().find(|one| one.right == new.right) {
            Some(one) if one.allowed == allowed => {}
            Some(one) => *one = new,
            None => all.push(new),
        }
    }

    /// Whether they may do something as it stands.
    pub(crate) fn allows(&self, all: &People, right: &str) -> bool {
        let roles = all.roles.iter();
        let roles: Vec<_> =
            roles.filter(|role| self.roles.contains(&role.id)).collect();
        if roles.iter().any(|role| role.is_admin()) {
            return true;
        }
        let gives = |role: &&Role| role.rights.iter().any(|one| one == right);
        let mut decided = self.exceptions.iter();
        let decided = decided.find(|one| one.right == right);
        decided.map_or_else(|| roles.iter().any(gives), |one| one.allowed)
    }

    /// What they may do as it stands. A right stays in its place while
    /// somebody decides about it.
    pub fn rights<'a>(&'a self, all: &'a People) -> Rights<'a> {
        let roles = all.roles.iter();
        let roles: Vec<_> =
            roles.filter(|role| self.roles.contains(&role.id)).collect();
        let known = |name: &str| {
            let mut known = self.began.exceptions.iter();
            known.any(|one| one.right == name)
        };
        Rights::of(&all.rights, &roles, &self.exceptions, known)
    }

    /// What to send, or what is still missing.
    pub fn wanted(&self) -> Result<Wanted, &'static str> {
        let new = self.id.is_none();
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give them a name");
        }
        if new && self.username.trim().is_empty() {
            return Err("Choose what they type to sign in");
        }
        if new && self.password.is_empty() {
            return Err("Choose a password");
        }
        if self.roles.is_empty() {
            return Err("Choose at least one role");
        }
        let password = self.password.clone();
        let decided = !rights::same(&self.exceptions, &self.began.exceptions);
        let exceptions = self.exceptions.iter().map(|one| Exception {
            by: None,
            ..one.clone()
        });
        Ok(Wanted {
            username: new.then(|| self.username.trim().to_owned()),
            name: name.to_owned(),
            password: Some(password).filter(|word| !word.is_empty()),
            roles: self.roles.iter().copied().collect(),
            libraries: self
                .libraries
                .as_ref()
                .map(|some| some.iter().copied().collect()),
            active: self.active,
            exceptions: decided.then(|| exceptions.collect()),
            seen: self.id.map(|_| self.began.clone()),
        })
    }
}

/// `Anna-Lena Ö.` signs in as `anna-lena`.
fn username(name: &str) -> String {
    let first = name.split_whitespace().next().unwrap_or_default();
    let plain = first.to_lowercase();
    let plain = plain
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    plain.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(id: u128, name: &str) -> Role {
        Role {
            id: Uuid::from_u128(id),
            name: name.into(),
            help: None,
            rights: vec!["media:stream".into()],
        }
    }

    fn all() -> People {
        let library = |id: u128, name: &str| Library {
            id: Uuid::from_u128(id),
            name: name.into(),
        };
        People {
            accounts: vec![Account {
                id: Uuid::from_u128(1),
                username: "anna".into(),
                name: "Anna".into(),
                active: true,
                you: true,
                created_at: "2026-01-02T10:00:00Z".into(),
                seen_at: Some("2026-12-25T18:00:00Z".into()),
                roles: vec![Uuid::from_u128(10)],
                libraries: Some(vec![Uuid::from_u128(21)]),
                devices: Vec::new(),
                unlisted: 0,
                exceptions: Vec::new(),
            }],
            roles: vec![role(10, "admin"), role(11, "user")],
            libraries: vec![library(20, "Films"), library(21, "Series")],
            rights: rights::all(),
        }
    }

    #[test]
    fn somebody_is_told_in_words() {
        // Friday, 25 December 2026, 19:58 in a place one hour ahead of UTC.
        let clock = Clock::new(1_798_225_080_000, 60);
        let all = all();
        let summary = all.summary(&clock);
        assert_eq!(summary, "1 person, one of them was here today");
        let anna = &all.accounts[0];
        assert_eq!(anna.detail(&all), "Administrator. 0 devices");
        assert_eq!(all.sees(anna), "Series");
        let ordinary = all.ordinary();
        assert!(ordinary.ends_with("the libraries that you see."));
        let nobody = Account {
            libraries: Some(vec![]),
            ..anna.clone()
        };
        assert_eq!(all.sees(&nobody), "Nothing");
        let gone = Account {
            active: false,
            ..anna.clone()
        };
        assert_eq!(gone.detail(&all), "May not sign in");

        let more = |unlisted| {
            let one = Account {
                unlisted,
                ..anna.clone()
            };
            one.not_listed()
        };
        assert_eq!(more(0), None);
        let words = "1 more sign-in is not listed. It ends when Anna is \
                     signed out everywhere.";
        assert_eq!(more(1).as_deref(), Some(words));
        let words = "3 more sign-ins are not listed. They end when Anna is \
                     signed out everywhere.";
        assert_eq!(more(3).as_deref(), Some(words));
    }

    #[test]
    fn a_new_account_needs_little_and_gives_no_rights_away() {
        let all = all();
        let mut draft = Draft::new(&all);
        assert_eq!(draft.wanted(), Err("Give them a name"));
        draft.edit(Edit::Name("Ben Müller".into()));
        assert_eq!(draft.username, "ben");
        assert_eq!(draft.wanted(), Err("Choose a password"));
        draft.edit(Edit::Password("secret words".into()));
        let wanted = draft.wanted().unwrap();
        assert_eq!(wanted.roles, [Uuid::from_u128(11)], "only a viewer");
        assert_eq!(wanted.libraries, None);
        assert!(!format!("{wanted:?} {draft:?}").contains("secret"));

        draft.edit(Edit::Username("benny".into()));
        draft.edit(Edit::Name("Benjamin".into()));
        assert_eq!(draft.username, "benny", "somebody chose it");
        draft.edit(Edit::Everything(false));
        draft.edit(Edit::Library(Uuid::from_u128(20), true));
        let some = draft.wanted().unwrap().libraries.unwrap();
        assert_eq!(some, [Uuid::from_u128(20)]);
    }

    #[test]
    fn a_known_account_keeps_what_nobody_touched() {
        let all = all();
        let mut draft = Draft::of(&all.accounts[0]);
        draft.edit(Edit::Name("Anna B.".into()));
        let wanted = draft.wanted().unwrap();
        assert_eq!((wanted.username, wanted.password), (None, None));
        assert_eq!(wanted.libraries, Some(vec![Uuid::from_u128(21)]));
        assert_eq!(wanted.exceptions, None);
    }

    #[test]
    fn whoever_let_somebody_see_everything_can_go_back() {
        let all = all();
        let mut draft = Draft::of(&all.accounts[0]);
        assert_eq!(draft.unsaved(), None);
        for _ in 0..2 {
            draft.edit(Edit::Everything(true));
        }
        assert_eq!(draft.wanted().unwrap().libraries, None);
        let said = "What you changed about Anna";
        assert_eq!(draft.unsaved().as_deref(), Some(said));
        for _ in 0..2 {
            draft.edit(Edit::Everything(false));
        }
        assert_eq!(draft.unsaved(), None, "it is as it was");
    }

    #[test]
    fn a_form_says_whom_it_signs_out() {
        let all = all();
        let anna = &all.accounts[0];
        let other = Account {
            you: false,
            ..anna.clone()
        };
        let forms = [Draft::new(&all), Draft::of(anna), Draft::of(&other)];
        let said = forms.map(|mut draft| {
            let says = |draft: &Draft| {
                (draft.after_password(), draft.after_switching_off())
            };
            assert_eq!(says(&draft), (None, None));
            draft.edit(Edit::Password("secret words".into()));
            draft.edit(Edit::Active(false));
            says(&draft)
        });
        let them = Some("Saving signs them out everywhere.");
        let you = Some("Saving signs you out everywhere, also here.");
        assert_eq!(said, [(None, None), (you, them), (them, them)]);
    }

    #[test]
    fn a_form_goes_on_from_what_somebody_else_saved() {
        let [admin, user] = [10, 11].map(Uuid::from_u128);
        let [films, series, family] = [20, 21, 22].map(Uuid::from_u128);
        let decided = |right: &str, allowed| Exception {
            right: right.into(),
            allowed,
            reason: None,
            by: None,
        };
        let mut all = all();
        let one = &mut all.accounts[0];
        one.roles = vec![user];
        one.libraries = Some(vec![films, series]);
        one.exceptions =
            vec![decided("sync:join", false), decided("libraries:scan", true)];
        let [mut untouched, mut draft] = [Draft::of(one), Draft::of(one)];
        for edit in [
            Edit::Name("Annika".into()),
            Edit::Library(family, true),
            Edit::Right("sync:join".into(), Some(true)),
        ] {
            draft.edit(edit);
        }

        let one = &mut all.accounts[0];
        one.name = "Anna B.".into();
        one.active = false;
        one.roles = vec![admin, user];
        one.libraries = Some(vec![films]);
        one.exceptions = vec![decided("media:stream", false)];
        draft.catch_up(&all);
        assert!(draft.active, "nobody was refused yet");
        for form in [&mut untouched, &mut draft] {
            form.behind = true;
            form.catch_up(&all);
        }
        assert!(untouched == Draft::of(&all.accounts[0]));
        let wanted = draft.wanted().unwrap();
        assert_eq!((&*wanted.name, wanted.active), ("Annika", false));
        assert_eq!(wanted.roles, [admin, user]);
        assert_eq!(wanted.libraries, Some(vec![films, family]));
        let both = [decided("sync:join", true), decided("media:stream", false)];
        assert_eq!(wanted.exceptions, Some(both.into()));
        assert_eq!(wanted.seen, Some(all.accounts[0].seen()));

        // What is chosen here is not lost if others let them see everything.
        all.accounts[0].libraries = None;
        draft.behind = true;
        draft.catch_up(&all);
        let some = draft.wanted().unwrap().libraries;
        assert_eq!(some, Some(vec![films, family]));

        // Nor does somebody get back by accident what others took away.
        let one = &mut all.accounts[0];
        one.libraries = Some(vec![films, series]);
        let mut draft = Draft::of(one);
        draft.edit(Edit::Everything(true));
        one.libraries = Some(vec![films]);
        draft.behind = true;
        draft.catch_up(&all);
        assert_eq!(draft.wanted().unwrap().libraries, None);
        draft.edit(Edit::Everything(false));
        assert_eq!(draft.wanted().unwrap().libraries, Some(vec![films]));
    }

    #[test]
    fn a_right_is_only_sent_along_once_it_was_decided_anew() {
        let (scan, play) = ("libraries:scan", "media:stream");
        let known = Exception {
            right: scan.into(),
            allowed: true,
            reason: Some("helps".into()),
            by: Some("Clara".into()),
        };
        let mut all = all();
        all.accounts[0].roles = vec![Uuid::from_u128(11)];
        all.accounts[0].exceptions = vec![known.clone()];
        let mut draft = Draft::of(&all.accounts[0]);
        let decide = |draft: &mut Draft, right: &str, choice| {
            draft.edit(Edit::Right(right.into(), choice));
            draft.wanted().unwrap().exceptions
        };
        let sent = Exception {
            by: None,
            ..known.clone()
        };

        assert_eq!(decide(&mut draft, scan, None), Some(Vec::new()));
        assert_eq!(decide(&mut draft, scan, Some(true)), None, "as it was");
        assert_eq!(draft.exceptions, [known], "with who decided it, and why");
        let denied = Exception {
            allowed: false,
            reason: None,
            ..sent.clone()
        };
        assert_eq!(decide(&mut draft, scan, Some(false)), Some(vec![denied]));
        decide(&mut draft, scan, Some(true));
        decide(&mut draft, play, Some(false));
        draft.edit(Edit::Reason(play.into(), "bed time".into()));
        let wanted = draft.wanted().unwrap().exceptions.unwrap();
        let bed_time = Exception {
            right: play.into(),
            allowed: false,
            reason: Some("bed time".into()),
            by: None,
        };
        assert_eq!(wanted, [sent, bed_time]);

        // The rows do not jump while somebody chooses.
        let rights = draft.rights(&all);
        let on_top: Vec<_> = rights
            .own
            .iter()
            .map(|one| one.right.name.as_str())
            .collect();
        assert_eq!(on_top, [scan]);
        let watching = &rights.others[0].1;
        assert_eq!(watching[0].choice(), Some(false));
        assert_eq!(watching[0].why, "Denied: bed time");
        draft.edit(Edit::Role(Uuid::from_u128(10), true));
        assert!(draft.rights(&all).others.is_empty(), "nothing to choose");
    }
}
