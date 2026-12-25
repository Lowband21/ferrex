//! What somebody looks at in a console, and what follows from what they do.
//!
//! The desktop and the browser each draw a [`Desk`] in their own way and pass
//! [`Message`]s to [`Desk::update`]. They carry out the [`Effect`]s it
//! returns, and send [`Message::Tick`] about once a second while the console
//! is open.

use crate::{
    ask::{Answer, Ask, Method, Request, done},
    backup,
    clock::Clock,
    console::Console,
    health::{self, Weight},
    jobs::{self, Which},
    log::Level,
    page::{MENU, Page},
    people::{self, Draft},
    question::Question,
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
    /// What is typed into the search of the log.
    pub find: String,
    /// The one field with a secret whose text can be read at the moment.
    pub revealed: Option<String>,
    /// Something that waits for a yes.
    pub question: Option<Question>,
    /// Artwork that was asked for.
    pictures: BTreeSet<Uuid>,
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
    /// Shows what one person watched, or everybody.
    Person(Option<String>),
    /// Something was typed into the search for a film or series.
    Title(String),
    /// Goes further back in what was watched.
    OlderViewings,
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
    /// This artwork is shown for the first time.
    Picture(Uuid),
    /// Fetch this file and save it, and come back with [`Message::Saved`].
    Save(Download),
    /// Put this on the clipboard.
    Copy(String),
    /// Show what was open before.
    Leave,
}

impl Desk {
    /// A console that has not asked anything yet.
    pub fn new(place: Place) -> Self {
        Self {
            place,
            ..Self::default()
        }
    }

    /// The page that is open.
    pub fn page(&self) -> Page {
        self.console.page()
    }

    /// Whether changes would be lost.
    pub fn has_drafts(&self) -> bool {
        self.console.settings.bar().is_some()
    }

    /// Something happened. Returns what to do about it.
    pub fn update(&mut self, message: Message) -> Vec<Effect> {
        let requests = match message {
            Message::Tick(clock) => self.console.tick(clock),
            Message::Answered(Ask::Account, answer) => self.saved(answer),
            Message::Answered(ask, answer) => self.console.answer(ask, answer),
            Message::Leave => return vec![Effect::Leave],
            Message::Open(page) => self.open(page),
            Message::Search(text) => {
                self.subject = None;
                self.search = text;
                Vec::new()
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
                // Whoever changed somebody still wants to look at them.
                if self.account.take().is_none() {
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
                self.tab = tab;
                self.look_back()
            }
            Message::WriteAccount(id) => {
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
        effects
    }

    /// What the menu says about a page.
    pub fn news(&self, page: Page) -> News {
        let console = &self.console;
        let needs = |start: &str| {
            let needs = console.health.iter().flat_map(|one| &one.needs);
            let mut heavy = needs.filter(|n| n.weight >= Weight::Attention);
            heavy.any(|need| need.key.starts_with(start))
        };
        let count = match page {
            Page::Activity => {
                let now = console.activity.as_ref();
                now.map_or(0, |now| now.watching.len() as u64)
            }
            Page::Jobs => {
                let work = console.jobs.iter().flat_map(|jobs| &jobs.work);
                work.map(|one| one.running).sum()
            }
            _ => 0,
        };
        let warns = match page {
            Page::Libraries => needs("folder:"),
            Page::Metadata => needs("metadata:"),
            Page::Backups => needs("backup:"),
            Page::Playback => needs("conversion:"),
            Page::AllSettings => needs("settings:"),
            _ => false,
        };
        News { count, warns }
    }

    /// How many things need somebody, for the sign at the top.
    pub fn alarms(&self) -> usize {
        let needs = self.console.health.iter().flat_map(|one| &one.needs);
        needs
            .filter(|need| need.weight >= Weight::Attention)
            .count()
    }

    /// The pages that fit what is typed into the search at the top.
    pub fn found_pages(&self) -> impl Iterator<Item = Page> {
        let wanted = self.search.trim().to_lowercase();
        let pages = MENU.iter().flat_map(|group| group.pages.iter().copied());
        pages
            .filter(|page| page.is_ready())
            .filter(move |page| page.title().to_lowercase().contains(&wanted))
    }

    fn open(&mut self, page: Page) -> Vec<Request> {
        self.search.clear();
        self.question = None;
        self.revealed = None;
        self.subject = None;
        self.account = None;
        self.tab = page.tabs().first().copied().unwrap_or_default();
        self.console.open(page)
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
        let (method, path) = match draft.id {
            None => (Method::Post, people::PEOPLE.to_owned()),
            Some(id) => {
                let path = people::PERSON.replace("{id}", &id.to_string());
                (Method::Put, path)
            }
        };
        let body = serde_json::to_string(&wanted).ok();
        vec![Request {
            ask: Ask::Account,
            method,
            path,
            body,
        }]
    }

    fn saved(&mut self, answer: Answer) -> Vec<Request> {
        let Some(draft) = &mut self.account else {
            return Vec::new();
        };
        draft.sending = false;
        match done(answer) {
            Ok(()) => {
                let said = format!("{} is saved", draft.name.trim());
                self.account = None;
                self.console.tell(said, false);
                // The list should have it at once.
                self.console.open(self.console.page())
            }
            Err(trouble) => {
                draft.wrong = Some(trouble.message);
                Vec::new()
            }
        }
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
            Tab::Accounts | Tab::Rules => return Vec::new(),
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
            health::Remedy::OpenSetting { key } => {
                let mut requests = self.open(Page::AllSettings);
                self.section = key.split('.').next().map(str::to_owned);
                requests.extend(self.update_setting(key));
                requests
            }
            health::Remedy::OpenLibrary { .. } => self.open(Page::Libraries),
            health::Remedy::OpenPlayback => self.open(Page::Playback),
            health::Remedy::LookAgain => {
                self.post("look again", health::LOOK_AGAIN, None)
            }
            health::Remedy::Unknown => Vec::new(),
        }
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
            Question::RemoveBackup { name, .. } => {
                self.subject = None;
                let path = backup::BACKUP.replace("{name}", &name);
                let said = Some("Removed");
                self.console.act(about, Method::Delete, path, nothing, said)
            }
        }
    }

    /// Artwork that is shown for the first time.
    fn new_pictures(&mut self) -> Vec<Uuid> {
        let watching = self.console.activity.iter().flat_map(|a| &a.watching);
        let shown = watching.filter_map(|one| one.backdrop);
        shown.filter(|id| self.pictures.insert(*id)).collect()
    }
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
        let mut desk = Desk::new(Place::default());
        desk.update(Message::Tick(Clock::new(1_000_000, 0)));
        desk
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

    #[test]
    fn an_account_is_saved_once_and_stays_open_if_it_is_refused() {
        let mut desk = desk();
        desk.update(Message::Open(Page::People));
        let people = r#"{"accounts":[],"libraries":[],"roles":[{"id":
            "00000000-0000-0000-0000-00000000000b","name":"user","help":null}]}"#;
        let body = format!(r#"{{"status":"success","data":{people}}}"#);
        desk.update(Message::Answered(Ask::People, Ok((200, body))));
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
        let refused = r#"{"error":{"message":"The name is taken"}}"#;
        let refused = Ok((409, refused.to_owned()));
        desk.update(Message::Answered(Ask::Account, refused));
        let wrong = desk.account.as_ref().unwrap().wrong.as_deref();
        assert_eq!(wrong, Some("The name is taken"));
        desk.update(Message::SaveAccount);
        let effects = desk
            .update(Message::Answered(Ask::Account, Ok((200, "{}".into()))));
        assert_eq!(desk.account, None);
        assert_eq!(asked(&effects), [people::PEOPLE], "the list has it now");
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
