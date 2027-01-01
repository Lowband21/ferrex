//! What somebody types about something that they connect, or change.

use super::{
    By, CUT_OFF, Connections, Folder, KEY, KEYS, May, PROGRAM, PROGRAMS, Part,
    REACH, Sight, TARGET, TARGETS, TRY_PROGRAM, TRY_TARGET, Trial, VISIT,
    Visit, WantedKey, WantedProgram, WantedTarget, Wish,
};
use crate::{
    ask::{Ask, Method, Request, Trouble},
    libraries::Libraries,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    mem,
};

/// A field to fill in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Blank {
    /// What to call it.
    Name,
    /// Where it is.
    Address,
    /// The key that opens a program.
    Key,
    /// Where a program finds this server.
    Reach,
    /// Who signs in.
    User,
    /// A password or a token.
    Password,
    /// Whom an email is from.
    From,
    /// Whom an email goes to.
    To,
}

/// Who has a program send its messages to this server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Way {
    /// The server enters itself in the settings of the program.
    #[default]
    Ferrex,
    /// Somebody enters an address there.
    Hand,
}

impl Way {
    /// Those to choose from.
    pub const ALL: [Self; 2] = [Self::Ferrex, Self::Hand];

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Ferrex => "By Ferrex",
            Self::Hand => "By hand",
        }
    }

    /// Which programs it is for and what happens then, in a few sentences.
    pub fn help(self) -> &'static str {
        match self {
            Self::Ferrex => {
                "For a program that has an API key in its settings. With the \
                 key, Ferrex enters itself there and hears of every new file. \
                 If yours does not allow that, Look says so"
            }
            Self::Hand => {
                "For all other programs, and for scripts. You get an address \
                 and enter it in the program, where it can send a message \
                 about a new file. Its settings may call that a webhook"
            }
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
    /// Where to find it, if that is not plain.
    pub help: &'static str,
}

const fn ask(
    blank: Blank,
    name: &'static str,
    example: &'static str,
    help: &'static str,
) -> Asked {
    Asked {
        blank,
        name,
        example,
        help,
    }
}

impl Blank {
    /// Whether nobody should read it over a shoulder.
    pub fn is_secret(self) -> bool {
        matches!(self, Self::Key | Self::Password)
    }

    /// Its name for the keyboard and for screen readers.
    pub fn id(self) -> &'static str {
        match self {
            Self::Name => "connection-name",
            Self::Address => "connection-address",
            Self::Key => "connection-key",
            Self::Reach => "connection-reach",
            Self::User => "connection-user",
            Self::Password => "connection-password",
            Self::From => "connection-from",
            Self::To => "connection-to",
        }
    }
}

const NAME: Asked = ask(Blank::Name, "Name", "", "");
const USER: Asked = ask(Blank::User, "Signs in as", "", "");

const PROGRAM_ASKS: &[Asked] = &[
    ask(
        Blank::Address,
        "Address",
        "http://nas:8080",
        "As you open it in your browser",
    ),
    ask(
        Blank::Key,
        "API key",
        "",
        "In the settings of the program, often under General",
    ),
];
const TELLS_AT: Asked = ask(
    Blank::Reach,
    REACH,
    "",
    "It tells Ferrex there what it has downloaded. Leave this empty unless \
     connecting fails",
);
/// The same for a program that nobody can ask whether it gets through.
const LEADS_TO: Asked = ask(
    Blank::Reach,
    REACH,
    "",
    "The address begins like this. Leave it empty unless the program needs \
     another way to this server",
);
const BY_HAND: &[Asked] = &[
    ask(
        Blank::Name,
        "Name",
        "",
        "What you call the program or the script",
    ),
    LEADS_TO,
];
const NTFY: &[Asked] = &[
    ask(
        Blank::Address,
        "Topic",
        "https://ntfy.sh/your-topic",
        "A topic is a name that you make up and subscribe to in the ntfy app. \
         Whoever knows it can read along",
    ),
    USER,
    ask(
        Blank::Password,
        "Password or token",
        "",
        "Only if the topic asks for one",
    ),
];
const DISCORD: &[Asked] = &[ask(
    Blank::Address,
    "Address of the webhook",
    "https://discord.com/api/webhooks/...",
    "In the settings of a channel, open Integrations, then Webhooks. Make one \
     there and copy its address",
)];
const EMAIL: &[Asked] = &[
    ask(
        Blank::Address,
        "Mail server",
        "mail.example.org:587",
        "The one for outgoing mail. Your provider calls it SMTP",
    ),
    USER,
    ask(
        Blank::Password,
        "Password",
        "",
        "Many providers want one that you make for a single app",
    ),
    ask(Blank::From, "From", "ferrex@example.org", ""),
    ask(Blank::To, "To", "anna@example.org, ben@example.org", ""),
];
const WEBHOOK: &[Asked] = &[
    ask(
        Blank::Address,
        "Address",
        "http://nas:8123/api/webhook/...",
        "Ferrex sends JSON there with POST",
    ),
    USER,
    ask(
        Blank::Password,
        "Password or token",
        "",
        "Without a name it goes along as a token",
    ),
];

impl By {
    /// What it has to know, and nothing else.
    fn asks(self) -> &'static [Asked] {
        match self {
            Self::Ntfy | Self::Unknown => NTFY,
            Self::Discord => DISCORD,
            Self::Email => EMAIL,
            Self::Webhook => WEBHOOK,
        }
    }

    /// What such a place is mostly called.
    fn name(self) -> &'static str {
        match self {
            Self::Ntfy | Self::Unknown => "Phone",
            by => by.title(),
        }
    }
}

impl Part {
    /// Where one is added, or changed once it `is_there`.
    pub(crate) fn saved_at(self, is_there: bool) -> (Method, &'static str) {
        match (self, is_there) {
            (Self::Program, false) => (Method::Post, PROGRAMS),
            (Self::Program, true) => (Method::Put, PROGRAM),
            (Self::Target, false) => (Method::Post, TARGETS),
            (Self::Target, true) => (Method::Put, TARGET),
            (Self::Key | Self::Unknown, _) => (Method::Post, KEYS),
        }
    }

    /// Where the server finds out whether one works, before it is saved or
    /// once it `is_there`.
    pub(crate) fn tried_at(self, is_there: bool) -> Option<&'static str> {
        match self {
            Self::Program if is_there => Some(TRY_PROGRAM),
            Self::Program => Some(VISIT),
            Self::Target => Some(TRY_TARGET),
            Self::Key | Self::Unknown => None,
        }
    }

    /// Where one is deleted.
    pub(crate) fn ended_at(self) -> &'static str {
        match self {
            Self::Program => PROGRAM,
            Self::Target => TARGET,
            Self::Key | Self::Unknown => KEY,
        }
    }
}

/// A test is on its way.
pub const SENT: &str = "The test is sent. See whether it arrives";
/// Somebody forgot something.
const MISSING: &str = "Something is missing";
/// The server says why.
const REFUSED: &str = "It does not work yet";

/// What somebody types about a connection, a new one or one that is there.
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    /// What kind of connection it is.
    pub part: Part,
    /// Its id, unless it is a new one.
    pub id: Option<String>,
    texts: BTreeMap<Blank, String>,
    /// What was typed for other ways to get messages there.
    aside: HashMap<By, BTreeMap<Blank, String>>,
    /// Whether somebody chose the name. Until then it follows the rest.
    named: bool,
    /// How messages get there.
    pub by: By,
    /// What it hears of.
    pub wants: BTreeSet<Wish>,
    /// What a key opens.
    pub may: May,
    /// Who sets a program up.
    pub way: Way,
    /// Whether it is about nothing but a new address for the program.
    renews: bool,
    /// Whether the password that the server has stays. Nothing if it has none.
    kept: Option<bool>,
    /// Whether it belongs to a name.
    of_a_name: bool,
    /// Where a program finds this server, as far as the server knows, or an
    /// example.
    place: String,
    /// What is known of the program, from the server or from a look at it.
    pub found: Option<Sight>,
    /// What its folders were called here before somebody typed that.
    places: BTreeMap<String, Option<String>>,
    /// Whether the program has just answered.
    pub answered: bool,
    /// What was just made and can be seen only once, each with its name.
    pub made: Vec<(&'static str, String)>,
    /// Whether a test has arrived.
    pub arrived: bool,
    /// What is wrong, and why or what to do.
    pub wrong: Option<(&'static str, String)>,
    /// The field that puts it right, if it is only one.
    pub mends: Option<Blank>,
    /// Whether nobody has been led there yet.
    leads: bool,
    /// Whether it is being tried.
    pub trying: bool,
    /// Whether it is on its way to the server.
    pub sending: bool,
    /// Tells the answer to what was sent last from all others.
    number: u64,
    /// What this began with.
    began: Began,
}

/// What somebody can change about a connection, as it was at first.
#[derive(Clone, Default, PartialEq, Eq)]
struct Began {
    texts: BTreeMap<Blank, String>,
    by: By,
    wants: BTreeSet<Wish>,
    kept: Option<bool>,
}

impl std::fmt::Debug for Draft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Some of the texts are secret.
        f.debug_struct("Draft")
            .field("part", &self.part)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Something that changes a [`Draft`].
#[derive(Clone, PartialEq, Eq)]
pub enum Edit {
    /// Something was typed into a field.
    Text(Blank, String),
    /// What a folder of the program is called here.
    Folder(String, String),
    /// How messages get there.
    By(By),
    /// Who sets a program up.
    Way(Way),
    /// Whether the password that the server has stays.
    Keep(bool),
    /// Whether it hears of something.
    Wish(Wish, bool),
    /// What a key opens.
    May(May),
}

impl std::fmt::Debug for Edit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // One of them can be a password.
        f.write_str("Edit")
    }
}

impl Draft {
    /// Something new.
    pub fn new(part: Part) -> Self {
        let by = By::default();
        let mut draft = Self {
            part,
            id: None,
            texts: BTreeMap::new(),
            aside: HashMap::new(),
            named: false,
            by,
            // Nobody has to hear of every film.
            wants: [Wish::Needs, Wish::Well, Wish::Device].into(),
            may: May::Look,
            way: Way::default(),
            renews: false,
            kept: None,
            of_a_name: false,
            place: String::new(),
            found: None,
            places: BTreeMap::new(),
            answered: false,
            made: Vec::new(),
            arrived: false,
            wrong: None,
            mends: None,
            leads: false,
            trying: false,
            sending: false,
            number: 0,
            began: Began::default(),
        };
        if part == Part::Target {
            draft.texts.insert(Blank::Name, by.name().into());
        }
        draft.begin()
    }

    /// Remembers how it is now, to know later what somebody changed.
    fn begin(mut self) -> Self {
        self.began = Began {
            texts: self.texts.clone(),
            by: self.by,
            wants: self.wants.clone(),
            kept: self.kept,
        };
        self
    }

    /// Something that is there. A key cannot be changed.
    pub fn of(all: &Connections, part: Part, id: &str) -> Option<Self> {
        let mut draft = Self::new(part);
        let texts = match part {
            Part::Program => {
                let one = all.program(id)?;
                draft.place.clone_from(&one.reach);
                let sight = || Sight {
                    brings: one.brings.clone(),
                    name: one.name.clone(),
                    version: one.version.clone().unwrap_or_default(),
                    address: one.address.clone(),
                    reach: one.reach.clone(),
                    folders: one.folders.clone(),
                    hidden: one.hidden,
                };
                let mut is_known = true;
                if one.is_by_hand() {
                    draft.way = Way::Hand;
                    // Nobody has to look at it to know that it has none.
                    is_known = one.folders.len() + one.hidden > 0;
                }
                draft.found = is_known.then(sight);
                vec![
                    (Blank::Name, one.name.clone()),
                    (Blank::Address, one.address.clone()),
                ]
            }
            Part::Target => {
                let one = all.target(id)?;
                draft.by = one.by;
                draft.wants = one.wants.iter().copied().collect();
                draft.kept = one.has_password.then_some(true);
                draft.of_a_name = !one.user.is_empty();
                vec![
                    (Blank::Name, one.name.clone()),
                    (Blank::Address, one.address.clone()),
                    (Blank::User, one.user.clone()),
                    (Blank::From, one.from.clone()),
                    (Blank::To, one.to.join(", ")),
                ]
            }
            Part::Key | Part::Unknown => return None,
        };
        draft.id = Some(id.to_owned());
        draft.texts = texts.into_iter().collect();
        draft.named = true;
        Some(draft.begin())
    }

    /// A new address for a program that somebody connected by hand.
    pub fn renewed(all: &Connections, id: &str) -> Option<Self> {
        let mut draft = Self::of(all, Part::Program, id)?;
        draft.found = None;
        draft.renews = true;
        Some(draft)
    }

    /// What to fill in first.
    pub fn asks(&self) -> &'static [Asked] {
        match (self.part, self.way) {
            (Part::Program, Way::Ferrex) => PROGRAM_ASKS,
            (Part::Program, Way::Hand) if self.renews => &[LEADS_TO],
            (Part::Program, Way::Hand) if self.id.is_some() => &[NAME],
            (Part::Program, Way::Hand) => BY_HAND,
            (Part::Target, _) => self.by.asks(),
            (Part::Key | Part::Unknown, _) => &[NAME],
        }
    }

    /// What can be filled in after that. Mostly it is there already.
    pub fn asks_more(&self) -> &'static [Asked] {
        match (self.part, self.way) {
            (Part::Program, Way::Ferrex) if self.found.is_some() => {
                &[NAME, TELLS_AT]
            }
            (Part::Target, _) => &[NAME],
            _ => &[],
        }
    }

    /// What stands in a field.
    pub fn text(&self, blank: Blank) -> &str {
        self.texts.get(&blank).map_or("", String::as_str)
    }

    /// Whether the password that the server has goes with its name.
    fn is_left(&self) -> bool {
        self.of_a_name && self.text(Blank::User).trim().is_empty()
    }

    /// Whether the password that the server has stays, if it has one.
    fn keeps(&self) -> Option<bool> {
        self.kept.map(|kept| kept && !self.is_left())
    }

    /// What stands in an empty field.
    pub fn example(&self, asked: &Asked) -> &str {
        // Nobody can see the one that the server has.
        let kept = "Stays as it is";
        match (asked.blank, self.keeps()) {
            (Blank::Key, _) if self.id.is_some() => kept,
            (Blank::Password, Some(true)) => kept,
            (Blank::Password, Some(false)) => "Goes when you save",
            // Ferrex takes this one first, so nobody has to enter it.
            (Blank::Reach, _) => &self.place,
            _ => asked.example,
        }
    }

    /// The words on a button beside a field, and what it does. A password
    /// that nobody can see cannot be taken away by typing.
    pub fn offers(&self, blank: Blank) -> Option<(&'static str, Edit)> {
        let offer = match self.kept? {
            true => ("Remove the password", Edit::Keep(false)),
            false => ("Keep the password", Edit::Keep(true)),
        };
        let here = blank == Blank::Password && self.text(blank).is_empty();
        (here && !self.is_left()).then_some(offer)
    }

    /// Whether the program has to be looked at before it can be saved.
    pub fn needs_a_look(&self) -> bool {
        let looks = self.part == Part::Program && self.way == Way::Ferrex;
        looks && self.found.is_none()
    }

    /// Whether somebody should see where a program finds this server.
    pub(crate) fn needs_a_place(&self) -> bool {
        let by_hand = self.part == Part::Program && self.way == Way::Hand;
        by_hand && self.place.is_empty()
    }

    /// Whether saving it makes something that can be seen only once.
    pub fn makes(&self) -> bool {
        match (self.part, self.way) {
            (Part::Program, Way::Hand) => self.id.is_none() || self.renews,
            (Part::Program, Way::Ferrex) | (Part::Target, _) => false,
            (Part::Key | Part::Unknown, _) => true,
        }
    }

    /// The words on the button that saves it.
    pub fn saves(&self) -> &'static str {
        match self.part {
            Part::Program if self.renews => "Make a new address",
            Part::Program if self.makes() => "Make the address",
            Part::Program if self.id.is_none() => "Connect",
            Part::Program | Part::Target => "Save",
            Part::Key | Part::Unknown => "Make the key",
        }
    }

    /// The words on the button that tries it before.
    pub fn tries(&self) -> Option<&'static str> {
        match (self.part, self.way) {
            (Part::Program, Way::Ferrex) => Some("Look"),
            // Nobody can ask it anything.
            (Part::Program, Way::Hand) => None,
            (part, _) => part.tries(),
        }
    }

    /// What somebody has to know about something that can be seen only once,
    /// before and after it is made.
    pub fn once(&self) -> &'static str {
        match (self.part, self.made.is_empty()) {
            (Part::Program, true) if self.renews => {
                "The old address stops working at once. You see the new one \
                 once, right after it is made."
            }
            (Part::Program, true) => {
                "You see the address once, right after it is made. Nobody \
                 can look it up later."
            }
            (Part::Program, false) => {
                "Enter the address in the settings of the program now, often \
                 under Webhook or Notifications. Nobody can see it again, not \
                 even you. If the program asks for a method, choose POST. Its \
                 message has to name the new file or its folder, with the \
                 whole path."
            }
            (_, true) => {
                "You see the key once, right after it is made. Nobody can \
                 look it up later."
            }
            (_, false) => {
                "Copy it into the other program now. Nobody can see it \
                 again, not even you."
            }
        }
    }

    /// The words above it.
    pub fn title(&self) -> String {
        let name = self.text(Blank::Name);
        match (&self.id, self.part) {
            (Some(_), _) if self.renews => format!("New address for {name}"),
            (Some(_), _) => format!("Change {name}"),
            (None, Part::Program) => "Connect a program".into(),
            (None, Part::Target) => "New place for messages".into(),
            (None, Part::Key | Part::Unknown) => "New key".into(),
        }
    }

    /// What nobody has saved yet, if anything was typed or chosen.
    pub(crate) fn unsaved(&self) -> Option<String> {
        let was = &self.began;
        // Until somebody chooses a name, it follows the rest.
        let typed = |texts: &BTreeMap<Blank, String>| {
            let all = texts.iter().map(|(blank, text)| (*blank, text));
            let all = all.map(|(blank, text)| (blank, text.trim().to_owned()));
            let typed = all.filter(|(blank, text)| {
                !text.is_empty() && (self.named || *blank != Blank::Name)
            });
            typed.collect::<Vec<_>>()
        };
        let called = |here: &Option<String>| {
            let here = here.as_deref().unwrap_or_default();
            here.trim().to_owned()
        };
        let mut folders = self.found.iter().flat_map(|found| &found.folders);
        let moved = folders.any(|one| {
            let was = self.places.get(&one.there);
            was.is_some_and(|was| called(was) != called(&one.here))
        });
        let is_new = self.id.is_none();
        let changed = moved
            || typed(&self.texts) != typed(&was.texts)
            || self.aside.values().any(|texts| !typed(texts).is_empty())
            || self.wants != was.wants
            || !is_new && (self.by, self.kept) != (was.by, was.kept);
        changed.then(|| match (is_new, self.part) {
            (false, _) if self.renews => "The new address".into(),
            (false, _) => {
                let name = was.texts.get(&Blank::Name);
                let name = name.map_or("", String::as_str);
                format!("What you changed about {name}")
            }
            (true, Part::Program) => "The new program".into(),
            (true, Part::Target) => "The new place for messages".into(),
            (true, Part::Key | Part::Unknown) => "The new key".into(),
        })
    }

    /// Takes in what somebody typed or chose. The libraries tell where a
    /// folder belongs. While it is being saved it takes nothing, because the
    /// form closes after that.
    pub fn edit(&mut self, edit: Edit, libraries: Option<&Libraries>) {
        if self.sending {
            return;
        }
        self.wrong = None;
        self.mends = None;
        self.arrived = false;
        // Whatever is on its way was about something else, unless it only
        // says where this server is.
        self.trying &= self.way == Way::Hand && !matches!(edit, Edit::Way(_));
        match edit {
            Edit::Text(blank, text) => {
                if matches!(blank, Blank::Address | Blank::Key) {
                    self.forget_folders();
                }
                if blank == Blank::Name {
                    self.named = !text.is_empty();
                }
                self.texts.insert(blank, text);
            }
            Edit::Folder(there, here) => {
                let folders = self.found.iter_mut().flat_map(|found| {
                    found.folders.iter_mut().filter(|one| one.there == there)
                });
                for folder in folders {
                    let known = libraries.and_then(|all| all.around(&here));
                    folder.library = known.map(|one| one.name.clone());
                    let was = folder.here.replace(here.clone());
                    self.places.entry(folder.there.clone()).or_insert(was);
                }
            }
            Edit::By(by) if by != self.by => {
                // An address of one is of no use to the other. Whoever goes
                // back finds what they typed there.
                let mut theirs = self.aside.remove(&by).unwrap_or_default();
                let name = self.texts.remove(&Blank::Name);
                theirs.extend(name.map(|name| (Blank::Name, name)));
                let mine = mem::replace(&mut self.texts, theirs);
                self.aside.insert(self.by, mine);
                self.by = by;
                if !self.named {
                    self.texts.insert(Blank::Name, by.name().into());
                }
            }
            Edit::Way(way) if way != self.way => {
                self.way = way;
                self.forget_folders();
                self.answered = false;
            }
            Edit::By(_) | Edit::Way(_) => {}
            Edit::Keep(kept) => self.kept = self.kept.map(|_| kept),
            Edit::Wish(wish, true) => {
                self.wants.insert(wish);
            }
            Edit::Wish(wish, false) => {
                self.wants.remove(&wish);
            }
            Edit::May(may) => self.may = may,
        }
    }

    /// Another program has other folders.
    fn forget_folders(&mut self) {
        self.found = None;
        self.places.clear();
    }

    /// Has the server look at the program or send a test, or says what is
    /// missing. The answer comes under this number, which no other form has.
    pub fn try_it(&mut self, number: u64) -> Option<Request> {
        if self.trying || self.sending {
            return None;
        }
        let path = self.part.tried_at(false)?.to_owned();
        self.arrived = false;
        let body = match (self.part, self.way) {
            (Part::Program, Way::Hand) => {
                let (id, program) = (None, WantedProgram::default());
                Ok(json(&Visit { id, program }))
            }
            (Part::Program, Way::Ferrex) => self.program().map(|program| {
                let id = self.id.clone();
                json(&Visit { id, program })
            }),
            _ => self.trial().map(|trial| json(&trial)),
        };
        match body {
            Ok(body) => {
                self.trying = true;
                self.wrong = None;
                self.mends = None;
                self.number = number;
                Some(Request {
                    ask: Ask::Trial(number),
                    method: Method::Post,
                    path,
                    body,
                })
            }
            Err(missing) => {
                self.wrong = Some((MISSING, missing.into()));
                None
            }
        }
    }

    /// Sends it to the server under this number, or says what is missing.
    pub fn save(&mut self, number: u64) -> Option<Request> {
        if self.sending {
            return None;
        }
        let body = match self.part {
            Part::Program => self.program().map(|one| json(&one)),
            Part::Target if self.wants.is_empty() => {
                Err("Choose at least one thing that it hears of")
            }
            Part::Target => self.target().map(|one| json(&one)),
            Part::Key | Part::Unknown => self.key().map(|one| json(&one)),
        };
        let body = match body {
            Ok(body) => body,
            Err(missing) => {
                self.wrong = Some((MISSING, missing.into()));
                return None;
            }
        };
        self.sending = true;
        self.trying = false;
        self.wrong = None;
        self.mends = None;
        self.number = number;
        let (method, route) = self.part.saved_at(self.id.is_some());
        let id = self.id.as_deref().unwrap_or_default();
        Some(Request {
            ask: Ask::Connection(number),
            method,
            path: route.replace("{id}", id),
            body,
        })
    }

    /// Whether an answer is about what stands here now.
    pub(crate) fn expects(&self, number: u64) -> bool {
        (self.trying || self.sending) && self.number == number
    }

    /// The program was looked at, or the server says where programs find it.
    pub(crate) fn looked(&mut self, answer: Result<Sight, Trouble>) {
        self.trying = false;
        if self.way == Way::Hand {
            // Without an answer, the server chooses once this is saved.
            self.place = answer.map(|sight| sight.reach).unwrap_or_default();
            return;
        }
        self.answered = answer.is_ok();
        match answer {
            Ok(sight) => {
                if !self.named {
                    self.texts.insert(Blank::Name, sight.name.clone());
                }
                // Ferrex may know the address better than somebody typed it.
                self.texts.insert(Blank::Address, sight.address.clone());
                self.place.clone_from(&sight.reach);
                self.found = Some(sight);
            }
            Err(trouble) => self.refused(trouble),
        }
    }

    /// The server made an address that somebody has to enter in the program.
    pub(crate) fn enter(&mut self, address: String) {
        let folder = "path=/media/films/Heat (1995)";
        // The command prompt of Windows knows no other quotes.
        let script =
            format!("curl --data-urlencode \"{folder}\" \"{address}\"");
        self.made = vec![
            ("The address", address),
            ("For a script, with your own path", script),
        ];
    }

    /// The server does not take it, and says why.
    pub(crate) fn refused(&mut self, trouble: Trouble) {
        let cut_off = trouble.code().as_deref() == Some(CUT_OFF);
        if cut_off {
            // The one that the field suggests has just failed.
            self.place = "http://192.168.1.5:3000".into();
        }
        self.mends = cut_off.then_some(Blank::Reach);
        self.leads = cut_off;
        self.wrong = Some((REFUSED, trouble.message));
    }

    /// The name of the field that puts it right, if nobody has been led
    /// there yet. That is so once.
    pub(crate) fn leads(&mut self) -> Option<&'static str> {
        let leads = mem::take(&mut self.leads);
        self.mends.filter(|_| leads).map(Blank::id)
    }

    /// A test was sent.
    pub(crate) fn sent(&mut self, answer: Result<(), Trouble>) {
        self.trying = false;
        match answer {
            Ok(()) => self.arrived = true,
            Err(trouble) => self.refused(trouble),
        }
    }

    fn filled(
        &self,
        blank: Blank,
        missing: &'static str,
    ) -> Result<String, &'static str> {
        let text = self.text(blank).trim();
        if text.is_empty() {
            Err(missing)
        } else {
            Ok(text.to_owned())
        }
    }

    /// Something secret that was typed. Without it, the server keeps what it
    /// has.
    fn secret(&self, blank: Blank) -> Option<String> {
        let text = self.text(blank).trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    fn program(&self) -> Result<WantedProgram, &'static str> {
        let folders = self.found.iter().flat_map(|found| &found.folders);
        let folders = folders
            .filter_map(|one| Some((one.there.clone(), one.here.clone()?)));
        // The server finds a free one if nobody chose a name.
        let chosen = self.named || self.way == Way::Hand;
        let name = if chosen { self.text(Blank::Name) } else { "" };
        let mut wanted = WantedProgram {
            name: name.trim().to_owned(),
            reach: self.secret(Blank::Reach),
            folders: folders.collect(),
            renew: self.renews,
            ..WantedProgram::default()
        };
        if self.way == Way::Hand {
            // It does not say itself what it is called.
            self.filled(Blank::Name, "Give it a name")?;
            return Ok(wanted);
        }
        wanted.address = self.filled(Blank::Address, "Enter its address")?;
        wanted.key = self.secret(Blank::Key);
        if wanted.key.is_none() && self.id.is_none() {
            return Err("Enter its API key");
        }
        Ok(wanted)
    }

    /// What to send to a place for messages, to see whether it arrives.
    pub(crate) fn trial(&self) -> Result<Trial, &'static str> {
        let (id, target) = (self.id.clone(), self.target()?);
        Ok(Trial { id, target })
    }

    fn target(&self) -> Result<WantedTarget, &'static str> {
        let missing = match self.by {
            By::Ntfy | By::Unknown => "Enter the topic",
            By::Email => "Enter the mail server",
            By::Discord | By::Webhook => "Enter the address",
        };
        let address = self.filled(Blank::Address, missing)?;
        let email = self.by == By::Email;
        if email {
            self.filled(Blank::From, "Enter whom it is from")?;
            self.filled(Blank::To, "Enter whom it goes to")?;
        }
        let to = self.text(Blank::To).split([',', ';', ' ']);
        let to = to.map(str::trim).filter(|one| !one.is_empty());
        let gone = (self.keeps() == Some(false)).then(String::new);
        Ok(WantedTarget {
            name: self.filled(Blank::Name, "Give it a name")?,
            by: self.by,
            address,
            user: self.text(Blank::User).trim().to_owned(),
            password: self.secret(Blank::Password).or(gone),
            from: self.text(Blank::From).trim().to_owned(),
            to: to.map(str::to_owned).collect(),
            wants: self.wants.iter().copied().collect(),
        })
    }

    fn key(&self) -> Result<WantedKey, &'static str> {
        let name = "Name the program that uses it";
        let name = self.filled(Blank::Name, name)?;
        Ok(WantedKey {
            name,
            may: self.may,
        })
    }
}

fn json(what: &impl Serialize) -> Option<String> {
    serde_json::to_string(what).ok()
}

impl Libraries {
    /// The library that a folder belongs to. The folder may also hold several
    /// of them.
    fn around(&self, path: &str) -> Option<&crate::libraries::Library> {
        let path = path.trim().trim_end_matches('/');
        let below = |outer: &str, inner: &str| {
            let rest = inner.strip_prefix(outer);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        let mut all = self.all.iter().filter(|_| !path.is_empty());
        all.find(|one| {
            let mut folders = one.folders.iter().map(|one| &one.path);
            folders.any(|one| below(one, path) || below(path, one))
        })
    }
}

impl Folder {
    /// What stands in the field for it.
    pub fn written(&self) -> &str {
        self.here.as_deref().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ask::read, sample};

    fn typed(draft: &mut Draft, texts: &[(Blank, &str)]) {
        for (blank, text) in texts {
            draft.edit(Edit::Text(*blank, (*text).into()), None);
        }
    }

    fn missing(draft: &mut Draft) -> String {
        assert_eq!(draft.save(1), None);
        draft.wrong.clone().unwrap().1
    }

    #[test]
    fn each_way_asks_only_for_what_it_needs() {
        let mut draft = Draft::new(Part::Target);
        assert_eq!(draft.text(Blank::Name), "Phone");
        assert_eq!(missing(&mut draft), "Enter the topic");
        typed(&mut draft, &[(Blank::Address, "https://ntfy.sh/a")]);
        draft.edit(Edit::By(By::Discord), None);
        let asks: Vec<_> = draft.asks().iter().map(|one| one.blank).collect();
        assert_eq!(asks, [Blank::Address], "nothing to sign in with");
        assert_eq!(draft.text(Blank::Address), "", "that was for ntfy");
        assert_eq!(draft.text(Blank::Name), "Discord");

        typed(&mut draft, &[(Blank::Name, "Family")]);
        draft.edit(Edit::By(By::Email), None);
        assert_eq!(draft.text(Blank::Name), "Family", "somebody chose it");
        typed(&mut draft, &[(Blank::Address, "mail.example.org:587")]);
        // Whoever presses what is chosen already loses nothing, nor does
        // whoever only looks at the others.
        for by in [By::Email, By::Ntfy, By::Email] {
            draft.edit(Edit::By(by), None);
        }
        assert_eq!(draft.text(Blank::Name), "Family");
        assert_eq!(missing(&mut draft), "Enter whom it is from");
        typed(
            &mut draft,
            &[
                (Blank::From, "ferrex@example.org"),
                (Blank::To, "anna@example.org, ben@example.org"),
            ],
        );
        for wish in Wish::ALL {
            draft.edit(Edit::Wish(wish, false), None);
        }
        let wrong = missing(&mut draft);
        assert_eq!(wrong, "Choose at least one thing that it hears of");
        draft.edit(Edit::Wish(Wish::Titles, true), None);
        let request = draft.save(1).unwrap();
        assert_eq!((request.method, &*request.path), (Method::Post, TARGETS));
        let body: WantedTarget =
            serde_json::from_str(&request.body.unwrap()).unwrap();
        assert_eq!(body.to, ["anna@example.org", "ben@example.org"]);
        assert_eq!((body.password, body.wants), (None, vec![Wish::Titles]));
        assert_eq!(draft.save(2), None, "once is enough");
    }

    #[test]
    fn a_program_is_looked_at_before_it_is_connected() {
        let mut draft = Draft::new(Part::Program);
        typed(&mut draft, &[(Blank::Address, "nas:8080/settings/general")]);
        assert_eq!(draft.try_it(1), None);
        assert_eq!(draft.wrong.as_ref().unwrap().1, "Enter its API key");
        assert!(draft.asks_more().is_empty());
        typed(&mut draft, &[(Blank::Key, "0123")]);
        let first = draft.try_it(1).unwrap();
        assert_eq!((first.ask, &*first.path), (Ask::Trial(1), VISIT));
        // Whoever goes on typing gets no answer about what stood there.
        typed(&mut draft, &[(Blank::Key, "01234")]);
        assert!(!draft.expects(1));
        draft.try_it(2).unwrap();
        assert!(draft.expects(2) && !draft.expects(1));
        draft.looked(Ok(sample::sight()));
        assert!(!draft.needs_a_look());
        assert_eq!(draft.text(Blank::Name), "Film finder");
        assert_eq!(draft.text(Blank::Address), "http://nas:8080");

        let all = sample::libraries();
        let there = draft.found.as_ref().unwrap().folders[1].there.clone();
        let here = "/mnt/archive/children/new".to_owned();
        draft.edit(Edit::Folder(there.clone(), here.clone()), Some(&all));
        let folder = &draft.found.as_ref().unwrap().folders[1];
        assert_eq!(folder.library.as_deref(), Some("Children"));
        let body = draft.save(3).unwrap().body.unwrap();
        let body: WantedProgram = serde_json::from_str(&body).unwrap();
        assert_eq!(body.folders[&there], here);
        assert_eq!(body.key.as_deref(), Some("01234"));
        assert_eq!(body.name, "", "nobody chose one");
        // The address of this server is there to be read, not to be sent.
        assert_eq!(draft.example(&TELLS_AT), "http://192.168.1.5:3000");
        assert_eq!(body.reach, None);
        assert!(!format!("{draft:?}").contains("01234"));
    }

    #[test]
    fn a_program_that_is_cut_off_needs_an_address_of_this_server() {
        let mut draft = Draft::new(Part::Program);
        let program = [(Blank::Address, "nas:8080"), (Blank::Key, "0123")];
        typed(&mut draft, &program);
        draft.try_it(1).unwrap();
        let guess = "http://10.0.0.5:3000";
        draft.looked(Ok(Sight {
            reach: guess.into(),
            ..sample::sight()
        }));
        assert_eq!(draft.example(&TELLS_AT), guess);
        let refuse = |draft: &mut Draft, body: String| {
            draft.save(2).unwrap();
            draft.sending = false;
            let refused = read::<()>(Ok((422, body))).unwrap_err();
            draft.refused(refused);
        };
        refuse(&mut draft, sample::cut_off());
        let (_, why) = draft.wrong.clone().unwrap();
        assert!(why.contains(REACH), "{why}");
        let asks = draft.asks_more();
        let asked = asks.iter().find(|one| Some(one.blank) == draft.mends);
        let asked = asked.unwrap();
        assert_eq!(asked.name, REACH);
        // The address that has just failed is no example.
        assert_eq!(draft.example(asked), "http://192.168.1.5:3000");
        let field = Blank::Reach.id();
        assert_eq!((draft.leads(), draft.leads()), (Some(field), None));

        typed(&mut draft, &[(Blank::Reach, "http://nas:3000")]);
        assert_eq!((&draft.wrong, draft.mends), (&None, None));
        let other = r#"{"error": {"message": "It is there already"}}"#;
        refuse(&mut draft, other.into());
        assert!(draft.wrong.is_some());
        assert_eq!((draft.mends, draft.leads()), (None, None));
    }

    fn program(request: Request) -> WantedProgram {
        serde_json::from_str(&request.body.unwrap()).unwrap()
    }

    #[test]
    fn a_program_that_nobody_can_ask_only_needs_a_name() {
        let mut draft = Draft::new(Part::Program);
        typed(&mut draft, &[(Blank::Address, "nas:8080")]);
        draft.edit(Edit::Way(Way::Hand), None);
        assert!(draft.needs_a_place() && !draft.needs_a_look());
        assert_eq!((draft.tries(), draft.saves()), (None, "Make the address"));
        let asked = draft.try_it(1).unwrap();
        assert_eq!(asked.path, VISIT);
        assert_eq!(missing(&mut draft), "Give it a name");
        // Whoever goes on typing still sees where it leads.
        typed(&mut draft, &[(Blank::Name, "TV recorder")]);
        assert!(draft.expects(1));
        draft.looked(Ok(sample::sight()));
        assert_eq!(draft.example(&LEADS_TO), "http://192.168.1.5:3000");
        assert_eq!(draft.text(Blank::Name), "TV recorder");
        assert!(draft.once().contains("the address once"));
        let body = program(draft.save(2).unwrap());
        assert_eq!((&*body.name, &*body.address), ("TV recorder", ""));
        assert_eq!((body.key, body.reach, body.renew), (None, None, false));
        draft.enter("http://nas:3000/events?apikey=ferrex_1".into());
        let [(_, address), (_, script)] = draft.made.as_slice() else {
            panic!("{:?}", draft.made)
        };
        assert!(script.ends_with(&format!(" \"{address}\"")), "{script}");
        assert!(!script.contains('\''), "{script}");
        for words in ["Webhook", "choose POST", "whole path"] {
            assert!(draft.once().contains(words), "{words}");
        }

        // Afterwards there is a new address only for whoever asks for one.
        let all = sample::connections();
        let id = all.programs[2].id.clone();
        let mut draft = Draft::of(&all, Part::Program, &id).unwrap();
        assert!(!draft.makes() && !draft.needs_a_look());
        assert!(!program(draft.save(1).unwrap()).renew);
        let mut draft = Draft::renewed(&all, &id).unwrap();
        assert!(draft.makes() && draft.once().contains("stops working"));
        assert_eq!(draft.example(&LEADS_TO), all.programs[2].reach);
        let request = draft.save(1).unwrap();
        assert_eq!(request.method, Method::Put);
        assert!(program(request).renew);
    }

    #[test]
    fn only_what_somebody_typed_or_chose_can_be_lost() {
        let all = sample::connections();
        let lost = Draft::unsaved;
        for (part, blank, what) in [
            (Part::Program, Blank::Address, "The new program"),
            (Part::Target, Blank::Address, "The new place for messages"),
            (Part::Key, Blank::Name, "The new key"),
        ] {
            let mut draft = Draft::new(part);
            draft.edit(Edit::By(By::Discord), None);
            draft.edit(Edit::Way(Way::Hand), None);
            assert_eq!(lost(&draft), None, "{what}");
            typed(&mut draft, &[(blank, "words")]);
            assert_eq!(lost(&draft).as_deref(), Some(what));
            typed(&mut draft, &[(blank, " ")]);
            assert_eq!(lost(&draft), None, "{what}");
        }
        let mut draft = Draft::new(Part::Target);
        typed(&mut draft, &[(Blank::Address, "https://ntfy.sh/a")]);
        draft.edit(Edit::By(By::Discord), None);
        assert!(lost(&draft).is_some(), "it is there for whoever goes back");

        let place = &all.targets[0];
        let mut draft = Draft::of(&all, Part::Target, &place.id).unwrap();
        let said = format!("What you changed about {}", place.name);
        for wish in [Wish::Titles, Wish::Needs] {
            let wanted = place.wants.contains(&wish);
            assert_eq!(lost(&draft), None);
            draft.edit(Edit::Wish(wish, !wanted), None);
            assert_eq!(lost(&draft).as_ref(), Some(&said));
            draft.edit(Edit::Wish(wish, wanted), None);
        }
        draft.edit(Edit::Keep(false), None);
        assert_eq!(lost(&draft).as_ref(), Some(&said));

        let program = &all.programs[0];
        let mut draft = Draft::of(&all, Part::Program, &program.id).unwrap();
        assert_eq!(lost(&draft), None);
        let folder = program.folders[0].clone();
        for (here, changed) in
            [(Some("/mnt/other".into()), true), (folder.here, false)]
        {
            let here = here.unwrap();
            draft.edit(Edit::Folder(folder.there.clone(), here), None);
            assert_eq!(lost(&draft).is_some(), changed);
        }
        let unknown = all.programs[1].folders.iter();
        let mut unknown = unknown.filter(|one| one.here.is_none());
        let there = unknown.next().unwrap().there.clone();
        let id = &all.programs[1].id;
        let mut draft = Draft::of(&all, Part::Program, id).unwrap();
        for (here, changed) in [("/mnt/other", true), ("", false)] {
            draft.edit(Edit::Folder(there.clone(), here.into()), None);
            assert_eq!(lost(&draft).is_some(), changed, "{here:?}");
        }
        let mut draft = Draft::renewed(&all, &all.programs[2].id).unwrap();
        assert_eq!(lost(&draft), None);
        typed(&mut draft, &[(Blank::Reach, "http://nas:3000")]);
        assert_eq!(lost(&draft).as_deref(), Some("The new address"));
    }

    #[test]
    fn what_is_there_keeps_what_nobody_can_see() {
        let all = sample::connections();
        let id = all.targets[0].id.clone();
        let mut draft = Draft::of(&all, Part::Target, &id).unwrap();
        let password = draft.asks()[2];
        assert_eq!(password.blank, Blank::Password);
        assert_eq!(draft.example(&password), "Stays as it is");
        typed(&mut draft, &[(Blank::Name, "Anna's phone")]);
        let request = draft.save(1).unwrap();
        assert_eq!(request.method, Method::Put);
        assert!(request.path.ends_with(&id), "{}", request.path);
        let body = request.body.unwrap();
        let body: WantedTarget = serde_json::from_str(&body).unwrap();
        assert_eq!((&*body.name, body.password), ("Anna's phone", None));
        assert_eq!(body.wants, all.targets[0].wants);

        // It can go, and does so only when that is sent.
        let mut draft = Draft::of(&all, Part::Target, &id).unwrap();
        let sent = |draft: &Draft| draft.trial().unwrap().target.password;
        for (words, now) in [("Remove", Some("")), ("Keep", None)] {
            let (offered, edit) = draft.offers(Blank::Password).unwrap();
            assert!(offered.starts_with(words), "{offered}");
            draft.edit(edit, None);
            assert_eq!(sent(&draft).as_deref(), now);
        }
        typed(&mut draft, &[(Blank::Password, "another")]);
        assert_eq!(sent(&draft).as_deref(), Some("another"));
        assert!(draft.offers(Blank::Password).is_none());
        let without = &all.targets[1].id;
        let draft = Draft::of(&all, Part::Target, without).unwrap();
        assert!(draft.offers(Blank::Password).is_none(), "it has none");
        assert_eq!(draft.example(&password), "");
        let mut named = all.clone();
        named.targets[0].user = "anna".into();
        let mut draft = Draft::of(&named, Part::Target, &id).unwrap();
        assert_eq!(draft.example(&password), "Stays as it is");
        typed(&mut draft, &[(Blank::User, "")]);
        assert_eq!(draft.example(&password), "Goes when you save");
        assert!(draft.offers(Blank::Password).is_none(), "it is no token");
        assert_eq!(sent(&draft).as_deref(), Some(""));

        // Another address may be another program, so it is looked at again.
        let id = all.programs[0].id.clone();
        let mut draft = Draft::of(&all, Part::Program, &id).unwrap();
        assert!(!draft.needs_a_look());
        assert_eq!(draft.text(Blank::Reach), "", "nobody entered that");
        assert_eq!(draft.example(&TELLS_AT), all.programs[0].reach);
        typed(&mut draft, &[(Blank::Address, "http://other:8080")]);
        assert!(draft.needs_a_look());
        assert_eq!(Draft::of(&all, Part::Key, &all.keys[0].id), None);
    }
}
