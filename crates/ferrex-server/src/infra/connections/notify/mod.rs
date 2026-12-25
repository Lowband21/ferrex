//! Tells people what happens on the server while nobody looks.
//!
//! [`watch`] notices what there is to tell, [`post`] keeps every message
//! until it has arrived, and the other modules know how to get it somewhere.

mod discord;
mod email;
mod ntfy;
pub mod post;
pub mod watch;
mod webhook;

use super::{
    ChangeError, Connections, described,
    file::Entry,
    reach::{self, Failure},
};
use crate::infra::log::hide;
use chrono::{DateTime, Utc};
use ferrex_console::{
    connections::{By, WantedTarget, Wish},
    page::Page,
};
use ferrex_core::domain::server_changes::{self, Change};
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fmt};

/// A place that messages go to, as the file has it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    /// What people call it.
    pub name: String,
    /// How messages get there.
    #[serde(deserialize_with = "a_way_of_ours")]
    pub by: By,
    /// Where that is.
    pub address: String,
    /// Who signs in there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// The password or, without a user, a token.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Whom an email is from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// Whom an email goes to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    /// What it hears of.
    #[serde(deserialize_with = "wishes_of_ours")]
    pub wants: BTreeSet<Wish>,
}

/// Its address can be a secret, and its user a person.
impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Target")
            .field("name", &self.name)
            .field("by", &self.by)
            .field("wants", &self.wants)
            .finish_non_exhaustive()
    }
}

fn a_way_of_ours<'de, D: Deserializer<'de>>(from: D) -> Result<By, D::Error> {
    match By::deserialize(from)? {
        By::Unknown => Err(D::Error::custom(
            "`by` has to be \"ntfy\", \"discord\", \"email\" or \"webhook\"",
        )),
        by => Ok(by),
    }
}

fn wishes_of_ours<'de, D: Deserializer<'de>>(
    from: D,
) -> Result<BTreeSet<Wish>, D::Error> {
    let wishes = BTreeSet::deserialize(from)?;
    if wishes.contains(&Wish::Unknown) {
        return Err(D::Error::custom(
            "`wants` can have \"needs\", \"well\", \"backup\", \"device\" \
             and \"titles\"",
        ));
    }
    Ok(wishes)
}

impl Entry for Target {
    const GROUP: &'static str = "notify";

    fn check(&self) -> Result<(), String> {
        super::check_name(&self.name)?;
        if self.wants.contains(&Wish::Unknown) {
            return Err("There is no such thing to hear of".into());
        }
        match self.by {
            By::Ntfy => ntfy::check(self),
            By::Discord => discord::check(self),
            By::Webhook => reach::web_address(&self.address).map(drop),
            By::Email => email::check(self),
            By::Unknown => Err("There is no such way to send it".into()),
        }
    }

    fn called(&self) -> String {
        self.name.clone()
    }

    fn target(&self, id: &str) -> server_changes::Target {
        server_changes::Target::connection(id, &self.name)
    }

    fn values(&self) -> Value {
        let hears_of = self.wants.iter().map(|wish| wish.title());
        json!({
            "name": self.name,
            "through": self.by.title(),
            "address": self.plain_address(),
            "hears_of": hears_of.collect::<Vec<_>>(),
        })
    }

    fn secrets_in(&self, after: &Self) -> Vec<(&'static str, bool)> {
        let looks_the_same = self.plain_address() == after.plain_address();
        let new_address = looks_the_same && self.address != after.address;
        let same_sign_in =
            self.user == after.user && self.password == after.password;
        vec![
            ("new_address", new_address),
            ("new_sign_in", !same_sign_in),
            ("new_sender", self.from != after.from),
            ("new_recipients", self.to != after.to),
        ]
    }
}

impl Target {
    /// Whether it wants to hear of this. Whoever wants to hear of all
    /// trouble also hears of backups.
    fn hears_of(&self, what: Wish) -> bool {
        self.wants.contains(&what)
            || (what == Wish::Backup && self.wants.contains(&Wish::Needs))
    }

    /// What must not get into the log: passwords, addresses that open
    /// something, and those of people.
    pub fn secrets(&self) -> impl Iterator<Item = &str> {
        let after = |text: &'_ str, mark: &str| {
            text.find(mark).map(|at| at + mark.len())
        };
        // Whoever knows what comes after the machine's name can often use
        // it. An ordinary word there opens nothing.
        let host = after(&self.address, "://").unwrap_or(0);
        let path = after(&self.address[host..], "/").map(|at| host + at);
        let path = path.map_or("", |at| &self.address[at..]);
        let parts = path.split(['/', '?', '&', '=']).filter(|part| {
            let mixed = part.contains(|c: char| c.is_ascii_digit());
            let enough = if mixed { 12 } else { 24 };
            part.len() >= enough
        });
        let people = [&self.user, &self.from].into_iter().chain(&self.to);
        let people = people.filter(|one| one.contains('@'));
        parts
            .chain([self.password.as_str()])
            .chain(people.map(String::as_str))
    }

    /// The address as everybody may see it.
    pub fn shown_address(&self) -> String {
        match self.by {
            By::Discord => discord::shown(&self.address),
            _ => self.address.clone(),
        }
    }

    /// The address without what opens something. Whoever knows the topic of
    /// a place can read along, however short it is.
    fn plain_address(&self) -> String {
        let plain = match self.by {
            By::Ntfy | By::Webhook => {
                let machine = reach::web_address(&self.address);
                let machine =
                    machine.map(|url| url.origin().ascii_serialization());
                format!("{}/[hidden]", machine.unwrap_or_default())
            }
            _ => {
                let secrets = self.secrets().filter(|one| !one.is_empty());
                secrets.fold(self.shown_address(), |address, secret| {
                    address.replace(secret, "[hidden]")
                })
            }
        };
        hide(&plain)
    }
}

/// Something to tell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// What it is about. Nothing, if somebody only tries whether it arrives.
    pub what: Option<Wish>,
    /// What happened, in a few words.
    pub title: String,
    /// What it means and what to do.
    pub text: String,
    /// Whether somebody should see it soon.
    pub urgent: bool,
    /// When it happened.
    pub at: DateTime<Utc>,
    /// The need that it is about, to recognise the message that it is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// The page of the console to open for it, if not the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

impl Message {
    fn new(what: Wish, title: String, text: String) -> Self {
        Self {
            what: Some(what),
            title,
            text,
            urgent: false,
            at: Utc::now(),
            about: None,
            page: None,
        }
    }

    /// To see whether messages arrive.
    fn trial() -> Self {
        Self {
            what: None,
            title: "Messages from Ferrex arrive here".into(),
            text: "This is only a test. Choose in the console what you want \
                   to hear of."
                .into(),
            urgent: false,
            at: Utc::now(),
            about: None,
            page: None,
        }
    }

    /// Where the console says more, on a server that browsers find at this
    /// address. Others may see the link, so there is nothing else in it. New
    /// titles have none, because the console says nothing about them, and a
    /// whole family may hear of them.
    fn link(&self, address: &str) -> Option<String> {
        if self.what == Some(Wish::Titles) {
            return None;
        }
        let page = self.page.as_deref().unwrap_or(Page::Overview.name());
        Some(format!("{address}/#{page}"))
    }

    /// Something small to recognise it by.
    fn sign(&self) -> &'static str {
        match self.what {
            Some(Wish::Needs) => "warning",
            Some(Wish::Well) => "white_check_mark",
            Some(Wish::Backup) => "floppy_disk",
            Some(Wish::Device) => "key",
            Some(Wish::Titles) => "clapper",
            None | Some(Wish::Unknown) => "bell",
        }
    }
}

/// The beginning of a text that has room in so many bytes.
fn within(text: &str, bytes: usize) -> String {
    const MORE: &str = "…";
    if text.len() <= bytes {
        return text.to_owned();
    }
    let room = bytes.saturating_sub(MORE.len());
    let ends = text.char_indices().map(|(at, _)| at);
    let end = ends.take_while(|at| *at <= room).last().unwrap_or(0);
    format!("{}{MORE}", text[..end].trim_end())
}

/// Sends a message and waits until it has arrived. It can lead to the console
/// if browsers find this server at an address.
async fn send(
    target: &Target,
    message: &Message,
    address: Option<&str>,
) -> Result<(), Failure> {
    let link = address.and_then(|address| message.link(address));
    let link = link.as_deref();
    match target.by {
        By::Ntfy => ntfy::send(target, message, link).await,
        By::Discord => discord::send(target, message, link).await,
        By::Email => email::send(target, message, link).await,
        By::Webhook => webhook::send(target, message, link).await,
        By::Unknown => Err(Failure::lasting("This server cannot send it")),
    }
}

/// Signs in with a name and a password, or with a token alone.
fn signed_in(
    request: reqwest::RequestBuilder,
    target: &Target,
) -> reqwest::RequestBuilder {
    match (target.user.as_str(), target.password.as_str()) {
        ("", "") => request,
        ("", token) => request.bearer_auth(token),
        (user, password) => request.basic_auth(user, Some(password)),
    }
}

impl Connections {
    /// What somebody wants a place to be. It keeps the password it had if
    /// they entered none.
    fn wanted_target(
        &self,
        id: Option<&str>,
        wanted: WantedTarget,
    ) -> Result<Target, ChangeError> {
        let before = match id {
            Some(id) => {
                let now = self.now();
                Some(now.targets.get(id).ok_or(ChangeError::Gone)?.clone())
            }
            None => None,
        };
        let plain = |text: String| text.trim().to_owned();
        let to = wanted.to.into_iter().map(plain);
        let mut target = Target {
            name: plain(wanted.name),
            by: wanted.by,
            address: plain(wanted.address),
            user: plain(wanted.user),
            password: String::new(),
            from: plain(wanted.from),
            to: to.filter(|one| !one.is_empty()).collect(),
            wants: wanted.wants.into_iter().collect(),
        };
        let before = before.filter(|before| before.by == target.by);
        // Whoever changes something else sends back what they were shown.
        if let Some(before) = &before
            && target.address == before.shown_address()
        {
            target.address.clone_from(&before.address);
        }
        match (wanted.password, before) {
            (Some(password), _) => target.password = password,
            // Without the name, its password would go there as a token.
            (None, Some(before))
                if target.user.is_empty() && !before.user.is_empty() => {}
            (None, Some(before)) if !before.password.is_empty() => {
                if !leads_to_the_same(&before, &target) {
                    return Err(ChangeError::refused(
                        "Enter the password again, because it would go to \
                         another address now",
                    ));
                }
                target.password = before.password;
            }
            (None, _) => {}
        }
        target.check().map_err(ChangeError::Refused)?;
        Ok(target)
    }

    /// Adds a place that messages go to, and returns its id.
    pub fn add_target(
        &self,
        wanted: WantedTarget,
    ) -> Result<String, ChangeError> {
        let target = self.wanted_target(None, wanted)?;
        self.change(|all| {
            unique(&all.targets, None, &target.name)?;
            let taken = |id: &str| all.targets.contains_key(id);
            let id = super::new_id(&target.name, taken);
            all.targets.insert(id.clone(), target);
            Ok(id)
        })
    }

    /// Changes one, and returns what is different now. What waited for it is
    /// tried again at once.
    pub fn change_target(
        &self,
        id: &str,
        wanted: WantedTarget,
    ) -> Result<Option<Change>, ChangeError> {
        let target = self.wanted_target(Some(id), wanted)?;
        let change = self.change(|all| {
            unique(&all.targets, Some(id), &target.name)?;
            let place = all.targets.get_mut(id).ok_or(ChangeError::Gone)?;
            let change = described::changed(id, &*place, &target, |what| {
                let name = &target.name;
                format!("Changed {name}, a place for messages: {what}")
            });
            *place = target;
            Ok(change)
        })?;
        self.try_again(id);
        Ok(change)
    }

    /// Removes one, with everything that waits for it.
    pub fn remove_target(&self, id: &str) -> Result<Target, ChangeError> {
        let target =
            self.change(|all| all.targets.remove(id).ok_or(ChangeError::Gone))?;
        self.forget_target(id);
        Ok(target)
    }

    /// Sends a message there to see whether it arrives, and says exactly why
    /// if it does not. Browsers find this server at the address.
    pub async fn try_target(
        &self,
        id: Option<&str>,
        wanted: WantedTarget,
        address: Option<&str>,
    ) -> Result<(), ChangeError> {
        let target = self.wanted_target(id, wanted)?;
        let tried = send(&target, &Message::trial(), address).await;
        tried.map_err(|why| ChangeError::Refused(why.told()))?;
        // What waits need not wait any longer, if it is what is saved.
        if let Some(id) = id
            && self.now().targets.get(id) == Some(&target)
        {
            self.try_again(id);
        }
        Ok(())
    }
}

fn unique(
    all: &super::file::Entries<Target>,
    id: Option<&str>,
    name: &str,
) -> Result<(), ChangeError> {
    let mut others = all.iter().filter(|(one, _)| Some(one.as_str()) != id);
    if others.any(|(_, one)| super::same(&one.name, name)) {
        let why = format!("There is one called {name} already");
        return Err(ChangeError::Refused(why));
    }
    Ok(())
}

/// Whether a password goes to the same program as before. Otherwise somebody
/// who may change an address could have it sent to themselves.
fn leads_to_the_same(before: &Target, after: &Target) -> bool {
    if before.by == By::Email {
        return email::server(&before.address) == email::server(&after.address);
    }
    let read = |target: &Target| reach::web_address(&target.address).ok();
    let (before, after) = (read(before), read(after));
    before
        .zip(after)
        .is_some_and(|(b, a)| reach::same_place(&b, &a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(address: &str, password: Option<&str>) -> WantedTarget {
        WantedTarget {
            name: "Phone".into(),
            by: By::Ntfy,
            address: address.into(),
            password: password.map(str::to_owned),
            wants: vec![Wish::Needs],
            ..WantedTarget::default()
        }
    }

    #[test]
    fn a_password_is_kept_but_never_sent_elsewhere() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let (here, there) = ("https://ntfy.sh/a", "https://evil.test/a");
        let id = all.add_target(wanted(here, Some("tk_1"))).unwrap();
        let password =
            |all: &Connections| all.now().targets[&id].password.clone();
        let other = wanted("https://ntfy.sh/other", None);
        all.change_target(&id, other).unwrap();
        assert_eq!(password(&all), "tk_1");
        let refused = all.change_target(&id, wanted(there, None));
        assert!(matches!(refused, Err(ChangeError::Refused(_))));
        all.change_target(&id, wanted(there, Some("tk_2"))).unwrap();
        assert_eq!(password(&all), "tk_2");
        let again = all.add_target(wanted(here, None));
        assert!(matches!(again, Err(ChangeError::Refused(_))), "same name");

        let named = |user: &str, password: Option<&str>| WantedTarget {
            user: user.into(),
            ..wanted(there, password)
        };
        all.change_target(&id, named("anna", Some("pw_1"))).unwrap();
        all.change_target(&id, named("anna", None)).unwrap();
        assert_eq!(password(&all), "pw_1");
        all.change_target(&id, named("", None)).unwrap();
        assert_eq!(password(&all), "", "the password of a name is no token");
    }

    #[test]
    fn a_mistake_in_the_file_gives_nothing_away() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let mail = "by = \"email\"\naddress = \"mail.example.org\"\n\
                    from = \"ferrex@example.org\"\nwants = []";
        let text = format!(
            "[notify.a]\nname = \"A\"\nby = \"ntfy\"\nwants = []\n\
             address = \"https://ntfy.sh/a\"\npassword = 48213377\n\
             [notify.b]\nname = \"B\"\n{mail}\n\
             to = \"anna@example.org\"\n\
             [notify.c]\nname = \"C\"\n{mail}\n\
             to = [\"anna@example.org\", \"ben.example.org\"]\n"
        );
        std::fs::write(all.path(), text).unwrap();
        assert!(!all.refresh(), "none of them can be used");
        let problems = all.problems().into_iter().map(|one| one.message);
        assert_eq!(
            problems.collect::<Vec<_>>(),
            [
                "`notify.a`: `password` has to be text in quotes",
                "`notify.b`: `to` has to be a list in square brackets",
                "`notify.c`: One of the addresses that the emails go to is no \
                 email address",
            ]
        );
    }

    #[test]
    fn a_discord_address_is_shown_without_its_secret() {
        let home = tempfile::tempdir().unwrap();
        let all = Connections::open(home.path());
        let address = "https://discord.com/api/webhooks/12/s3cret-Part_1";
        let discord = |address: &str, name: &str| WantedTarget {
            name: name.into(),
            by: By::Discord,
            ..wanted(address, None)
        };
        let id = all.add_target(discord(address, "Channel")).unwrap();
        let shown = all.now().targets[&id].shown_address();
        assert!(!shown.contains("s3cret"), "{shown}");
        all.change_target(&id, discord(&shown, "Family")).unwrap();
        let after = all.now().targets[&id].clone();
        assert_eq!((&*after.name, &*after.address), ("Family", address));
        let thread = Target {
            address: format!("{address}?thread_id=3"),
            ..after.clone()
        };
        for target in [&after, &thread] {
            assert!(target.secrets().any(|one| one == "s3cret-Part_1"));
        }
        assert!(!format!("{after:?}").contains("s3cret"));
    }

    #[test]
    fn a_long_text_is_cut_between_letters() {
        assert_eq!(within("Müller", 7), "Müller");
        assert_eq!(within("Müller", 6), "Mü…");
        assert_eq!(within("ab cdef", 6), "ab…");
        assert_eq!(within("aaaa", 2), "…");
    }
}
