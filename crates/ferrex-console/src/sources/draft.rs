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

/// The name that somebody gives a source.
const NAME: Asked = Asked {
    blank: Blank::Name,
    name: "Name",
    example: "",
    help: "What you call it here",
};
/// How much of it this server may use.
const STREAMS: Asked = Asked {
    blank: Blank::Streams,
    name: "Streams at once",
    example: "As many as it allows",
    help: "Set fewer if you also watch in another app",
};

/// What a provider needs.
const LOGIN: [Asked; 5] = [
    Asked {
        blank: Blank::Address,
        name: "Address",
        example: "http://tv.example.org:8080",
        help: "Or the whole link that your provider gave you",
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
    NAME,
    STREAMS,
];

/// What a provider needs that no longer takes the old ones.
const AGAIN: [Asked; 2] = [
    Asked {
        blank: Blank::User,
        name: "User name",
        example: "As before",
        help: "Leave it empty if it is the same",
    },
    Asked {
        blank: Blank::Password,
        name: "Password",
        example: "The new one",
        help: "Nobody can see it again once it is saved",
    },
];

/// What the bar below another login says.
pub const RETRY: &str = "Try it with the new password";

/// What a friend's server needs.
const FRIEND: [Asked; 3] = [
    Asked {
        blank: Blank::Invitation,
        name: "Invitation",
        example: "ferrex://share/v1/...",
        help: "The whole link that they sent you. It works once",
    },
    Asked {
        blank: Blank::OwnName,
        name: "Name of this server",
        example: "",
        help: "They see it when this server asks to get in",
    },
    Asked {
        blank: Blank::Name,
        name: "Name of their server",
        example: "The one that it has",
        help: "What you call it here",
    },
];

/// What somebody can change about a friend's server that is there.
const SERVER: [Asked; 2] = [NAME, STREAMS];

/// The kinds of source to choose from: whether it is a friend's server, and
/// what to call that.
pub const KINDS: [(bool, &str); 2] =
    [(false, "Provider"), (true, "Friend\u{2019}s server")];

/// What to know about a provider, as headings with texts below each.
const PROVIDER: [(&str, &[&str]); 2] = [
    (
        "Which providers work",
        &[
            "Those that give you an address, a user name and a password. This \
           is often called Xtream Codes.",
        ],
    ),
    (
        "What Ferrex does with it",
        &[
            "It asks for the list of titles once a day, and for a film only \
             while somebody watches it.",
            "Your password stays on this server. No app and no friend ever \
             gets it.",
        ],
    ),
];
/// The same about a friend's server.
const INVITED: [(&str, &[&str]); 2] = [
    (
        "How it goes",
        &[
            "They share titles on their server, and send you the link.",
            "Once you have used it, both of you see six digits. If they are \
             the same, they let you in.",
        ],
    ),
    (
        "What they learn",
        &[
            "What is watched from their server, and how often. Not who it is: \
           they see made-up names.",
        ],
    ),
];
/// The same while somebody changes one.
const STAYS: [(&str, &[&str]); 1] = [(
    "What stays as it is",
    &["Its rules, what you chose yourself, and what people have watched."],
)];

/// The place on the page that says what came of it, by its name there.
pub const ANSWER: &str = "source:answer";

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
    /// Whether it only asks for another login, because the one that is there
    /// no longer works.
    again: bool,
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
    /// Whether nobody has been led yet to what is right or wrong with it.
    is_news: bool,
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
            again: false,
            texts: BTreeMap::new(),
            named: false,
            works: None,
            wrong: None,
            trying: false,
            sending: false,
            number: 0,
            is_news: false,
            began: BTreeMap::new(),
        }
    }
}

impl Draft {
    /// A friend's server, whose owner has sent an invitation. Nobody has
    /// typed what this server is called.
    pub(crate) fn friend(own_name: &str) -> Self {
        let mut draft = Self::default();
        draft.turn(true, own_name);
        draft
    }

    /// Another login for one that refuses the old one.
    pub(crate) fn again(one: &Origin) -> Option<Self> {
        let draft = Self::of(one).filter(|_| one.refuses_login())?;
        Some(Self {
            again: true,
            ..draft
        })
    }

    /// Whether it uses an invitation.
    pub fn joins(&self) -> bool {
        self.kind == Kind::Peer && self.id.is_none()
    }

    /// Whether somebody can still say what kind of source it is.
    pub fn is_new(&self) -> bool {
        self.id.is_none()
    }

    /// Turns a new one into a friend's server, or back into a provider. What
    /// somebody typed for the other one waits.
    pub(crate) fn turn(&mut self, joins: bool, own_name: &str) {
        if !self.is_new() || self.sending || joins == self.joins() {
            return;
        }
        self.kind = if joins { Kind::Peer } else { Kind::Xtream };
        for texts in [&mut self.texts, &mut self.began] {
            let name = texts.entry(Blank::OwnName);
            name.or_insert_with(|| own_name.to_owned());
        }
        if !self.named {
            // That is the address of a provider.
            let name = host(self.text(Blank::Address)).to_owned();
            let name = if joins { String::new() } else { name };
            self.texts.insert(Blank::Name, name);
        }
        (self.trying, self.works, self.wrong) = (false, None, None);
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

    /// The words above it, and the line below them.
    pub fn title(&self) -> (String, &'static str) {
        match self.began.get(&Blank::Name).filter(|_| self.id.is_some()) {
            Some(name) => (
                format!("Change {name}"),
                match self.kind {
                    Kind::Peer => "Friend\u{2019}s server",
                    _ => "Provider",
                },
            ),
            None => (
                "Add a source".into(),
                "Its titles can come into your libraries. Which ones, you \
                 choose afterwards.",
            ),
        }
    }

    /// What is good to know, as headings with texts below each.
    pub fn about(&self) -> &'static [(&'static str, &'static [&'static str])] {
        match (self.id, self.joins()) {
            (Some(_), _) => &STAYS,
            (None, true) => &INVITED,
            (None, false) => &PROVIDER,
        }
    }

    /// What the bar below it says while nothing is wrong.
    pub fn note(&self) -> &'static str {
        match self.id {
            None if self.joins() => "They have to let you in after that.",
            None => "Nothing comes in yet.",
            Some(_) if self.again => {
                "Your films, and what people have watched, stay as they are."
            }
            Some(_) if self.unsaved().is_some() => "Not saved yet.",
            Some(_) => "Nothing is changed yet.",
        }
    }

    /// What to fill in.
    pub fn asks(&self) -> &'static [Asked] {
        match self.kind {
            _ if self.again => &AGAIN,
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
            Blank::User | Blank::Password
                if self.id.is_some() && !self.again =>
            {
                "Stays as it is"
            }
            _ => asked.example,
        }
    }

    /// The words on the button that saves it.
    pub fn saves(&self) -> &'static str {
        match self.id {
            Some(_) if self.again => "Try and save",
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
        let is_known = self.id.is_none() || has_login;
        self.kind == Kind::Xtream && is_known && !self.again
    }

    /// Whether there is anything to save. A new one says itself what it lacks.
    pub fn can_save(&self) -> bool {
        self.is_new() || self.again || self.unsaved().is_some()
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
        let name = self.began.get(&Blank::Name);
        changed.then(|| match name.filter(|_| self.id.is_some()) {
            Some(name) if self.again => format!("The new password of {name}"),
            Some(name) => format!("What you changed about {name}"),
            None => "The new source".into(),
        })
    }

    /// One more or fewer, in a field that takes a number. An empty one is
    /// without a limit.
    pub fn step(&self, blank: Blank, by: i32) -> Edit {
        let now = self.text(blank).trim().parse::<i64>().unwrap_or_default();
        let text = match now.saturating_add(by.into()) {
            ..=0 => String::new(),
            some => some.to_string(),
        };
        Edit(blank, text)
    }

    /// Takes in what somebody typed. While it is being saved it takes
    /// nothing, because the form closes after that.
    pub fn edit(&mut self, Edit(blank, mut text): Edit) {
        if self.sending {
            return;
        }
        self.wrong = None;
        // Whoever types a link by hand comes to its end first.
        let is_pasted = added(self.text(blank), &text) > 1;
        if blank == Blank::Address
            && is_pasted
            && let Some([user, password]) = login(&text)
        {
            // Nobody should read the password over a shoulder.
            text = place(&text).to_owned();
            self.texts.insert(Blank::User, user);
            self.texts.insert(Blank::Password, password);
        }
        if !matches!(blank, Blank::Name | Blank::Streams) {
            // That was about another login.
            self.trying = false;
            self.works = None;
        }
        if blank == Blank::Name {
            self.named = !text.is_empty();
        }
        if blank == Blank::Address && !self.named && !self.joins() {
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
        if !self.can_save() {
            return None;
        }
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
        self.is_news = self.wrong.is_some();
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
                self.is_news = true;
            }
            Err(trouble) => self.refused(trouble),
        }
    }

    /// The server does not take it, and says why. That counts more than what
    /// came of a try before.
    pub(crate) fn refused(&mut self, trouble: Trouble) {
        self.trying = false;
        self.sending = false;
        self.works = None;
        self.wrong = Some((REFUSED, trouble.message));
        self.is_news = true;
    }

    /// Whether it says something that nobody has been led to yet. That is
    /// true once.
    pub(crate) fn has_news(&mut self) -> bool {
        std::mem::take(&mut self.is_news)
    }

    /// The user name or the password, as somebody typed it or as the link in
    /// the address has it.
    fn word(&self, blank: Blank) -> Option<String> {
        let typed = self.text(blank).trim();
        if !typed.is_empty() {
            return Some(typed.to_owned());
        }
        let name = if blank == Blank::User { USER } else { PASSWORD };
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
        if self.again && words.iter().all(Option::is_none) {
            return Err("Enter the new password");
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
            titles: self.works.as_ref().and_then(|works| {
                let all = [works.films, works.series];
                all.into_iter().flatten().reduce(|one, more| one + more)
            }),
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

/// How many letters somebody has put in between, where there were others.
fn added(before: &str, now: &str) -> usize {
    let same = |(one, other): &(char, char)| one == other;
    let (long, was) = (now.chars().count(), before.chars().count());
    let begins = before.chars().zip(now.chars()).take_while(same).count();
    let ends = before.chars().rev().zip(now.chars().rev());
    let ends = ends.take_while(same).count().min(long.min(was) - begins);
    long - begins - ends
}

/// The name of a user in a link, and the one of their password.
const USER: &str = "username";
const PASSWORD: &str = "password";

/// The user name and the password, if a link has both.
fn login(link: &str) -> Option<[String; 2]> {
    Some([said(link, USER)?, said(link, PASSWORD)?])
}

/// Where a link leads, without the page that it asks there and the words
/// for that.
fn place(link: &str) -> &str {
    let place = link.trim().split(['?', '#']).next().unwrap_or_default();
    let folder = place.rsplit_once('/');
    let folder = folder.filter(|(_, page)| page.ends_with(".php"));
    let place = folder.map_or(place, |(folder, _)| folder);
    place.trim_end_matches('/')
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
        let words = [Blank::Address, Blank::User, Blank::Password];
        let words = words.map(|blank| draft.text(blank).to_owned());
        assert_eq!(words, ["http://tv.example.org:8080", "anna", "s e+c"]);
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
            &[
                (Blank::Address, LINK),
                (Blank::Password, "secret"),
                (Blank::Streams, "no"),
            ],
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
    fn a_link_is_taken_apart_once_it_is_all_there() {
        let mut draft = Draft::default();
        for (at, _) in LINK.char_indices().skip(1) {
            typed(&mut draft, &[(Blank::Address, &LINK[..at])]);
        }
        typed(&mut draft, &[(Blank::Address, LINK)]);
        assert_eq!(draft.text(Blank::Address), LINK, "somebody types it");
        assert_eq!(draft.text(Blank::Password), "");
        let wanted = sent(&draft.save(1).unwrap());
        assert_eq!((&*wanted.user, &*wanted.password), ("anna", "s e+c"));

        // What came last counts, and a link without both is an address.
        let mut draft = Draft::default();
        typed(&mut draft, &[(Blank::User, "bob"), (Blank::Password, "x")]);
        let plain = "https://example.org/tv/get.php?username=anna";
        typed(&mut draft, &[(Blank::Address, plain)]);
        assert_eq!(draft.text(Blank::Address), plain);
        assert_eq!(draft.text(Blank::User), "bob");
        let whole = format!("{plain}&password=y#top");
        typed(&mut draft, &[(Blank::Address, &whole)]);
        assert_eq!(draft.text(Blank::Address), "https://example.org/tv");
        let words = [Blank::User, Blank::Password];
        assert_eq!(words.map(|blank| draft.text(blank)), ["anna", "y"]);
        assert_eq!(added("abc", "abxc"), 1);
        assert_eq!(added("aa", "aaaa"), 2);
        assert_eq!(added("abc", ""), 0);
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
            ..one.clone()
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

        // One that refuses its login asks for that alone.
        assert!(Draft::again(&one).is_none(), "it works");
        let refuses = Origin {
            trouble: Some(crate::origins::Trouble {
                code: "source-sign-in".into(),
                why: String::new(),
                since: "2026-12-24T15:40:00Z".into(),
            }),
            ..one.clone()
        };
        let mut draft = Draft::again(&refuses).unwrap();
        let asks = draft.asks().iter().map(|one| one.blank);
        assert_eq!(asks.collect::<Vec<_>>(), [Blank::User, Blank::Password]);
        assert_eq!((draft.unsaved(), draft.save(1)), (None, None));
        assert_eq!(draft.wrong.clone().unwrap().1, "Enter the new password");
        typed(&mut draft, &[(Blank::Password, "another")]);
        assert!(draft.unsaved().is_some() && !draft.can_try());
        let save = draft.save(1).unwrap();
        assert!(save.path.ends_with(&one.id.to_string()));
        let wanted = sent(&save);
        assert_eq!((&*wanted.user, &*wanted.password), ("", "another"));
        assert_eq!((wanted.name, wanted.address), (one.name, one.address));
    }

    #[test]
    fn a_new_source_can_become_a_friend_and_back() {
        let mut draft = Draft::default();
        typed(&mut draft, &[(Blank::Address, LINK)]);
        draft.turn(true, "attic");
        assert!(draft.joins());
        assert_eq!(draft.text(Blank::OwnName), "attic");
        assert_eq!(draft.text(Blank::Name), "", "it has a name of its own");
        assert!(draft.unsaved().is_some(), "the address waits");
        draft.turn(false, "attic");
        assert_eq!(draft.text(Blank::Address), "http://tv.example.org:8080");
        assert_eq!(draft.text(Blank::Name), "tv.example.org");
        typed(&mut draft, &[(Blank::Name, "Films")]);
        draft.turn(true, "attic");
        assert_eq!(draft.text(Blank::Name), "Films", "somebody chose it");

        // What somebody has counted tells how long the first look takes.
        draft.turn(false, "attic");
        draft.try_it(1).unwrap();
        draft.tried(Ok(sample::account()));
        let works = sample::account();
        let all = works.films.unwrap() + works.series.unwrap();
        assert_eq!(sent(&draft.save(2).unwrap()).titles, Some(all));
    }

    #[test]
    fn a_refusal_counts_more_than_a_try() {
        let mut draft = Draft::default();
        typed(&mut draft, &[(Blank::Address, LINK)]);
        draft.try_it(1).unwrap();
        assert!(!draft.has_news(), "nobody has answered yet");
        draft.tried(Ok(sample::account()));
        assert!(draft.has_news() && !draft.has_news(), "once is enough");
        draft.save(2).unwrap();
        draft.refused(Trouble {
            status: Some(422),
            message: "It is there already".into(),
            body: String::new(),
        });
        assert_eq!(draft.works, None);
        assert_eq!(draft.wrong.clone().unwrap().1, "It is there already");
        assert!(draft.has_news());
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
