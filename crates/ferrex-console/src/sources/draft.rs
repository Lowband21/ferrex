//! What somebody types about a source that they connect, or change.

use super::About;
use crate::{
    ask::{Ask, Method, Request, Trouble},
    origins::{Account, Kind, ORIGIN, ORIGINS, Origin, TRY, WantedOrigin},
    shares::{ACCEPT, Accepted},
};
use std::collections::BTreeMap;
use uuid::Uuid;

/// A field to fill in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Blank {
    /// Where it is, or the whole link of a provider.
    Address,
    /// Who signs in there.
    User,
    /// The password for that.
    Password,
    /// What the owner of a friend's server has sent instead.
    Invitation,
    /// What this server is called there.
    OwnName,
    /// What to call it here.
    Name,
    /// How many streams may run at once.
    Streams,
}

impl Blank {
    /// Whether nobody should read it over a shoulder.
    pub fn is_secret(self) -> bool {
        self == Self::Password
    }

    /// Whether it takes a number.
    pub fn is_number(self) -> bool {
        self == Self::Streams
    }

    /// Its name for the keyboard and for screen readers.
    pub fn id(self) -> &'static str {
        match self {
            Self::Address => "source-address",
            Self::User => "source-user",
            Self::Password => "source-password",
            Self::Invitation => "source-invitation",
            Self::OwnName => "source-own-name",
            Self::Name => "source-name",
            Self::Streams => "source-streams",
        }
    }
}

/// How to ask for something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    /// What.
    pub blank: Blank,
    /// The words above the field.
    pub name: &'static str,
    /// What stands in it while it is empty.
    pub example: &'static str,
    /// What helps to fill it in.
    pub help: &'static str,
}

/// What a provider needs.
const LOGIN: [Asked; 5] = [
    Asked {
        blank: Blank::Address,
        name: "Address",
        example: "http://tv.example.org:8080",
        help: "Or the whole link that your provider gave you, with the user \
               name and the password in it",
    },
    Asked {
        blank: Blank::User,
        name: "User name",
        example: "",
        help: "",
    },
    Asked {
        blank: Blank::Password,
        name: "Password",
        example: "",
        help: "Nobody can see it again once it is saved",
    },
    Asked {
        blank: Blank::Name,
        name: "Name",
        example: "",
        help: "What you call it here",
    },
    Asked {
        blank: Blank::Streams,
        name: "Most streams at once",
        example: "As many as it allows",
        help: "Fewer leave some for whoever watches with another app",
    },
];

/// What a friend's server needs.
const FRIEND: [Asked; 3] = [
    Asked {
        blank: Blank::Invitation,
        name: "Invitation",
        example: "ferrex://share/v1/...",
        help: "The whole link that the owner of the other server sent you. \
               It works once",
    },
    Asked {
        blank: Blank::OwnName,
        name: "Name of this server",
        example: "",
        help: "The other owner sees it when this server asks to get in",
    },
    Asked {
        blank: Blank::Name,
        name: "Name of the other server",
        example: "The one that it has",
        help: "What you call it here",
    },
];

/// What somebody can change about a friend's server that is there.
const SERVER: [Asked; 2] = [
    Asked {
        blank: Blank::Name,
        name: "Name",
        example: "",
        help: "What you call it here",
    },
    Asked {
        blank: Blank::Streams,
        name: "Most streams at once",
        example: "As many as it allows",
        help: "This server plays no more than that from there",
    },
];

/// Which providers work, for whoever has not connected one yet.
const FITS: &str = "It works with providers that give you an address, a user \
                    name and a password. Some of them call that Xtream Codes.";
/// How a friend's server gets connected.
const JOINS: &str = "A friend can let this server play titles from theirs. \
                     They send you an invitation, and have to agree once you \
                     have used it.";
/// Somebody forgot something.
const MISSING: &str = "Something is missing";
/// The server says why.
const REFUSED: &str = "It does not work yet";

/// What somebody types about a source, a new one or one that is there.
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    /// The source, unless it is a new one.
    pub id: Option<Uuid>,
    kind: Kind,
    texts: BTreeMap<Blank, String>,
    /// Whether somebody chose the name. Until then it follows the address.
    named: bool,
    /// What the login may do, once somebody has tried it.
    pub works: Option<Account>,
    /// What is wrong, and why or what to do.
    pub wrong: Option<(&'static str, String)>,
    /// Whether it is being tried.
    pub trying: bool,
    /// Whether it is on its way to the server.
    pub sending: bool,
    /// Tells the answer to what was sent last from all others.
    number: u64,
    /// What this began with.
    began: BTreeMap<Blank, String>,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // One of the texts is a password, and another one can hold it.
        f.debug_struct("Draft")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Something was typed into a field.
#[derive(Clone, PartialEq, Eq)]
pub struct Edit(pub Blank, pub String);

impl std::fmt::Debug for Edit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Edit").field(&self.0).finish_non_exhaustive()
    }
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            id: None,
            kind: Kind::Xtream,
            texts: BTreeMap::new(),
            named: false,
            works: None,
            wrong: None,
            trying: false,
            sending: false,
            number: 0,
            began: BTreeMap::new(),
        }
    }
}

impl Draft {
    /// A friend's server, whose owner has sent an invitation. Nobody has
    /// typed what this server is called.
    pub(crate) fn friend(own_name: &str) -> Self {
        let texts = BTreeMap::from([(Blank::OwnName, own_name.to_owned())]);
        Self {
            kind: Kind::Peer,
            began: texts.clone(),
            texts,
            named: true,
            ..Self::default()
        }
    }

    /// Whether it uses an invitation.
    pub fn joins(&self) -> bool {
        self.kind == Kind::Peer && self.id.is_none()
    }

    /// One that is there, if this console knows what can be changed about it.
    pub fn of(one: &Origin) -> Option<Self> {
        let limit = one.stream_limit.map(|limit| limit.to_string());
        let mut texts = BTreeMap::from([
            (Blank::Name, one.name.clone()),
            (Blank::Streams, limit.unwrap_or_default()),
        ]);
        if one.has_login() {
            texts.insert(Blank::Address, one.address.clone());
        }
        one.can_change().then(|| Self {
            id: Some(one.id),
            kind: one.kind,
            began: texts.clone(),
            texts,
            named: true,
            ..Self::default()
        })
    }

    /// The words above it.
    pub fn title(&self) -> String {
        match (&self.id, self.began.get(&Blank::Name)) {
            (Some(_), Some(name)) => format!("Change {name}"),
            _ if self.joins() => "Use an invitation".into(),
            _ => "Connect a provider".into(),
        }
    }

    /// What to know before somebody fills it in for the first time.
    pub fn intro(&self) -> Option<&'static str> {
        let words = if self.joins() { JOINS } else { FITS };
        self.id.is_none().then_some(words)
    }

    /// What to fill in.
    pub fn asks(&self) -> &'static [Asked] {
        match self.kind {
            Kind::Peer if self.joins() => &FRIEND,
            Kind::Peer => &SERVER,
            _ => &LOGIN,
        }
    }

    /// What stands in a field.
    pub fn text(&self, blank: Blank) -> &str {
        self.texts.get(&blank).map_or("", String::as_str)
    }

    /// What stands in an empty field.
    pub fn example(&self, asked: &Asked) -> &'static str {
        match asked.blank {
            // Nobody can see those that the server has.
            Blank::User | Blank::Password if self.id.is_some() => {
                "Stays as it is"
            }
            _ => asked.example,
        }
    }

    /// The words on the button that saves it.
    pub fn saves(&self) -> &'static str {
        match self.id {
            Some(_) => "Save",
            None if self.joins() => "Use it",
            None => "Connect",
        }
    }

    /// Whether the server can try it. It does not take the login that it has
    /// for that, because nobody can see where that would go.
    pub fn can_try(&self) -> bool {
        let is_there = |blank| self.word(blank).is_some();
        let has_login = is_there(Blank::User) && is_there(Blank::Password);
        // An invitation works once, so nobody can try it first.
        self.kind == Kind::Xtream && (self.id.is_none() || has_login)
    }

    /// What nobody has saved yet, if anything was typed.
    pub(crate) fn unsaved(&self) -> Option<String> {
        // Until somebody chooses a name, it follows the address.
        let typed = |texts: &BTreeMap<Blank, String>| {
            let all = texts.iter().map(|(blank, text)| (*blank, text.trim()));
            let typed = all.filter(|(blank, text)| {
                !text.is_empty() && (self.named || *blank != Blank::Name)
            });
            typed
                .map(|(blank, text)| (blank, text.to_owned()))
                .collect::<Vec<_>>()
        };
        let changed = typed(&self.texts) != typed(&self.began);
        changed.then(|| match self.began.get(&Blank::Name) {
            Some(name) => format!("What you changed about {name}"),
            None => "The new source".into(),
        })
    }

    /// Takes in what somebody typed. While it is being saved it takes
    /// nothing, because the form closes after that.
    pub fn edit(&mut self, Edit(blank, text): Edit) {
        if self.sending {
            return;
        }
        self.wrong = None;
        if !matches!(blank, Blank::Name | Blank::Streams) {
            // That was about another login.
            self.trying = false;
            self.works = None;
        }
        if blank == Blank::Name {
            self.named = !text.is_empty();
        }
        if blank == Blank::Address && !self.named {
            self.texts.insert(Blank::Name, host(&text).to_owned());
        }
        self.texts.insert(blank, text);
    }

    /// Has the server sign in there once, or says what is missing. The answer
    /// comes under this number, which no other form has.
    pub(crate) fn try_it(&mut self, number: u64) -> Option<Request> {
        if self.trying || !self.can_try() {
            return None;
        }
        let path = TRY.to_owned();
        let request = self.send(number, About::Trial, Method::Post, path)?;
        self.trying = true;
        self.works = None;
        Some(request)
    }

    /// Sends it to the server under this number, or says what is missing.
    pub(crate) fn save(&mut self, number: u64) -> Option<Request> {
        let (method, path) = match self.id {
            None if self.joins() => (Method::Post, ACCEPT.to_owned()),
            None => (Method::Post, ORIGINS.to_owned()),
            Some(id) => (Method::Put, ORIGIN.replace("{id}", &id.to_string())),
        };
        let about = match self.joins() {
            true => About::Join,
            false => About::Form,
        };
        let request = self.send(number, about, method, path)?;
        self.trying = false;
        self.sending = true;
        Some(request)
    }

    fn send(
        &mut self,
        number: u64,
        about: About,
        method: Method,
        path: String,
    ) -> Option<Request> {
        if self.sending {
            return None;
        }
        let body = match self.joins() {
            true => self.accepted().map(|one| serde_json::to_string(&one)),
            false => self.wanted().map(|one| serde_json::to_string(&one)),
        };
        let missing = body.as_ref().err();
        self.wrong = missing.map(|why| (MISSING, (*why).to_owned()));
        let body = body.ok()?.ok();
        self.number = number;
        Some(Request {
            ask: Ask::Source(number, about),
            method,
            path,
            body,
        })
    }

    /// Whether an answer is about what stands here now.
    pub(crate) fn expects(&self, number: u64) -> bool {
        (self.trying || self.sending) && self.number == number
    }

    /// Somebody tried it.
    pub(crate) fn tried(&mut self, answer: Result<Account, Trouble>) {
        match answer {
            Ok(account) => {
                self.trying = false;
                self.works = Some(account);
            }
            Err(trouble) => self.refused(trouble),
        }
    }

    /// The server does not take it, and says why.
    pub(crate) fn refused(&mut self, trouble: Trouble) {
        self.trying = false;
        self.sending = false;
        self.wrong = Some((REFUSED, trouble.message));
    }

    /// The user name or the password, as somebody typed it or as the link in
    /// the address has it.
    fn word(&self, blank: Blank) -> Option<String> {
        let typed = self.text(blank).trim();
        if !typed.is_empty() {
            return Some(typed.to_owned());
        }
        let name = if blank == Blank::User {
            "username"
        } else {
            "password"
        };
        said(self.text(Blank::Address), name)
    }

    fn accepted(&self) -> Result<Accepted, &'static str> {
        let text = |blank| self.text(blank).trim().to_owned();
        let accepted = Accepted {
            link: text(Blank::Invitation),
            name: text(Blank::Name),
            own_name: text(Blank::OwnName),
        };
        match (accepted.link.is_empty(), accepted.own_name.is_empty()) {
            (true, _) => Err("Enter the invitation"),
            (_, true) => Err("Say what this server is called"),
            (false, false) => Ok(accepted),
        }
    }

    fn wanted(&self) -> Result<WantedOrigin, &'static str> {
        let address = self.text(Blank::Address).trim();
        if address.is_empty() && self.kind == Kind::Xtream {
            return Err("Enter its address");
        }
        let words = [Blank::User, Blank::Password].map(|one| self.word(one));
        if self.id.is_none() && words.iter().any(Option::is_none) {
            return Err("Enter the user name and the password");
        }
        // A server that knows a login takes that one, and not what a new
        // link says. So it gets the words apart from the link.
        let [user, password] = words.map(Option::unwrap_or_default);
        let name = self.text(Blank::Name).trim();
        if name.is_empty() {
            return Err("Give it a name");
        }
        let streams = self.text(Blank::Streams).trim();
        let stream_limit = streams.parse::<u32>().ok();
        let stream_limit = stream_limit.filter(|limit| *limit > 0);
        if !streams.is_empty() && stream_limit.is_none() {
            return Err("Enter a number of streams, or leave that empty");
        }
        Ok(WantedOrigin {
            kind: self.kind,
            name: name.to_owned(),
            address: address.to_owned(),
            user,
            password,
            stream_limit,
            titles: None,
        })
    }
}

/// The name of the computer in a web address, to call a source by.
fn host(address: &str) -> &str {
    let address = address.trim();
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let place = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let place = place.rsplit_once('@').map_or(place, |(_, place)| place);
    place.split(':').next().unwrap_or_default()
}

/// What a link says after a name, as in `?username=anna`.
fn said(link: &str, name: &str) -> Option<String> {
    let (_, words) = link.split_once('?')?;
    let words = words.split('#').next()?;
    let mut pairs = words.split('&').filter_map(|pair| pair.split_once('='));
    let (_, word) = pairs.find(|(known, _)| *known == name)?;
    Some(plain(word.trim())).filter(|word| !word.is_empty())
}

/// Text as it was before it became a part of an address.
fn plain(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, more)) = rest.split_first() {
        let code = more.get(..2).filter(|_| *first == b'%');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        let code = code.and_then(|code| u8::from_str_radix(code, 16).ok());
        rest = if code.is_some() { &more[2..] } else { more };
        bytes.push(match (code, first) {
            (Some(byte), _) => byte,
            (None, b'+') => b' ',
            (None, byte) => *byte,
        });
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    fn typed(draft: &mut Draft, texts: &[(Blank, &str)]) {
        for (blank, text) in texts {
            draft.edit(Edit(*blank, (*text).into()));
        }
    }

    fn sent(request: &Request) -> WantedOrigin {
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap()
    }

    fn form(number: u64) -> Ask {
        Ask::Source(number, About::Form)
    }

    const LINK: &str = "http://tv.example.org:8080/get.php?username=anna\
                        &password=s%20e%2Bc&type=m3u_plus";

    #[test]
    fn the_link_of_a_provider_is_enough() {
        let mut draft = Draft::default();
        assert_eq!(draft.try_it(1), None);
        assert_eq!(draft.wrong.clone().unwrap().1, "Enter its address");
        typed(&mut draft, &[(Blank::Address, "tv.example.org:8080")]);
        assert_eq!(draft.save(1), None);
        let missing = "Enter the user name and the password";
        assert_eq!(draft.wrong.clone().unwrap().1, missing);
        typed(&mut draft, &[(Blank::Address, LINK)]);
        assert_eq!(draft.text(Blank::Name), "tv.example.org");
        let trial = draft.try_it(1).unwrap();
        assert_eq!((trial.method, &*trial.path), (Method::Post, TRY));
        let wanted = sent(&trial);
        assert_eq!((&*wanted.user, &*wanted.password), ("anna", "s e+c"));
        assert_eq!(wanted.stream_limit, None);
        assert_eq!(draft.try_it(2), None, "once is enough");

        // Another login makes the answer worthless, another name does not.
        typed(&mut draft, &[(Blank::Name, "Films"), (Blank::Streams, "1")]);
        assert!(draft.expects(1));
        draft.tried(Ok(sample::account()));
        assert!(draft.works.is_some());
        typed(&mut draft, &[(Blank::Password, "secret")]);
        assert_eq!(draft.works, None);
        typed(&mut draft, &[(Blank::Address, "http://a:b@other/tv?x#y")]);
        assert_eq!(draft.text(Blank::Name), "Films", "somebody chose it");
        assert_eq!(host(draft.text(Blank::Address)), "other");
        typed(
            &mut draft,
            &[(Blank::Address, LINK), (Blank::Streams, "no")],
        );
        assert_eq!(draft.save(2), None);
        typed(&mut draft, &[(Blank::Streams, "2")]);
        let save = draft.save(2).unwrap();
        assert_eq!((save.method, &*save.path), (Method::Post, ORIGINS));
        let wanted = sent(&save);
        assert_eq!((&*wanted.user, &*wanted.password), ("anna", "secret"));
        assert_eq!((&*wanted.name, wanted.stream_limit), ("Films", Some(2)));
        assert!(!format!("{draft:?}").contains("secret"));
        let edit = Edit(Blank::Password, "secret".into());
        assert!(!format!("{edit:?}").contains("secret"));
    }

    #[test]
    fn a_source_keeps_its_login_until_somebody_enters_another() {
        let one = sample::origins().remove(0);
        let mut draft = Draft::of(&one).unwrap();
        assert_eq!(draft.unsaved(), None);
        assert_eq!(draft.example(&draft.asks()[2]), "Stays as it is");
        assert!(!draft.can_try(), "the server would need the login for that");
        typed(&mut draft, &[(Blank::Streams, "1")]);
        let said = format!("What you changed about {}", one.name);
        assert_eq!(draft.unsaved(), Some(said));
        let save = draft.save(1).unwrap();
        assert_eq!(save.method, Method::Put);
        assert!(save.path.ends_with(&one.id.to_string()));
        let wanted = sent(&save);
        assert_eq!((&*wanted.user, &*wanted.password), ("", ""));
        assert_eq!(wanted.address, one.address);
        typed(&mut draft, &[(Blank::Name, "Other")]);
        assert_eq!(draft.text(Blank::Name), one.name, "that is on its way");

        // The words of a new link count, although the server knows others.
        let mut draft = Draft::of(&one).unwrap();
        typed(&mut draft, &[(Blank::Address, LINK)]);
        assert!(draft.can_try());
        assert_eq!(sent(&draft.save(1).unwrap()).password, "s e+c");

        let friend = Origin {
            kind: Kind::Peer,
            ..one
        };
        // A friend's server has no login, and nobody needs its address.
        let mut draft = Draft::of(&friend).unwrap();
        let asks = draft.asks().iter().map(|one| one.blank);
        assert_eq!(asks.collect::<Vec<_>>(), [Blank::Name, Blank::Streams]);
        assert!(!draft.can_try() && !draft.joins());
        typed(&mut draft, &[(Blank::Name, "Aunt Olive")]);
        let save = draft.save(1).unwrap();
        assert_eq!((save.method, &save.ask), (Method::Put, &form(1)));
        let wanted = sent(&save);
        assert_eq!((wanted.kind, &*wanted.address), (Kind::Peer, ""));
        assert_eq!(wanted.name, "Aunt Olive");
        assert_eq!(Draft::default().unsaved(), None);
    }

    #[test]
    fn a_friend_is_connected_with_an_invitation() {
        let mut draft = Draft::friend("attic");
        assert_eq!((draft.unsaved(), draft.can_try()), (None, false));
        assert_eq!(draft.save(1), None);
        assert_eq!(draft.wrong.clone().unwrap().1, "Enter the invitation");
        let link = " ferrex://share/v1/c2VjcmV0 ";
        typed(&mut draft, &[(Blank::Invitation, link)]);
        assert!(draft.unsaved().is_some());
        assert!(!format!("{draft:?}").contains("c2VjcmV0"));
        let save = draft.save(1).unwrap();
        assert_eq!((save.method, &*save.path), (Method::Post, ACCEPT));
        assert_eq!(save.ask, Ask::Source(1, About::Join));
        let body = save.body.as_deref().unwrap();
        let sent: Accepted = serde_json::from_str(body).unwrap();
        assert_eq!((&*sent.link, &*sent.own_name), (link.trim(), "attic"));
        assert_eq!(sent.name, "", "it has a name of its own");
    }
}
