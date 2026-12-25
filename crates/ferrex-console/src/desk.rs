//! What somebody looks at in a console, and what follows from what they do.
//!
//! The desktop and the browser each draw a [`Desk`] in their own way and pass
//! [`Message`]s to [`Desk::update`]. They carry out the [`Effect`]s it
//! returns, and send [`Message::Tick`] about once a second while the console
//! is open.

use crate::{
    access::{self, Access},
    activity,
    ask::{Answer, Ask, Method, Request, done, read},
    backup,
    changes::Area,
    clock::Clock,
    console::Console,
    find,
    health::{self, Need, Weight},
    jobs::{self, Which},
    libraries::{self, Order, Place as Folder},
    log::Level,
    page::Page,
    people::{self, Draft},
    question::Question,
    review::{Group, Verdict},
};
use ferrex_api_types::api::{
    routes::v1::admin::playback, types::playback::WatchingKey,
};
use ferrex_settings::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

pub use crate::page::Tab;

/// What the app around the console knows about where it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// What the server is called.
    pub server: String,
    /// Who is signed in.
    pub person: String,
}

/// What the details on the right are about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// A setting, by its key.
    Setting(String),
    /// Something that is being watched.
    Stream(WatchingKey),
    /// Work that failed.
    Failure(Which),
    /// A device, by its id.
    Device(String),
    /// A backup, by its name.
    Backup(String),
    /// A line of the log, by its number.
    Line(u64),
    /// An account, by its id.
    Account(Uuid),
    /// A library, by its id.
    Library(Uuid),
    /// Something that was changed, by its id.
    Change(Uuid),
}

/// What the menu says about a page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct News {
    /// How much is going on there.
    pub count: u64,
    /// Whether something there needs somebody.
    pub warns: bool,
}

/// The console as one person looks at it.
#[derive(Debug, Default)]
pub struct Desk {
    /// Everything that the server told.
    pub console: Console,
    /// Where this is.
    pub place: Place,
    /// What is typed into the search at the top.
    pub search: String,
    /// The section of all settings that is open.
    pub section: Option<String>,
    /// What is explained beside the page.
    pub subject: Option<Subject>,
    /// The open part of the page, if it has several.
    pub tab: Tab,
    /// An account that somebody adds or changes, beside the page instead of
    /// an explanation.
    pub account: Option<Draft>,
    /// The same for a library.
    pub library: Option<libraries::Draft>,
    /// Forms that have no answer yet, and how many were sent in all.
    sent: Vec<Sent>,
    forms: u64,
    /// What is typed into the search of the log.
    pub find: String,
    /// The one field with a secret whose text can be read at the moment.
    pub revealed: Option<String>,
    /// Whether all rights of somebody are listed, and not only those that
    /// were decided for them alone.
    pub all_rights: bool,
    /// A setting that somebody was led to, until its row is there.
    wanted: Option<String>,
    /// Something that waits for a yes.
    pub question: Option<Question>,
    /// Whether a backup of another server is on its way to this one.
    pub is_bringing: bool,
    /// Where the artwork is that was asked for.
    pictures: BTreeSet<String>,
    /// What to write into the search while it is empty.
    finds: String,
}

/// A form that is on its way to the server. Whoever sent it may write another
/// one by now.
#[derive(Debug)]
struct Sent {
    number: u64,
    /// What it is about.
    name: String,
    /// What to tell once it is saved.
    said: String,
}

/// Something happened.
#[derive(Debug, Clone)]
pub enum Message {
    /// Time went on.
    Tick(Clock),
    /// The server answered.
    Answered(Ask, Answer),
    /// Leaves the console.
    Leave,
    /// Opens a page.
    Open(Page),
    /// Something was typed into the search at the top.
    Search(String),
    /// Opens a section of all settings.
    Section(String),
    /// Explains something on the right, or no longer.
    Look(Subject),
    /// Closes the details on the right.
    Close,
    /// Somebody pushed the pane with the details shut.
    Shut,
    /// Something was typed into the field of a setting.
    Type(String, String),
    /// A value was chosen for a setting.
    Choose(String, Value),
    /// A number was made larger or smaller by some steps.
    Step(String, i32),
    /// Shows what is in a field with a secret, or hides it again.
    Reveal(String),
    /// Sets a setting back to what holds without it.
    Unset(String),
    /// Forgets every change that was not applied.
    Discard,
    /// Applies all changes.
    Apply,
    /// Takes back an earlier change of settings.
    Undo(u64),
    /// Puts text on the clipboard.
    Copy(String),
    /// Opens a part of the page.
    Tab(Tab),
    /// Begins a new account, or a change of the one with this id.
    WriteAccount(Option<Uuid>),
    /// Something about it was typed or chosen.
    EditAccount(people::Edit),
    /// Saves it.
    SaveAccount,
    /// Lists all rights of somebody, or only what was decided for them alone.
    AllRights(bool),
    /// Begins a new library, or a change of the one with this id.
    WriteLibrary(Option<Uuid>),
    /// Something about it was typed or chosen.
    EditLibrary(libraries::Edit),
    /// Shows the folders in a folder of the server, to choose one for it.
    /// Without a path, it begins where films usually are.
    LookInto(Option<String>),
    /// Saves it.
    SaveLibrary,
    /// Does something about the scan of a library.
    Scan(Uuid, Order),
    /// Scans every library.
    ScanAll,
    /// Shows what one person watched, or everybody.
    Person(Option<String>),
    /// Something was typed into the search for a film or series.
    Title(String),
    /// Goes further back in what was watched.
    OlderViewings,
    /// Shows one group of the files that somebody should look at.
    ReviewGroup(Group),
    /// Shows those of one library, or of all, on whatever page this is.
    ReviewLibrary(Option<Uuid>),
    /// Goes further back in them.
    OlderReview,
    /// Looks at one of them.
    Pick(String),
    /// Adds one to those that are decided about together, or takes it out.
    Also(String),
    /// Chooses a title for it, by its number.
    ChooseTitle(u64),
    /// Something was typed into the search for another title.
    TypeTitle(String),
    /// Searches for it.
    FindTitle,
    /// Decides about everything that is picked.
    Decide(Verdict),
    /// Shows what one person changed, by what they sign in as, or everybody.
    ChangesOf(Option<String>),
    /// Shows changes of one kind.
    ChangesOn(Area),
    /// Goes further back in what was changed.
    OlderChanges,
    /// Shows when films and series with these words were watched.
    FindWatched(String),
    /// Shows the lines of the log with these words.
    FindLines(String),
    /// Adds up the viewings of so many days.
    Days(u32),
    /// Does what helps with something that needs someone.
    Remedy(health::Remedy),
    /// Shows lines of the log that matter at least this much.
    LogLevel(Level),
    /// Shows lines of one part of the server, or of all.
    LogPart(Option<String>),
    /// Something was typed into the search of the log.
    LogFind(String),
    /// Shows new lines as they come, or stops doing so.
    Follow(bool),
    /// Goes further back in the log.
    LogBack,
    /// Saves a file that the server makes, such as a report or a backup.
    Save(Download),
    /// A file was saved, or why not. Nobody wants to hear that they changed
    /// their mind.
    Saved(Result<bool, String>),
    /// Somebody has a backup of another server.
    BringBackup,
    /// What the server says about it, unless they changed their mind.
    Brought(Option<Answer>),
    /// Has failed work done once more.
    TryAgain(Which),
    /// Forgets failed work.
    Forget(Which),
    /// Does a regular task now.
    Run(String),
    /// Tries what this machine can convert with.
    TryConverters,
    /// Makes a backup.
    BackUp,
    /// Asks before something that cannot be taken back.
    Ask(Question),
    /// The answer was yes.
    Yes,
    /// The answer was no, or somebody closed what lies on top.
    No,
    /// Takes a notice away.
    Dismiss(u32),
}

/// A file to fetch from the server and to save where the person wants it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    /// Where it is, below the server's address.
    pub path: String,
    /// The name to suggest.
    pub name: String,
}

/// Something that the app around the console has to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Send this and come back with [`Message::Answered`].
    Ask(Request),
    /// This artwork is shown for the first time. It lies below the server's
    /// address.
    Picture(String),
    /// Fetch this file and save it, and come back with [`Message::Saved`].
    Save(Download),
    /// Let the person choose a file, POST it to this address as it is, and
    /// come back with [`Message::Brought`].
    Bring(String),
    /// Put this on the clipboard.
    Copy(String),
    /// Bring the row of this setting into view, and the keyboard to its
    /// control. The page that has it is open.
    Show(String),
    /// Show what was open before.
    Leave,
}

impl Desk {
    /// A console that has not asked anything yet.
    pub fn new(place: Place, access: Access) -> Self {
        let finds = find::looks_for(&access);
        let console = Console::new(access);
        let tab = console.access.tabs(console.page()).next();
        Self {
            place,
            finds,
            tab: tab.unwrap_or_default(),
            console,
            ..Self::default()
        }
    }

    /// What the search at the top looks for, as in `Find a person`.
    pub fn finds(&self) -> &str {
        &self.finds
    }

    /// Who can help somebody who may not see a page.
    pub fn help_with(&self, page: Page) -> String {
        let route = page.reads().first();
        access::help(Method::Get, route.copied().unwrap_or_default())
    }

    /// What to say where streams appear, while nobody watches.
    pub fn nobody_watches(&self) -> String {
        let end = match self.console.access.allows(Method::Post, playback::STOP)
        {
            true => ", and can end it",
            false => "",
        };
        format!(
            "You see who watches what, how it is sent to them and why{end}."
        )
    }

    /// What to say while there is no library: `words` to those who may add
    /// one, and who can help to all others.
    pub fn without_library(&self, words: &str) -> String {
        if self.may(&Message::WriteLibrary(None)) {
            words.into()
        } else {
            access::help(Method::Post, libraries::LIBRARIES)
        }
    }

    /// The page that is open.
    pub fn page(&self) -> Page {
        self.console.page()
    }

    /// Whether something would be lost that nobody has saved.
    pub fn has_drafts(&self) -> bool {
        let is_writing = self.account.is_some() || self.library.is_some();
        is_writing || self.console.settings.bar().is_some()
    }

    /// Something happened. Returns what to do about it.
    pub fn update(&mut self, message: Message) -> Vec<Effect> {
        let requests = match message {
            Message::Tick(clock) => self.console.tick(clock),
            Message::Answered(Ask::Form(number), answer) => {
                self.saved(number, answer)
            }
            Message::Answered(Ask::Folders(path), answer) => {
                self.looked_into(&path, answer);
                Vec::new()
            }
            Message::Answered(ask, answer) => self.console.answer(ask, answer),
            Message::Leave => return vec![Effect::Leave],
            Message::Open(page) => self.open(page),
            Message::Search(text) => {
                self.subject = None;
                self.search = text;
                self.console.search(!self.search.trim().is_empty())
            }
            Message::Section(id) => {
                self.search.clear();
                self.subject = None;
                self.section = Some(id);
                Vec::new()
            }
            // Whoever chooses it again wants to see less.
            Message::Look(subject) if self.is_subject(&subject) => {
                self.subject = None;
                Vec::new()
            }
            Message::Look(subject) => self.look(subject),
            Message::Close => {
                // Whoever changed something still wants to look at it.
                let account = self.account.take().is_some();
                if !(self.library.take().is_some() || account) {
                    self.subject = None;
                }
                Vec::new()
            }
            Message::Shut => {
                // What somebody is writing does not go away with a pane.
                if self.account.is_none() && self.library.is_none() {
                    self.subject = None;
                }
                Vec::new()
            }
            Message::Type(key, text) => {
                self.console.settings.type_text(&key, text);
                self.update_setting(key)
            }
            Message::Choose(key, value) => {
                self.console.settings.choose(&key, value);
                self.update_setting(key)
            }
            Message::Step(key, steps) => {
                self.console.settings.step(&key, steps);
                self.update_setting(key)
            }
            Message::Reveal(field) => {
                let shown = self.revealed.as_ref() == Some(&field);
                self.revealed = (!shown).then_some(field);
                Vec::new()
            }
            Message::Unset(key) => {
                self.console.settings.unset(&key);
                Vec::new()
            }
            Message::Discard => {
                self.console.settings.discard(None);
                Vec::new()
            }
            Message::Apply => self.console.apply(),
            Message::Undo(id) => self.console.undo(id),
            Message::Copy(text) => return vec![Effect::Copy(text)],
            Message::Tab(tab) => {
                self.subject = None;
                self.account = None;
                self.library = None;
                self.tab = tab;
                self.look_back()
            }
            Message::WriteAccount(id) => {
                self.subject = self.subject.take().filter(|_| id.is_some());
                if let Some(all) = &self.console.people {
                    let known = id.and_then(|id| all.account(id));
                    let draft =
                        known.map_or_else(|| Draft::new(all), Draft::of);
                    self.account = Some(draft);
                }
                Vec::new()
            }
            Message::EditAccount(edit) => {
                if let Some(draft) = &mut self.account {
                    draft.edit(edit);
                }
                Vec::new()
            }
            Message::SaveAccount => self.save_account(),
            Message::AllRights(all) => {
                self.all_rights = all;
                Vec::new()
            }
            Message::WriteLibrary(id) => self.write_library(id),
            Message::EditLibrary(edit) => {
                if let Some(draft) = &mut self.library {
                    draft.edit(edit);
                }
                Vec::new()
            }
            Message::LookInto(path) => look_into(path),
            Message::SaveLibrary => self.save_library(),
            Message::Scan(id, order) => self.scan(id, order),
            Message::ScanAll => {
                let known = self.console.libraries.iter();
                let idle = known.flat_map(|known| known.idle());
                let idle: Vec<_> = idle.map(|library| library.id).collect();
                let scans = idle.into_iter();
                scans.flat_map(|id| self.scan(id, Order::Start)).collect()
            }
            Message::Person(person) => {
                let title = self.console.viewing.title().to_owned();
                self.console.viewing.look_for(person, title)
            }
            Message::Title(title) => {
                let person = self.console.viewing.person();
                let person = person.map(str::to_owned);
                self.console.viewing.look_for(person, title)
            }
            Message::OlderViewings => self.console.viewing.go_back(),
            Message::ReviewGroup(group) => self.console.review.open(group),
            Message::ReviewLibrary(library) => {
                // The page asks for all of them if it is not open yet.
                let mut requests = match self.page() {
                    Page::Review => Vec::new(),
                    _ => self.open(Page::Review),
                };
                requests.extend(self.console.review.open_library(library));
                requests
            }
            Message::OlderReview => self.console.review.go_back(),
            Message::Pick(id) => self.console.review.pick(id),
            Message::Also(id) => self.console.review.also(id),
            Message::ChooseTitle(tmdb) => self.console.review.choose(tmdb),
            Message::TypeTitle(text) => self.console.review.type_find(text),
            Message::FindTitle => self.console.review.search(),
            Message::Decide(verdict) => self.console.review.decide(verdict),
            Message::ChangesOf(person) => {
                self.subject = None;
                let area = self.console.changes.area();
                self.console.changes.look_for(person, area)
            }
            Message::ChangesOn(area) => {
                self.subject = None;
                let person = self.console.changes.person();
                let person = person.map(str::to_owned);
                self.console.changes.look_for(person, area)
            }
            Message::OlderChanges => self.console.changes.go_back(),
            Message::FindWatched(title) => {
                let mut requests = self.open(Page::Activity);
                self.tab = Tab::History;
                requests.extend(self.console.viewing.look_for(None, title));
                let days = self.console.viewing.days();
                requests.extend(self.console.add_up(days));
                requests
            }
            Message::FindLines(find) => {
                let mut requests = self.open(Page::Log);
                self.find.clone_from(&find);
                let level = self.console.log.question().level;
                requests.extend(self.console.log.look_for(level, None, find));
                requests
            }
            Message::Days(days) => self.console.add_up(days),
            Message::Remedy(remedy) => self.help(remedy),
            Message::LogLevel(level) => {
                let now = self.console.log.question().clone();
                self.console.log.look_for(level, now.part, now.find)
            }
            Message::LogPart(part) => {
                let now = self.console.log.question().clone();
                self.console.log.look_for(now.level, part, now.find)
            }
            Message::LogFind(find) => {
                self.find.clone_from(&find);
                let now = self.console.log.question().clone();
                self.console.log.look_for(now.level, now.part, find)
            }
            Message::Follow(follow) => {
                self.console.log.follow(follow);
                Vec::new()
            }
            Message::LogBack => self.console.log.go_back(),
            Message::Save(file) => return vec![Effect::Save(file)],
            Message::Saved(result) => {
                match result {
                    Ok(true) => self.console.tell("Saved".into(), false),
                    Ok(false) => {}
                    Err(why) => {
                        let words = format!("The file was not saved: {why}.");
                        self.console.tell(words, true);
                    }
                }
                Vec::new()
            }
            Message::BringBackup => {
                self.is_bringing = true;
                return vec![Effect::Bring(backup::UPLOAD.to_owned())];
            }
            Message::Brought(answer) => {
                self.is_bringing = false;
                match answer.map(read) {
                    Some(Ok(all)) => {
                        self.console.backups = Some(all);
                        let words = "The backup is with the others".into();
                        self.console.tell(words, false);
                    }
                    Some(Err(trouble)) => {
                        let words = format!("{}.", trouble.message);
                        self.console.tell(words, true);
                    }
                    None => {}
                }
                Vec::new()
            }
            Message::TryAgain(which) => {
                self.subject = None;
                let path = jobs::TRY_AGAIN.to_owned();
                let said = Some("It is being tried again");
                self.console
                    .act("jobs", Method::Post, path, Some(&which), said)
            }
            Message::Forget(which) => {
                self.subject = None;
                let path = jobs::FORGET.to_owned();
                self.console
                    .act("jobs", Method::Post, path, Some(&which), None)
            }
            Message::Run(task) => {
                let path = jobs::RUN.replace("{task}", &task);
                let about = format!("run {task}");
                self.post(&about, &path, None)
            }
            Message::TryConverters => {
                self.post("converters", playback::TEST, None)
            }
            Message::BackUp => self.post("backup", backup::BACKUPS, None),
            Message::Ask(question) => {
                self.question = Some(question);
                Vec::new()
            }
            Message::Yes => match self.question.take() {
                Some(question) => self.carry_out(question),
                None => Vec::new(),
            },
            Message::No => {
                self.question = None;
                Vec::new()
            }
            Message::Dismiss(id) => {
                self.console.dismiss(id);
                Vec::new()
            }
        };
        let mut effects: Vec<_> =
            requests.into_iter().map(Effect::Ask).collect();
        effects.extend(self.new_pictures().into_iter().map(Effect::Picture));
        // The first time, the page has no rows before the server answers.
        if self.console.settings.view().is_some() {
            effects.extend(self.wanted.take().map(Effect::Show));
        }
        effects
    }

    /// What needs somebody on a page, the heaviest first.
    pub fn needs_on(&self, page: Page) -> impl Iterator<Item = &Need> {
        let about: &[&str] = match page {
            Page::Libraries => &["folder:"],
            Page::Metadata => &["metadata:"],
            Page::Backups => &["backup:"],
            Page::Playback => &["conversion:"],
            Page::Jobs => &["jobs:"],
            Page::Connections => &["connection:", "key:"],
            Page::AllSettings => &["settings:", "room:", "kept:"],
            _ => &[],
        };
        let needs = self.console.health.iter().flat_map(|one| &one.needs);
        needs.filter(|need| about.iter().any(|one| need.key.starts_with(one)))
    }

    /// What the account can do about something, with the word for it, unless
    /// that only leads to the page that is open.
    pub fn remedy(
        &self,
        need: &Need,
    ) -> Option<(health::Remedy, &'static str)> {
        let remedy = need.remedy.clone()?;
        let there = match remedy {
            health::Remedy::OpenPlayback => Some(Page::Playback),
            health::Remedy::OpenJobs => Some(Page::Jobs),
            health::Remedy::OpenReview => Some(Page::Review),
            health::Remedy::OpenConnections => Some(Page::Connections),
            _ => None,
        };
        let word = remedy.word().filter(|_| there != Some(self.page()))?;
        self.may(&Message::Remedy(remedy.clone()))
            .then_some((remedy, word))
    }

    /// What the menu says about a page.
    pub fn news(&self, page: Page) -> News {
        let console = &self.console;
        let count = match page {
            Page::Activity => {
                let now = console.activity.as_ref();
                now.map_or(0, |now| now.watching.len() as u64)
            }
            Page::Jobs => {
                let work = console.jobs.iter().flat_map(|jobs| &jobs.work);
                work.map(|one| one.running).sum()
            }
            Page::Review => {
                let libraries = console.libraries.iter();
                let all = libraries.flat_map(|known| &known.all);
                let all = all.map(|one| one.problems + one.doubtful).sum();
                let known = console.review.known();
                known.map_or(all, |known| known.open())
            }
            _ => 0,
        };
        let mut needs = self.needs_on(page);
        let warns = needs.any(|need| need.weight >= Weight::Attention);
        News { count, warns }
    }

    /// How many things need somebody, for the sign at the top.
    pub fn alarms(&self) -> usize {
        let needs = self.console.health.iter().flat_map(|one| &one.needs);
        needs
            .filter(|need| need.weight >= Weight::Attention)
            .count()
    }

    fn open(&mut self, page: Page) -> Vec<Request> {
        self.search.clear();
        self.question = None;
        self.revealed = None;
        self.all_rights = false;
        self.subject = None;
        self.account = None;
        self.library = None;
        self.wanted = None;
        let access = &self.console.access;
        let opens = access.opens(page);
        self.tab = access.tabs(page).next().unwrap_or_default();
        let mut requests = self.console.open(page);
        if page == Page::Review && opens {
            let library = self.console.review.library();
            requests.extend(self.console.review.open_library(library));
        }
        requests.extend(self.look_back());
        requests
    }

    fn save_account(&mut self) -> Vec<Request> {
        let Some(draft) = self.account.as_mut().filter(|one| !one.sending)
        else {
            return Vec::new();
        };
        let wanted = match draft.wanted() {
            Ok(wanted) => wanted,
            Err(missing) => {
                draft.wrong = Some(missing.into());
                return Vec::new();
            }
        };
        draft.sending = true;
        let name = draft.name.trim().to_owned();
        let said = format!("{name} is saved");
        let (method, path) = match draft.id {
            None => (Method::Post, people::PEOPLE.to_owned()),
            Some(id) => {
                let path = people::PERSON.replace("{id}", &id.to_string());
                (Method::Put, path)
            }
        };
        let body = serde_json::to_string(&wanted).ok();
        vec![Request {
            ask: self.send(name, said),
            method,
            path,
            body,
        }]
    }

    fn send(&mut self, name: String, said: String) -> Ask {
        self.forms += 1;
        let number = self.forms;
        self.sent.push(Sent { number, name, said });
        Ask::Form(number)
    }

    /// What came of a form that was sent.
    fn saved(&mut self, number: u64, answer: Answer) -> Vec<Request> {
        let sent = self.sent.iter().position(|one| one.number == number);
        let Some(sent) = sent.map(|at| self.sent.remove(at)) else {
            return Vec::new();
        };
        // Only the last one can still be open.
        let is_last = number == self.forms;
        let is_open = |sending: bool| sending && is_last;
        let account = self.account.as_mut().filter(|one| is_open(one.sending));
        let library = self.library.as_mut().filter(|one| is_open(one.sending));
        let account = account.map(|one| (&mut one.sending, &mut one.wrong));
        let library = library.map(|one| (&mut one.sending, &mut one.wrong));
        match (done(answer), account.or(library)) {
            (Ok(()), form) => {
                if form.is_some() {
                    self.account = None;
                    self.library = None;
                }
                self.console.tell(sent.said, false);
                // The list should have it at once.
                self.console.open(self.console.page())
            }
            (Err(trouble), Some((sending, wrong))) => {
                *sending = false;
                *wrong = Some(trouble.message);
                Vec::new()
            }
            (Err(trouble), None) => {
                let (name, why) = (sent.name, trouble.message);
                let text = format!("{name} is not saved. {why}.");
                self.console.tell(text, true);
                Vec::new()
            }
        }
    }

    fn scan(&mut self, id: Uuid, order: Order) -> Vec<Request> {
        let path = libraries::SCAN.replace("{id}", &id.to_string());
        let about = format!("scan {id}");
        self.console
            .act(about, Method::Post, path, Some(&order), None)
    }

    fn write_library(&mut self, id: Option<Uuid>) -> Vec<Request> {
        let Some(id) = id else {
            // The new one lies where another was explained.
            self.subject = None;
            self.library = Some(libraries::Draft::new());
            // Nobody knows by heart where the folders are.
            return look_into(None);
        };
        let known = self.console.libraries.as_ref();
        let known = known.and_then(|known| known.library(id));
        self.library = known.map(libraries::Draft::of);
        Vec::new()
    }

    fn looked_into(&mut self, path: &str, answer: Answer) {
        let Some(draft) = &mut self.library else {
            return;
        };
        match read::<Folder>(answer) {
            Ok(place) => {
                draft.place = Some(place);
                draft.wrong = None;
            }
            // Where it begins, a path can still be typed.
            Err(_) if path.is_empty() => {}
            Err(trouble) => draft.wrong = Some(trouble.message),
        }
    }

    fn save_library(&mut self) -> Vec<Request> {
        let Some(draft) = self.library.as_mut().filter(|one| !one.sending)
        else {
            return Vec::new();
        };
        let wanted = match draft.wanted() {
            Ok(wanted) => wanted,
            Err(missing) => {
                draft.wrong = Some(missing.into());
                return Vec::new();
            }
        };
        draft.sending = true;
        draft.wrong = None;
        let name = draft.name.trim().to_owned();
        let said = match draft.id {
            None => format!("{name} is there and is being scanned"),
            Some(_) => format!("{name} is saved"),
        };
        let (method, path) = match draft.id {
            None => (Method::Post, libraries::LIBRARIES.to_owned()),
            Some(id) => {
                let id = id.to_string();
                (Method::Put, libraries::LIBRARY.replace("{id}", &id))
            }
        };
        let body = serde_json::to_string(&wanted).ok();
        vec![Request {
            ask: self.send(name, said),
            method,
            path,
            body,
        }]
    }

    /// Whether the inspector explains this.
    pub fn is_subject(&self, subject: &Subject) -> bool {
        self.subject.as_ref() == Some(subject)
    }

    /// Explains something, on the page that it belongs to.
    fn look(&mut self, subject: Subject) -> Vec<Request> {
        let home = match &subject {
            Subject::Stream(_) => Some(Page::Activity),
            Subject::Line(_) => Some(Page::Log),
            Subject::Account(_) => Some(Page::People),
            Subject::Library(_) => Some(Page::Libraries),
            _ => None,
        };
        let mut requests = match home {
            Some(page) if page != self.page() => self.open(page),
            _ => Vec::new(),
        };
        requests.extend(match &subject {
            Subject::Setting(key) => self.console.look_at_setting(key),
            Subject::Device(id) => self.console.look_at_device(id),
            _ => Vec::new(),
        });
        self.subject = Some(subject);
        self.account = None;
        self.library = None;
        requests
    }

    fn update_setting(&mut self, key: String) -> Vec<Request> {
        self.look(Subject::Setting(key))
    }

    /// Asks for what was watched, if that is open.
    fn look_back(&mut self) -> Vec<Request> {
        let viewing = &mut self.console.viewing;
        let days = viewing.days();
        let mut requests = match self.tab {
            Tab::Now => return Vec::new(),
            Tab::History => {
                let person = viewing.person().map(str::to_owned);
                let title = viewing.title().to_owned();
                viewing.look_for(person, title)
            }
            Tab::Statistics => Vec::new(),
            Tab::Changes => {
                let changes = &mut self.console.changes;
                let person = changes.person().map(str::to_owned);
                return changes.look_for(person, changes.area());
            }
            _ => return Vec::new(),
        };
        // Both show who watches.
        requests.extend(self.console.add_up(days));
        requests
    }

    fn post(
        &mut self,
        about: &str,
        path: &str,
        said: Option<&str>,
    ) -> Vec<Request> {
        let nothing: Option<&()> = None;
        self.console
            .act(about, Method::Post, path.into(), nothing, said)
    }

    fn help(&mut self, remedy: health::Remedy) -> Vec<Request> {
        match remedy {
            health::Remedy::OpenSetting { key } => self.open_setting(key),
            health::Remedy::OpenLibrary { id } => match id.parse() {
                Ok(id) => self.look(Subject::Library(id)),
                Err(_) => {
                    let mut requests = self.open(Page::Libraries);
                    requests.extend(self.write_library(None));
                    requests
                }
            },
            health::Remedy::OpenPlayback => self.open(Page::Playback),
            health::Remedy::OpenJobs => self.open(Page::Jobs),
            health::Remedy::OpenReview => self.open(Page::Review),
            health::Remedy::OpenConnections => self.open(Page::Connections),
            health::Remedy::LookAgain => {
                self.post("look again", health::LOOK_AGAIN, None)
            }
            health::Remedy::Unknown => Vec::new(),
        }
    }

    /// Shows a setting on the page that it belongs to.
    fn open_setting(&mut self, key: String) -> Vec<Request> {
        let section = key.split('.').next().unwrap_or_default().to_owned();
        let mut requests = match Page::with(&section) {
            Some((page, tab)) => {
                let requests = self.open(page);
                self.tab = tab;
                requests
            }
            None => self.open(Page::AllSettings),
        };
        self.section = Some(section);
        self.wanted = Some(key.clone());
        requests.extend(self.update_setting(key));
        requests
    }

    fn carry_out(&mut self, question: Question) -> Vec<Request> {
        let nothing: Option<&()> = None;
        let about = question.about();
        match question {
            Question::Stop { key, .. } => {
                self.subject = None;
                let path = playback::STOP.to_owned();
                let said = Some("Stopped");
                self.console
                    .act(about, Method::Post, path, Some(&key), said)
            }
            Question::Restore { name, .. } => {
                let path = backup::RESTORE.replace("{name}", &name);
                let said = Some("The server starts again and restores it");
                self.console.act(about, Method::Post, path, nothing, said)
            }
            Question::SignOut { id, .. } => {
                let path = people::SIGN_OUT.replace("{id}", &id.to_string());
                let said = Some("Signed out");
                self.console.act(about, Method::Post, path, nothing, said)
            }
            Question::RemoveAccount { id, .. } => {
                self.subject = None;
                let path = people::PERSON.replace("{id}", &id.to_string());
                let said = Some("Deleted");
                self.console.act(about, Method::Delete, path, nothing, said)
            }
            Question::RemoveDevice { account, id, .. } => {
                let path = people::DEVICE
                    .replace("{id}", &account.to_string())
                    .replace("{device}", &id.to_string());
                let said = Some("Signed out");
                self.console.act(about, Method::Delete, path, nothing, said)
            }
            Question::RemoveLibrary { id, .. } => {
                self.subject = None;
                let path = libraries::LIBRARY.replace("{id}", &id.to_string());
                let said = Some("Deleted");
                self.console.act(about, Method::Delete, path, nothing, said)
            }
            Question::ResetLibrary { id, .. } => {
                let path = libraries::RESET.replace("{id}", &id.to_string());
                self.console.act(about, Method::Post, path, nothing, None)
            }
            Question::StartFromNothing => {
                let path = backup::START_FROM_NOTHING.to_owned();
                let said = Some("Everything is gone. The server starts again");
                self.console.act(about, Method::Post, path, nothing, said)
            }
            Question::RemoveBackup { name, .. } => {
                self.subject = None;
                let path = backup::BACKUP.replace("{name}", &name);
                let said = Some("Removed");
                self.console.act(about, Method::Delete, path, nothing, said)
            }
        }
    }

    /// Artwork that is shown for the first time.
    fn new_pictures(&mut self) -> Vec<String> {
        let watching = self.console.activity.iter().flat_map(|a| &a.watching);
        let behind = watching.filter_map(|one| one.backdrop);
        let shown = self.console.review.pictures().cloned();
        let shown = behind.map(activity::picture).chain(shown);
        shown
            .filter(|path| self.pictures.insert(path.clone()))
            .collect()
    }
}

/// Asks for the folders in a folder of the server.
fn look_into(path: Option<String>) -> Vec<Request> {
    let path = path.unwrap_or_default();
    let place = match path.as_str() {
        "" => libraries::FOLDERS.to_owned(),
        path => format!("{}?in={}", libraries::FOLDERS, crate::escape(path)),
    };
    let ask = Ask::Folders(path);
    vec![Request {
        ask,
        method: Method::Get,
        path: place,
        body: None,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(effects: &[Effect]) -> Vec<String> {
        let asked = effects.iter().filter_map(|effect| match effect {
            Effect::Ask(request) => Some(request.path.clone()),
            _ => None,
        });
        asked.collect()
    }

    fn desk() -> Desk {
        let mut desk = Desk::new(Place::default(), Access::all());
        desk.update(Message::Tick(Clock::new(1_000_000, 0)));
        desk
    }

    #[test]
    fn a_backup_of_another_server_joins_the_others() {
        let mut desk = desk();
        let effects = desk.update(Message::BringBackup);
        assert_eq!(effects, [Effect::Bring(backup::UPLOAD.into())]);
        assert!(desk.is_bringing);
        desk.update(Message::Brought(None));
        assert!(!desk.is_bringing, "they changed their mind");
        assert!(desk.console.notices().is_empty());
        let refused = r#"{"error":{"message":"This is no backup"}}"#;
        let refused = Ok((422, refused.to_owned()));
        desk.update(Message::Brought(Some(refused)));
        assert!(desk.console.notices()[0].wrong);
        let all = backup::Backups {
            folder: "/b".into(),
            ..Default::default()
        };
        let all = serde_json::json!({ "status": "success", "data": all });
        desk.update(Message::Brought(Some(Ok((200, all.to_string())))));
        assert_eq!(desk.console.backups.as_ref().unwrap().folder, "/b");
    }

    #[test]
    fn nobody_starts_from_nothing_by_a_slip() {
        let mut desk = desk();
        let ask = Message::Ask(Question::StartFromNothing);
        assert_eq!(asked(&desk.update(ask.clone())), Vec::<String>::new());
        desk.update(Message::No);
        assert_eq!(asked(&desk.update(Message::Yes)), Vec::<String>::new());
        desk.update(ask);
        let sent = asked(&desk.update(Message::Yes));
        assert_eq!(sent, [backup::START_FROM_NOTHING]);
    }

    #[test]
    fn a_line_of_the_log_is_explained_where_the_log_is() {
        let mut desk = desk();
        desk.update(Message::Look(Subject::Line(7)));
        assert_eq!(desk.page(), Page::Log);
        assert!(desk.is_subject(&Subject::Line(7)));
        desk.update(Message::Look(Subject::Line(7)));
        assert_eq!(desk.subject, None, "whoever chooses it again is done");
        assert_eq!(desk.page(), Page::Log);
    }

    #[test]
    fn a_setting_that_helps_is_shown_where_it_belongs() {
        let mut desk = desk();
        for (key, page, tab) in [
            ("metadata.tmdb_key", Page::Metadata, Tab::default()),
            ("scanning.watch.every", Page::Libraries, Tab::Scanning),
            ("database.address", Page::AllSettings, Tab::default()),
        ] {
            let key = key.to_owned();
            let remedy = health::Remedy::OpenSetting { key: key.clone() };
            desk.update(Message::Remedy(remedy));
            assert_eq!((desk.page(), desk.tab), (page, tab), "{key}");
            assert!(desk.is_subject(&Subject::Setting(key)));
        }
        assert_eq!(desk.section.as_deref(), Some("database"));
    }

    #[test]
    fn whoever_is_led_to_a_setting_can_change_it_at_once() {
        let mut desk = desk();
        let key = "metadata.tmdb_key".to_owned();
        let show = Effect::Show(key.clone());
        let help = health::Remedy::OpenSetting { key };
        let effects = desk.update(Message::Remedy(help.clone()));
        assert!(!effects.contains(&show), "there is no row yet");
        let settings = ferrex_settings::Settings::default();
        let view = ferrex_settings::wire::SettingsView::new(
            &settings,
            &settings,
            1,
            vec![],
            "/c".into(),
        );
        let body = serde_json::json!({ "status": "success", "data": view });
        let body = body.to_string();
        let answer = Message::Answered(Ask::Settings, Ok((200, body)));
        assert!(desk.update(answer.clone()).contains(&show));
        assert!(!desk.update(answer).contains(&show), "once is enough");
        assert!(desk.update(Message::Remedy(help)).contains(&show));
    }

    #[test]
    fn details_that_are_pushed_shut_close_unless_somebody_writes_there() {
        let mut desk = desk();
        desk.update(Message::Open(Page::Libraries));
        let films = Subject::Library(Uuid::from_u128(1));
        desk.update(Message::Look(films));
        desk.update(Message::Shut);
        assert_eq!(desk.subject, None);
        desk.update(Message::WriteLibrary(None));
        desk.update(Message::Shut);
        assert!(desk.library.is_some());
    }

    #[test]
    fn typing_a_value_explains_its_setting() {
        let mut desk = desk();
        desk.update(Message::Open(Page::AllSettings));
        let key = "scanning.watch.every";
        let effects = desk.update(Message::Type(key.into(), "5".into()));
        assert!(desk.is_subject(&Subject::Setting(key.into())));
        assert_eq!(asked(&effects).len(), 1, "who changed it before");
        // Going on typing asks nothing more.
        let effects = desk.update(Message::Type(key.into(), "50".into()));
        assert_eq!(effects, []);
        assert!(desk.is_subject(&Subject::Setting(key.into())));
    }

    /// A desk whose page for people is open.
    fn with_people() -> Desk {
        let mut desk = desk();
        desk.update(Message::Open(Page::People));
        let people = r#"{"accounts":[],"libraries":[],"roles":[{"id":
            "00000000-0000-0000-0000-00000000000b","name":"user","help":null}]}"#;
        let body = format!(r#"{{"status":"success","data":{people}}}"#);
        desk.update(Message::Answered(Ask::People, Ok((200, body))));
        desk
    }

    fn refused() -> Answer {
        let why = r#"{"error":{"message":"The name is taken"}}"#;
        Ok((409, why.to_owned()))
    }

    /// The form that was just sent.
    fn form(effects: &[Effect]) -> Ask {
        let [Effect::Ask(request)] = effects else {
            panic!("{effects:?}")
        };
        request.ask.clone()
    }

    #[test]
    fn a_form_hears_only_what_came_of_itself() {
        let mut desk = with_people();
        let [ben, clara] = ["Ben", "Clara"].map(|name| {
            desk.update(Message::WriteAccount(None));
            for edit in [
                people::Edit::Name(name.into()),
                people::Edit::Password("secret words".into()),
            ] {
                desk.update(Message::EditAccount(edit));
            }
            form(&desk.update(Message::SaveAccount))
        });
        let told = |desk: &Desk| {
            let last = desk.console.notices().last().unwrap();
            (last.text.clone(), last.wrong)
        };
        desk.update(Message::Answered(ben, refused()));
        let open = desk.account.as_ref().unwrap();
        assert!(open.sending && open.wrong.is_none(), "that was Ben");
        let expected = "Ben is not saved. The name is taken.";
        assert_eq!(told(&desk), (expected.into(), true));

        // Whoever went on to something else still hears how it ended.
        desk.update(Message::Open(Page::Libraries));
        assert!(!desk.has_drafts());
        desk.update(Message::WriteLibrary(None));
        assert!(desk.has_drafts());
        desk.update(Message::Answered(clara, Ok((200, "{}".into()))));
        assert!(desk.library.is_some());
        assert_eq!(told(&desk), ("Clara is saved".into(), false));
    }

    #[test]
    fn an_account_is_saved_once_and_stays_open_if_it_is_refused() {
        let mut desk = with_people();
        desk.update(Message::WriteAccount(None));
        assert_eq!(desk.update(Message::SaveAccount), [], "it has no name");
        assert!(desk.account.as_ref().unwrap().wrong.is_some());
        for edit in [
            people::Edit::Name("Ben".into()),
            people::Edit::Password("secret words".into()),
        ] {
            desk.update(Message::EditAccount(edit));
        }
        let effects = desk.update(Message::SaveAccount);
        assert_eq!(asked(&effects), [people::PEOPLE]);
        assert_eq!(desk.update(Message::SaveAccount), [], "once is enough");
        desk.update(Message::Answered(form(&effects), refused()));
        let wrong = desk.account.as_ref().unwrap().wrong.as_deref();
        assert_eq!(wrong, Some("The name is taken"));
        let effects = desk.update(Message::SaveAccount);
        let ok = Ok((200, "{}".into()));
        let effects = desk.update(Message::Answered(form(&effects), ok));
        assert_eq!(desk.account, None);
        assert_eq!(asked(&effects), [people::PEOPLE], "the list has it now");
    }

    #[test]
    fn a_library_is_put_together_from_folders_that_are_there() {
        let mut desk = desk();
        desk.update(Message::Open(Page::Libraries));
        let effects = desk.update(Message::WriteLibrary(None));
        assert_eq!(asked(&effects), [libraries::FOLDERS]);
        let answer = |path: &str, folders: &str| {
            let body = format!(
                r#"{{"data":{{"path":"{path}","above":null,"folders":{folders},
                    "files":0}}}}"#
            );
            Ok((200, body))
        };
        let begin = Ask::Folders(String::new());
        let news = answer("/media", r#"["Films & more"]"#);
        desk.update(Message::Answered(begin, news));
        let place = desk.library.as_ref().unwrap().place.clone().unwrap();
        let inside = place.inside("Films & more");
        assert_eq!(inside, "/media/Films & more");
        let effects = desk.update(Message::LookInto(Some(inside.clone())));
        let expected = "/api/v1/admin/folders?in=%2Fmedia%2FFilms%20%26%20more";
        assert_eq!(asked(&effects), [expected]);
        // A folder that cannot be read leaves the others to choose from.
        let refused = r#"{"error":{"message":"The server may not read it"}}"#;
        let refused = Ok((403, refused.to_owned()));
        desk.update(Message::Answered(Ask::Folders(inside.clone()), refused));
        let draft = desk.library.as_ref().unwrap();
        assert!(draft.wrong.is_some() && draft.place.is_some());

        desk.update(Message::EditLibrary(libraries::Edit::Take(inside)));
        let effects = desk.update(Message::SaveLibrary);
        let [Effect::Ask(request)] = effects.as_slice() else {
            panic!()
        };
        assert_eq!(request.method, Method::Post);
        let body = request.body.as_deref().unwrap();
        assert!(
            body.contains(r#""folders":["/media/Films & more"]"#),
            "{body}"
        );
        let sent = request.ask.clone();
        desk.update(Message::Answered(sent, Ok((200, "{}".into()))));
        assert_eq!(desk.library, None);
    }

    #[test]
    fn nothing_is_deleted_without_a_yes() {
        let mut desk = desk();
        let question = Question::RemoveBackup {
            name: "a.tar".into(),
            made: "today".into(),
        };
        assert_eq!(desk.update(Message::Yes), [], "nobody asked anything");
        desk.update(Message::Ask(question.clone()));
        desk.update(Message::No);
        assert_eq!(desk.update(Message::Yes), []);
        desk.update(Message::Ask(question));
        let effects = desk.update(Message::Yes);
        let [Effect::Ask(request)] = effects.as_slice() else {
            panic!()
        };
        assert_eq!(request.method, Method::Delete);
        assert!(request.path.ends_with("/a.tar"), "{}", request.path);
    }
}
