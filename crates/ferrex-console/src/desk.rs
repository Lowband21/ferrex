//! What somebody looks at in a console, and what follows from what they do.
//!
//! The desktop and the browser each draw a [`Desk`] in their own way and pass
//! [`Message`]s to [`Desk::update`]. They carry out the [`Effect`]s it
//! returns, and send [`Message::Tick`] about once a second while the console
//! is open.

mod stacks;
mod with_others;

use crate::{
    Mood,
    access::{self, Access},
    activity,
    ask::{Answer, Ask, Method, Request, done, read},
    backup,
    changes::Area,
    clock::Clock,
    connections::{
        self, Connected, Connections, NewKey, Part,
        draft::{Draft as Link, Edit as How},
    },
    console::Console,
    find,
    health::{self, Need, Weight},
    jobs::{self, Which},
    libraries::{self, Order, Place as Folder},
    log::Level,
    origins::{self, Switch},
    page::Page,
    people::{self, Draft},
    question::{Lost, Question},
    review::{Group, Verdict},
    shares::{self, Pause},
    sharing::{self, draft::Draft as Sharing},
    sources::{
        self, About,
        draft::{ANSWER, Draft as Source},
    },
};
use ferrex_api_types::api::{
    routes::v1::admin::playback, types::playback::WatchingKey,
};
use ferrex_settings::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

pub use crate::page::Tab;
pub use stacks::Stack;
pub use with_others::{FIRST, Middle, Start};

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
    /// Something that is connected, by its kind and its id.
    Connection(Part, String),
    /// A title that the open source offers, by its id.
    Offer(Uuid),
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
    /// Whether nobody asked for that.
    unasked: bool,
    /// The open part of the page, if it has several.
    pub tab: Tab,
    /// Administrator-only setup. Discarded when the tab closes.
    pub broadcast: crate::broadcast::Panel,
    /// An account that somebody adds or changes, beside the page instead of
    /// an explanation.
    pub account: Option<Draft>,
    /// The same for a library.
    pub library: Option<libraries::Draft>,
    /// Last library viewed on Playback markers during this visit.
    marker_library: Option<Uuid>,
    /// The same for something that is connected.
    pub connection: Option<Link>,
    /// A source that somebody connects or changes, in the middle of its page.
    pub source: Option<Source>,
    /// Another login for the open source, which refuses the one it has.
    pub login: Option<Source>,
    /// A share that somebody makes or changes.
    pub share: Option<Sharing>,
    /// One whose invitation was on its way when they left.
    left: Option<Sharing>,
    /// Whether somebody has gone back to the list of sources, where there is
    /// no room for more beside it.
    at_list: bool,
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
    /// The user opened the list of outstanding server problems.
    pub reviewing_issues: bool,
    /// Something that waits for a yes.
    pub question: Option<Question>,
    /// Where somebody wants to go once they agree to lose what they typed.
    next: Option<Message>,
    /// Whether a backup of another server is on its way to this one.
    pub is_bringing: bool,
    /// Where the artwork is that was asked for.
    pictures: BTreeSet<String>,
    /// What to write into the search while it is empty.
    finds: String,
}

/// One current health finding. The action is already filtered for this
/// account. Both consoles display the same list and the same remedies.
#[derive(Debug, Clone)]
pub struct Issue {
    /// The affected service.
    pub title: String,
    /// The latest information about it.
    pub detail: String,
    /// Label, action and whether that action is already in progress.
    pub remedy: Option<(&'static str, Message, bool)>,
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
    /// A local edit or explicit save on the Live TV tab.
    Broadcast(crate::broadcast::Action),
    /// Leaves the console. What was typed there waits.
    Leave,
    /// Leaves it for good, with everything that was typed there.
    SignOut,
    /// Opens a page.
    Open(Page),
    /// Opens Live TV from the search at the top.
    OpenBroadcast,
    /// Something was typed into the search at the top.
    Search(String),
    /// Opens a section of all settings.
    Section(String),
    /// Explains something on the right, or no longer.
    Look(Subject),
    /// Closes the details on the right.
    Close,
    /// Somebody pushed the pane with the details shut or pressed Escape. What
    /// they are writing there stays.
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
    /// Opens a page of the documentation.
    Read(&'static str),
    /// No browser took that page.
    NoBrowser(&'static str),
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
    /// Begins a new library with a folder that is known already.
    FillLibrary(libraries::Kind, String),
    /// Begins something new of this kind.
    Connect(Part),
    /// Begins a change of something that is connected.
    Reconnect(Part, String),
    /// Begins a new address for a program that was connected by hand.
    Renew(String),
    /// Something about it was typed or chosen.
    EditConnection(How),
    /// Has the server look at the program, or send a test.
    TryDraft,
    /// Saves it.
    SaveConnection,
    /// Finds out whether something that is connected works.
    Try(Part, String),
    /// Begins a new source, or a change of the one with this id.
    WriteSource(Option<Uuid>),
    /// Begins to use an invitation of a friend's server.
    JoinServer,
    /// Something about it was typed.
    EditSource(sources::draft::Edit),
    /// Finds out whether it works, and saves nothing.
    TrySource,
    /// Saves it.
    SaveSource,
    /// Lets titles play from a source, or not.
    SwitchSource(Uuid, bool),
    /// Decides who may watch from it.
    LetWatch(Uuid, sources::viewers::Who),
    /// Looks through the catalogue of a source now, or stops that.
    LookThrough(Uuid, bool),
    /// Shows a part of a source.
    OpenSource(Uuid, Tab),
    /// Shows a part of a share.
    OpenShare(Uuid, Tab),
    /// Goes back to the list of both, where only one of them has room.
    ToList,
    /// Shows series instead of films, in what a source offers or in what a
    /// friend sees.
    ShowSeries(bool),
    /// Shows these titles of the open source in its catalogue.
    Offers(origins::Asked),
    /// Shows titles that nobody can be sure about: those of one source, or
    /// of all, and one of them.
    Unclear(Option<Uuid>, Option<Uuid>),
    /// Something was typed for a source that refuses its login.
    EditLogin(sources::draft::Edit),
    /// Tries that, and saves it if it works.
    SaveLogin,
    /// Something in the catalogue of the open source.
    Catalogue(sources::catalogue::Action),
    /// Something about what is taken from it.
    Taking(sources::rules::Action),
    /// Begins a new share, or a change of the one with this id.
    WriteShare(Option<Uuid>),
    /// Begins a new share that allows the same as this one, or makes another
    /// invitation for one that nobody has used.
    InviteAgain(Uuid),
    /// Something about it was typed or chosen.
    EditShare(sharing::draft::Edit),
    /// Looks for a title to share.
    FindToShare,
    /// Shows more of what the other side sees.
    MoreToShare,
    /// Saves the share.
    SaveShare,
    /// Lets the server in that asks for it.
    Agree(Uuid),
    /// Stops a share for a while, or lets it go on.
    PauseShare(Uuid, bool),
    /// Lets somebody else watch in place of this viewer.
    FreeViewer(Uuid, String),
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
    /// Compare album editions or confirm an individual MusicBrainz decision.
    AlbumReview(crate::review::albums::Input),
    /// A local metadata search, edit or preview.
    LocalReview(crate::review::local::Action),
    /// Preview, filter, or explicitly confirm a watched-status change.
    ReviewProgress(crate::review::progress::Action),
    /// Cut-specific playback timing and library analysis controls.
    MarkerReview(crate::review::markers::Action),
    /// Goes further back in them.
    OlderReview,
    /// Looks at one of them.
    Pick(String),
    /// Adds one to those that are decided about together, or takes it out.
    Also(String),
    /// Select other visible local proposals for this series or library.
    PickRelated,
    /// Chooses a title for it, by its number.
    ChooseTitle(u64),
    /// Something was typed into the search for another title.
    TypeTitle(String),
    /// Searches for it.
    FindTitle,
    /// Compare the publisher's proposed release with a managed Shoko file.
    CompareShoko,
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
    /// Goes on without the backups that are missing.
    GoOn,
    /// Asks before something that cannot be taken back.
    Ask(Question),
    /// The answer was yes.
    Yes,
    /// The answer was no, or somebody closed what lies on top.
    No,
    /// Opens or closes the server health list without navigating.
    Issues(bool),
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
    /// Open this address in a browser, or come back with
    /// [`Message::NoBrowser`].
    Browse(&'static str),
    /// Bring the row of this setting into view, and the keyboard to its
    /// control. The page that has it is open.
    Show(String),
    /// Bring the part of the page with this name into view. The keyboard
    /// stays where it is.
    Reveal(&'static str),
    /// Show what was open before, or sign out if there is nothing else.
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

    fn in_broadcast(&self) -> bool {
        self.page() == Page::Libraries && self.tab == Tab::Broadcast
    }

    /// Whether something would be lost if somebody went away now.
    pub fn has_drafts(&self) -> bool {
        self.loses(&Message::SignOut).is_some() || !self.sent.is_empty()
    }

    /// What nobody has saved and would be lost with this.
    fn loses(&self, message: &Message) -> Option<Lost> {
        let editor = &self.console.review.markers;
        if self.page() == Page::PlaybackMarkers
            && editor.unsaved()
            && (self.ends_form(message)
                || matches!(message, Message::MarkerReview(action) if action.navigates()))
        {
            let what = "your playback marker changes".to_owned();
            return Some(if editor.busy() {
                Lost::Sent(what)
            } else {
                Lost::Typed(what)
            });
        }
        if !self.ends_form(message) {
            return None;
        }
        if self.tab == Tab::Broadcast && self.broadcast.dirty() {
            let what = "your Live TV settings".to_owned();
            return Some(if self.broadcast.busy() {
                Lost::Sent(what)
            } else {
                Lost::Typed(what)
            });
        }
        let form = self.unsaved();
        if form.is_some() || !matches!(message, Message::SignOut) {
            return form;
        }
        // Those wait on their page, as long as somebody can come back.
        if self.has_new_key() || self.console.sharing.has_new_link() {
            return Some(Lost::New);
        }
        self.console.settings.bar().map(|_| Lost::Settings)
    }

    /// What is typed or chosen in the form beside the page and would be lost
    /// with it.
    pub(crate) fn unsaved(&self) -> Option<Lost> {
        // Nobody can see or save it there any more.
        if self.console.is_denied(self.page()) {
            return None;
        }
        let account = self.account.as_ref();
        let library = self.library.as_ref();
        // A new key, or a new address, waits until somebody comes back.
        let link = self.connection.as_ref().filter(|_| !self.has_new_key());
        let source = self.source.as_ref();
        let login = self.login.as_ref();
        let share = self.share.as_ref();
        let sources = &self.console.sources;
        let forms = [
            account.map(|one| (one.unsaved(), one.sending)),
            library.map(|one| (one.unsaved(), one.sending)),
            link.map(|one| (one.unsaved(), one.sending)),
            source.map(|one| (one.unsaved(), one.sending)),
            login.map(|one| (one.unsaved(), one.sending)),
            share.map(|one| (one.unsaved(), one.sending)),
            Some((sources.unsaved(), sources.rules.is_saving())),
        ];
        let mut forms = forms.into_iter().flatten();
        forms.find_map(|(what, sending)| {
            what.map(|what| match sending {
                true => Lost::Sent(what),
                false => Lost::Typed(what),
            })
        })
    }

    /// Whether the form beside the page goes away with this.
    fn ends_form(&self, message: &Message) -> bool {
        match message {
            Message::SignOut
            | Message::Open(_)
            | Message::FillLibrary(..)
            | Message::Reconnect(..)
            | Message::Renew(_)
            | Message::InviteAgain(_)
            | Message::Unclear(..)
            | Message::FindWatched(_)
            | Message::FindLines(_) => true,
            Message::OpenBroadcast => self.may(message) && !self.in_broadcast(),
            // The parts of a source, and those of a share, are about the
            // same thing, so what somebody has written waits there.
            Message::Tab(_) => self.page() != Page::Sources,
            Message::OpenSource(id, _) => !self.is_in_source(*id),
            Message::OpenShare(id, _) => !self.is_in_share(*id),
            // Nor does a title end what somebody writes about the rules that
            // take it.
            Message::Look(Subject::Offer(_)) => self.page() != Page::Sources,
            Message::Look(subject) => {
                !matches!(subject, Subject::Setting(_))
                    && !self.is_subject(subject)
            }
            Message::WriteAccount(id) => !self.writes_account(*id),
            Message::WriteLibrary(id) => !self.writes_library(*id),
            Message::Connect(part) => !self.writes_new(*part),
            // Somebody who changes their mind about its kind loses nothing.
            Message::WriteSource(None) | Message::JoinServer => {
                !self.writes_source(None)
            }
            Message::WriteSource(Some(id)) => {
                !self.writes_source(Some(*id)) && !self.is_in_source(*id)
            }
            Message::WriteShare(id) => !self.writes_share(*id),
            Message::ReviewLibrary(_) => self.page() != Page::Review,
            Message::Remedy(remedy) => !matches!(
                remedy,
                health::Remedy::LookAgain | health::Remedy::Unknown
            ),
            _ => false,
        }
    }

    /// Whether the form beside the page is about this account, or about a new
    /// one.
    fn writes_account(&self, id: Option<Uuid>) -> bool {
        let open = self.account.as_ref().filter(|one| !one.sending);
        open.is_some_and(|one| one.id == id)
    }

    /// The same for a library.
    fn writes_library(&self, id: Option<Uuid>) -> bool {
        let open = self.library.as_ref().filter(|one| !one.sending);
        open.is_some_and(|one| one.id == id)
    }

    /// Whether it is about something new of this kind.
    fn writes_new(&self, part: Part) -> bool {
        let open = self.connection.as_ref().filter(|one| !one.sending);
        open.is_some_and(|one| one.part == part && one.id.is_none())
    }

    /// Something happened. Returns what to do about it.
    pub fn update(&mut self, message: Message) -> Vec<Effect> {
        if matches!(
            message,
            Message::Remedy(_)
                | Message::ReviewLibrary(_)
                | Message::GoOn
                | Message::Open(_)
                | Message::OpenBroadcast
                | Message::Leave
                | Message::SignOut
        ) {
            self.reviewing_issues = false;
        }
        if let Some(lost) = self.loses(&message) {
            self.question = Some(Question::Leave(lost));
            self.next = Some(message);
            return Vec::new();
        }
        let mut effects = self.act(message);
        // The server may answer while somebody still thinks about that. Once
        // nothing would be lost any more, they go on without an answer.
        if let Some(Question::Leave(_)) = &self.question {
            let lost = self.next.as_ref().and_then(|next| self.loses(next));
            self.question = lost.map(Question::Leave);
            if self.question.is_none()
                && let Some(next) = self.next.take()
            {
                effects.extend(self.act(next));
            }
        }
        effects
    }

    fn act(&mut self, message: Message) -> Vec<Effect> {
        let requests = match message {
            Message::Tick(clock) => self.console.tick(clock),
            Message::Broadcast(action)
                if self.tab == Tab::Broadcast
                    && self.console.access.is_administrator() =>
            {
                // A reveal belongs to this editor, never the next source.
                use crate::broadcast::Action;
                if matches!(
                    action,
                    Action::Back
                        | Action::Edit(_)
                        | Action::Review(_)
                        | Action::Options
                ) {
                    self.revealed = None;
                }
                self.broadcast.edit(action)
            }
            Message::Broadcast(_) => vec![],
            Message::Answered(Ask::Broadcast(number), answer) => {
                if self.console.access.is_administrator() {
                    self.broadcast.answer(number, answer)
                }
                vec![]
            }
            Message::Answered(Ask::Form(number), answer) => {
                self.saved(number, answer)
            }
            Message::Answered(Ask::Folders(path), answer) => {
                if self
                    .library
                    .as_ref()
                    .is_some_and(|d| d.kind != libraries::Kind::Music)
                {
                    self.looked_into(&path, answer);
                }
                Vec::new()
            }
            Message::Answered(Ask::MusicFolders(path), answer) => {
                if self
                    .library
                    .as_ref()
                    .is_some_and(|d| d.kind == libraries::Kind::Music)
                {
                    self.looked_into(&path, answer);
                }
                Vec::new()
            }
            Message::Answered(Ask::Connection(number), answer) => {
                self.connected(number, answer)
            }
            Message::Answered(Ask::Trial(number), answer) => {
                self.tried(number, answer);
                Vec::new()
            }
            Message::Answered(Ask::Source(number, About::Form), answer) => {
                self.source_saved(number, answer)
            }
            Message::Answered(Ask::Source(number, About::Join), answer) => {
                self.joined(number, answer)
            }
            Message::Answered(
                Ask::Share(number, sharing::About::Form),
                answer,
            ) => self.share_saved(number, answer),
            Message::Answered(
                Ask::Share(number, sharing::About::Titles),
                answer,
            ) => {
                if let Some(draft) = &mut self.share {
                    draft.hear_titles(number, read(answer));
                }
                Vec::new()
            }
            Message::Answered(
                Ask::Share(number, sharing::About::Seen),
                answer,
            ) => {
                self.console.sharing.hear_seen(number, read(answer));
                Vec::new()
            }
            Message::Answered(Ask::Source(number, About::Trial), answer) => {
                let draft = self.source.as_mut();
                if let Some(draft) = draft.filter(|one| one.expects(number)) {
                    draft.tried(read(answer));
                }
                Vec::new()
            }
            Message::Answered(ask, answer) => {
                let libraries = ask == Ask::Libraries;
                let is_list = libraries || ask == Ask::People;
                let mut requests = self.console.answer(ask, answer);
                if is_list {
                    self.catch_up();
                }
                if libraries && self.page() == Page::PlaybackMarkers {
                    requests.extend(self.start_markers());
                }
                requests
            }
            Message::Leave | Message::SignOut => {
                if matches!(message, Message::SignOut) {
                    self.broadcast.close();
                }
                self.console.review.markers.dismiss_edge();
                return vec![Effect::Leave];
            }
            Message::Open(page) => self.open(page),
            Message::OpenBroadcast
                if !self.console.access.is_administrator() =>
            {
                Vec::new()
            }
            // Going back to the same source must not reload a saved copy
            // over the form that was left behind the search.
            Message::OpenBroadcast if self.in_broadcast() => {
                self.search.clear();
                self.subject = None;
                self.revealed = None;
                self.console.search(false)
            }
            Message::OpenBroadcast => {
                self.open_at(Page::Libraries, Tab::Broadcast)
            }
            Message::Search(text) => {
                if self.in_broadcast() {
                    self.revealed = None;
                }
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
            Message::Look(subject)
                if self.is_subject(&subject) && !self.explains_unasked() =>
            {
                if !self.is_writing() {
                    self.subject = None;
                }
                Vec::new()
            }
            Message::Look(subject) => self.look(subject),
            Message::Close => {
                self.close();
                Vec::new()
            }
            Message::Shut => {
                // What somebody is writing does not go away with a pane.
                if !self.is_writing() {
                    self.look_away();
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
            Message::Copy(text) => {
                self.console.sharing.copied(&text);
                return vec![Effect::Copy(text)];
            }
            Message::Read(page) => return vec![Effect::Browse(page)],
            Message::NoBrowser(page) => {
                let words = format!("Open {page} in a browser.");
                self.console.tell(words, true);
                Vec::new()
            }
            Message::Tab(tab) => self.open_tab(tab),
            // Whoever wants to write what is open goes on there.
            Message::WriteAccount(id) if self.writes_account(id) => Vec::new(),
            Message::WriteLibrary(id) if self.writes_library(id) => Vec::new(),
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
                let mut requests = Vec::new();
                if let Some(draft) = &mut self.library {
                    let music = draft.kind == libraries::Kind::Music;
                    draft.edit(edit);
                    if music != (draft.kind == libraries::Kind::Music) {
                        draft.place = None;
                        draft.path.clear();
                        draft.folders.clear();
                        requests = look_into(None, !music);
                    }
                }
                requests
            }
            Message::LookInto(path) => look_into(
                path,
                self.library
                    .as_ref()
                    .is_some_and(|d| d.kind == libraries::Kind::Music),
            ),
            Message::SaveLibrary => self.save_library(),
            Message::FillLibrary(kind, folder) => {
                let mut requests = self.open(Page::Libraries);
                requests.extend(self.write_library(None));
                self.library = Some(
                    libraries::Draft::with(kind, folder)
                        .presets(self.console.libraries.as_ref()),
                );
                requests
            }
            // It would take the place of what can be seen only once.
            Message::Connect(_)
            | Message::Reconnect(..)
            | Message::Renew(_)
                if self.has_new_key() =>
            {
                let words = "Copy what is new first, and then choose Done.";
                self.console.tell(words.into(), true);
                Vec::new()
            }
            Message::Connect(part) if self.writes_new(part) => Vec::new(),
            Message::Connect(part) => {
                self.subject = None;
                self.revealed = None;
                self.connection = Some(Link::new(part));
                Vec::new()
            }
            Message::Reconnect(part, id) => {
                self.revealed = None;
                let all = self.console.connections.as_ref();
                self.connection = all.and_then(|all| Link::of(all, part, &id));
                Vec::new()
            }
            Message::Renew(id) => {
                self.revealed = None;
                let all = self.console.connections.as_ref();
                self.connection = all.and_then(|all| Link::renewed(all, &id));
                Vec::new()
            }
            Message::EditConnection(edit) => self.edit_connection(edit),
            Message::TryDraft => self.send_connection(Link::try_it),
            Message::SaveConnection => self.send_connection(Link::save),
            Message::Try(part, id) => self.try_connection(part, &id),
            Message::WriteSource(None) if self.writes_source(None) => {
                self.turn_source(false)
            }
            Message::JoinServer if self.writes_source(None) => {
                self.turn_source(true)
            }
            Message::WriteSource(id) => self.write_source(id),
            Message::JoinServer => {
                let requests = self.write_source(None);
                self.source = Some(Source::friend(self.own_name()));
                requests
            }
            Message::EditSource(edit) => {
                if let Some(draft) = &mut self.source {
                    draft.edit(edit);
                }
                Vec::new()
            }
            Message::TrySource => self.send_source(Source::try_it),
            Message::SaveSource => self.send_source(Source::save),
            Message::EditLogin(edit) => {
                if let Some(draft) = &mut self.login {
                    draft.edit(edit);
                }
                Vec::new()
            }
            Message::SaveLogin => {
                self.forms += 1;
                let number = self.forms;
                let draft = self.login.as_mut();
                let save = draft.and_then(|one| one.save(number));
                save.into_iter().collect()
            }
            Message::SwitchSource(id, enabled) => {
                let path = origins::SWITCH.replace("{id}", &id.to_string());
                let (about, now) = (format!("switch {id}"), Switch { enabled });
                self.console.act(about, Method::Put, path, Some(&now), None)
            }
            Message::LetWatch(id, who) => {
                let people = self.console.people.as_ref();
                self.console.sources.let_watch(id, who, people)
            }
            Message::LookThrough(id, begins) => {
                let path = origins::REFRESH.replace("{id}", &id.to_string());
                let method = match begins {
                    true => Method::Post,
                    false => Method::Delete,
                };
                let nothing: Option<&()> = None;
                let about = format!("look {id}");
                self.console.act(about, method, path, nothing, None)
            }
            Message::OpenSource(id, tab) => self.open_source(id, tab),
            Message::OpenShare(id, tab) => self.open_share(id, tab),
            Message::ToList => {
                self.at_list = true;
                self.subject = None;
                Vec::new()
            }
            Message::ShowSeries(series) => {
                if self.tab.is_of_a_share() || self.share.is_some() {
                    self.console.sharing.series = series;
                    Vec::new()
                } else {
                    self.console.sources.show_kind(series)
                }
            }
            Message::Offers(asked) => {
                self.subject = None;
                self.tab = Tab::Catalogue;
                self.console.sources.show_titles(asked)
            }
            Message::Unclear(source, offer) => {
                // The page asks for everything else if it is not open yet.
                let mut requests = match self.page() {
                    Page::Review => Vec::new(),
                    _ => self.open(Page::Review),
                };
                requests.extend(self.console.review.look_at(source, offer));
                requests
            }
            Message::Catalogue(action) => self.console.sources.browse(action),
            Message::Taking(action) => self.console.sources.rule(action),
            Message::WriteShare(id) if self.writes_share(id) => Vec::new(),
            Message::WriteShare(None) => {
                let draft = Sharing::new(self.own_name());
                self.write_share(draft)
            }
            Message::WriteShare(Some(id)) => self.change_share(id),
            Message::InviteAgain(id) => self.invite_again(id),
            Message::EditShare(edit) => {
                // Whoever changes something of an open share begins with it
                // as it is.
                let mut requests = Vec::new();
                if self.share.is_none()
                    && let Some(id) = self.console.sharing.open()
                {
                    requests = self.change_share(id.id);
                }
                let clock = *self.console.clock();
                if let Some(draft) = &mut self.share {
                    draft.edit(edit, &clock);
                }
                requests
            }
            Message::MoreToShare => {
                self.console.sharing.more().into_iter().collect()
            }
            Message::FindToShare => {
                self.forms += 1;
                let number = self.forms;
                let draft = self.share.as_mut();
                let search = draft.and_then(|one| one.search(number));
                search.into_iter().collect()
            }
            Message::SaveShare => {
                self.forms += 1;
                let (number, clock) = (self.forms, *self.console.clock());
                let draft = self.share.as_mut();
                let save = draft.and_then(|one| one.save(number, &clock));
                save.into_iter().collect()
            }
            Message::Agree(id) => {
                let path = shares::AGREE.replace("{id}", &id.to_string());
                let nothing: Option<&()> = None;
                let said = Some("They can play from here now");
                let about = format!("agree {id}");
                self.console.act(about, Method::Post, path, nothing, said)
            }
            Message::PauseShare(id, paused) => {
                let path = shares::PAUSE.replace("{id}", &id.to_string());
                let (about, now) = (format!("pause {id}"), Pause { paused });
                self.console.act(about, Method::Put, path, Some(&now), None)
            }
            Message::FreeViewer(id, alias) => {
                let path = shares::VIEWER.replace("{id}", &id.to_string());
                let path = path.replace("{alias}", &crate::escape(&alias));
                let nothing: Option<&()> = None;
                let said = Some("Somebody else there can watch now");
                let about = format!("free {alias}");
                self.console.act(about, Method::Delete, path, nothing, said)
            }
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
            Message::ReviewProgress(action) => {
                self.console.review.review_progress(action)
            }
            Message::AlbumReview(action) => self.album_action(action),
            Message::LocalReview(action) => {
                self.console.review.progress.close();
                self.console.review.local.act(action)
            }
            Message::MarkerReview(action) => self.marker_action(action),
            Message::ReviewGroup(group) => self.console.review.open(group),
            Message::ReviewLibrary(library) => {
                // The page asks for all of them if it is not open yet.
                let mut requests = match self.page() {
                    Page::Review => Vec::new(),
                    _ => self.open(Page::Review),
                };
                requests.extend(self.review_library(library));
                requests
            }
            Message::OlderReview => self.console.review.go_back(),
            Message::Pick(id) => self.console.review.pick(id),
            Message::Also(id) => self.console.review.also(id),
            Message::PickRelated => self.console.review.pick_related(),
            Message::ChooseTitle(tmdb) => self.console.review.choose(tmdb),
            Message::TypeTitle(text) => self.console.review.type_find(text),
            Message::FindTitle => self.console.review.search(),
            Message::CompareShoko => self.console.review.compare_shoko(),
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
            Message::GoOn => {
                let said = Some("The server goes on with what is there now");
                self.post("go on", backup::GO_ON, said)
            }
            Message::Ask(question) => {
                self.question = Some(question);
                Vec::new()
            }
            Message::Yes => match self.question.take() {
                Some(Question::Leave(_)) => {
                    self.drop_drafts();
                    let next = self.next.take();
                    return next.map_or_else(Vec::new, |next| self.act(next));
                }
                Some(question) => self.carry_out(question),
                None => Vec::new(),
            },
            Message::No => {
                self.question = None;
                self.next = None;
                Vec::new()
            }
            Message::Issues(open) => {
                self.reviewing_issues = open;
                Vec::new()
            }
            Message::Dismiss(id) => {
                self.console.dismiss(id);
                Vec::new()
            }
        };
        let mut requests = requests;
        requests.extend(self.settle());
        let mut effects: Vec<_> =
            requests.into_iter().map(Effect::Ask).collect();
        effects.extend(self.new_pictures().into_iter().map(Effect::Picture));
        // The first time, the page has no rows before the server answers.
        if self.console.settings.view().is_some() {
            effects.extend(self.wanted.take().map(Effect::Show));
        }
        // In a low window, what came of a try lies below the fields.
        let drafts = [&mut self.source, &mut self.login];
        if drafts.into_iter().flatten().any(Source::has_news) {
            effects.push(Effect::Reveal(ANSWER));
        }
        let field = self.connection.as_mut().and_then(Link::leads);
        effects.extend(field.map(Effect::Reveal));
        effects
    }

    // Polling keeps the last good snapshot during a network outage. Do not
    // repeat its contents in the header after the server refuses access.
    fn needs(&self) -> impl Iterator<Item = &Need> {
        self.console
            .health
            .iter()
            .filter(|_| {
                self.console.access.reads(health::HEALTH)
                    && !self.console.is_denied(Page::Overview)
            })
            .flat_map(|one| &one.needs)
    }

    fn applies_to(need: &Need, page: Page) -> bool {
        let about: &[&str] = match page {
            Page::Libraries => &["folder:"],
            Page::Metadata => &["metadata:"],
            Page::Backups => &["backup:"],
            Page::Playback => &["conversion:"],
            Page::Jobs => &["jobs:"],
            Page::Connections => &["connection:"],
            Page::Sources => &["source:"],
            Page::AllSettings => &["settings:", "room:", "kept:"],
            _ => &[],
        };
        about.iter().any(|one| need.key.starts_with(one))
    }

    /// What needs somebody on a page, the heaviest first.
    pub fn needs_on(&self, page: Page) -> impl Iterator<Item = &Need> {
        self.needs()
            .filter(move |need| Self::applies_to(need, page))
    }

    /// Whether something in a part of the page does not work, which somebody
    /// in another part cannot see.
    pub fn warns(&self, tab: Tab) -> bool {
        let all = self.console.connections.as_ref();
        let rows = Part::on(tab)
            .zip(all)
            .map(|(part, all)| all.rows(part, self.console.clock()));
        let mut rows = rows.into_iter().flatten();
        rows.any(|one| one.mood == Mood::Wrong)
    }

    /// Mistakes in the file with the connections. Whatever is wrong with one
    /// of them stands beside its name instead.
    pub fn mistakes(&self) -> impl Iterator<Item = &Need> {
        let needs = self.needs_on(Page::Connections);
        needs.filter(|need| {
            let one = matches!(
                need.remedy,
                Some(health::Remedy::OpenConnections { one: Some(_) })
            );
            !one
        })
    }

    /// Backups that are not where the server has put them.
    pub fn missed_backups(&self) -> Option<&Need> {
        let mut needs = self.needs_on(Page::Backups);
        needs.find(|need| need.remedy == Some(health::Remedy::OpenBackups))
    }

    /// What the account can do about something, with the word for it, unless
    /// that only leads to the page that is open.
    pub fn remedy(
        &self,
        need: &Need,
    ) -> Option<(health::Remedy, &'static str)> {
        let remedy = need.remedy.clone()?;
        // Those lead to one of many things on their page.
        let leads_further = matches!(
            remedy,
            health::Remedy::OpenSetting { .. }
                | health::Remedy::OpenLibrary { .. }
                | health::Remedy::OpenSources { .. }
        );
        let is_there = !leads_further && remedy.page() == Some(self.page());
        let word = remedy.word().filter(|_| !is_there)?;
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
                    + console.sources.unclear()
            }
            _ => 0,
        };
        let mut needs = self.needs_on(page);
        let warns = needs.any(|need| need.weight >= Weight::Attention);
        News { count, warns }
    }

    /// Problems are always available from the header. A poll must never
    /// insert rows in a form, the list of backups or a library inspector.
    pub fn issues(&self) -> Vec<Issue> {
        let clock = self.console.clock();
        let mut issues = Vec::new();
        if let Some(lost) = self.console.lost_since() {
            let last = clock.since(&Clock::new(lost, 0).written());
            issues.push(Issue {
                title: "Server offline".into(),
                detail: format!(
                    "Last update {last}. Ferrex will try again automatically."
                ),
                remedy: None,
            });
        }
        let may_see_connections = !self.console.is_denied(Page::Connections);
        if self.page() != Page::Connections
            && may_see_connections
            && self
                .connection
                .as_ref()
                .is_some_and(|draft| !draft.made.is_empty())
        {
            issues.push(Issue {
                title: "Copy your new connection details".into(),
                detail: "They can only be seen once. Copy them before choosing Done.".into(),
                remedy: Some(("Open Connections", Message::Open(Page::Connections), false)),
            });
        }
        for need in self.needs() {
            if need.weight < Weight::Attention
                && !Self::applies_to(need, self.page())
            {
                continue;
            }
            let remedy = if self.page() == Page::Backups
                && self.missed_backups().is_some_and(|one| one.key == need.key)
            {
                self.may(&Message::GoOn).then(|| {
                    (
                        "Keep what is there now",
                        Message::GoOn,
                        self.console.is_busy("go on"),
                    )
                })
            } else {
                self.remedy(need).map(|(do_it, label)| {
                    let busy = do_it == health::Remedy::LookAgain
                        && self.console.is_busy("look again");
                    (label, Message::Remedy(do_it), busy)
                })
            };
            issues.push(Issue {
                title: need.title.clone(),
                detail: need.said(clock),
                remedy,
            });
        }
        let libraries = self
            .console
            .libraries
            .as_ref()
            .filter(|_| !self.console.is_denied(Page::Libraries));
        if let Some(libraries) = libraries {
            for disk in libraries.disks.iter().filter(|disk| disk.is_full()) {
                let title = format!("{} is almost full", disk.place);
                if !issues.iter().any(|issue| issue.title == title) {
                    issues.push(Issue {
                        title,
                        detail: disk.room(),
                        remedy: None,
                    });
                }
            }
        }
        if self.page() == Page::Backups
            && !self.console.is_denied(Page::Backups)
            && let Some((title, detail)) =
                self.console.backups.as_ref().and_then(|b| b.trouble(clock))
            && !issues
                .iter()
                .any(|i| i.title == title || i.detail == detail)
        {
            issues.push(Issue {
                title,
                detail: detail.into(),
                remedy: None,
            });
        }
        if let Some(Subject::Library(id)) = &self.subject
            && let Some(one) = libraries.and_then(|all| all.library(*id))
            && let Some(title) = one.problems()
        {
            let open = Message::ReviewLibrary(Some(one.id));
            issues.push(Issue {
                title,
                detail: format!("These titles are missing from {} until the problems are resolved.", one.name),
                remedy: self.may(&open).then_some(("Look at them", open, false)),
            });
        }
        if may_see_connections
            && let Some(Subject::Connection(part, id)) = &self.subject
            && let Some(all) = &self.console.connections
        {
            let trouble = match part {
                Part::Program => all.program(id).and_then(|one| one.trouble()),
                Part::Target => all.target(id).and_then(|one| one.trouble()),
                Part::Key | Part::Unknown => {
                    all.key(id).and_then(|one| one.trouble())
                }
            };
            if let Some((title, detail)) = trouble
                && !issues.iter().any(|i| i.detail == detail)
            {
                issues.push(Issue {
                    title: title.into(),
                    detail,
                    remedy: None,
                });
            }
        }
        issues
    }

    /// Number beside the warning icon.
    pub fn alarms(&self) -> usize {
        self.issues().len()
    }

    fn open(&mut self, page: Page) -> Vec<Request> {
        let first = self.console.access.tabs(page).next();
        let requests = self.open_at(page, first.unwrap_or_default());
        self.at_list = true;
        requests
    }

    fn open_at(&mut self, page: Page, tab: Tab) -> Vec<Request> {
        self.console.review.markers.close();
        self.console.review.albums.close();
        self.search.clear();
        self.question = None;
        self.revealed = None;
        self.all_rights = false;
        self.subject = None;
        self.drop_drafts();
        self.wanted = None;
        self.at_list = false;
        self.tab = tab;
        let opens = self.console.access.opens(page);
        let mut requests = self.console.open(page);
        if page == Page::Review && opens {
            let library = self.console.review.library();
            requests.extend(self.review_library(library));
        }
        if page == Page::PlaybackMarkers && opens {
            requests.extend(self.start_markers());
        }
        requests.extend(self.look_back());
        requests
    }

    fn open_tab(&mut self, tab: Tab) -> Vec<Request> {
        self.subject = None;
        if self.page() != Page::Sources {
            self.drop_drafts();
        }
        self.at_list = false;
        self.tab = tab;
        self.look_back()
    }

    /// Opens a part of a page that may be another one.
    fn turn_to(&mut self, page: Page, tab: Tab) -> Vec<Request> {
        match page == self.page() {
            true => self.open_tab(tab),
            false => self.open_at(page, tab),
        }
    }

    fn review_library(&mut self, library: Option<Uuid>) -> Vec<Request> {
        let kind = library
            .and_then(|id| self.console.libraries.as_ref()?.library(id))
            .map(|l| l.kind);
        self.console.review.select_library(library, kind)
    }

    /// Enabled video libraries that can have playback markers.
    pub fn marker_libraries(
        &self,
    ) -> impl Iterator<Item = &libraries::Library> {
        self.console.marker_libraries()
    }

    /// Opening a bookmarked page can precede the first library directory.
    /// Later updates must never reset a draft or silently change its target.
    fn start_markers(&mut self) -> Vec<Request> {
        if self.console.is_denied(Page::PlaybackMarkers)
            || self.console.review.markers.suspended()
            || self.console.review.markers.library().is_some()
        {
            return vec![];
        }
        let selected = self
            .marker_libraries()
            .find(|lib| Some(lib.id) == self.marker_library)
            .or_else(|| self.marker_libraries().next())
            .map(|lib| lib.id);
        let Some(id) = selected else { return vec![] };
        self.marker_action(crate::review::markers::Action::Open(id))
    }

    /// Why there is no marker editor and where to go from here.
    pub fn marker_setup(
        &self,
    ) -> Option<(&'static str, &'static str, &'static str, Message)> {
        if self.console.libraries.is_none() {
            Some((
                "Could not load libraries",
                "The console will try again automatically. You can also retry now.",
                "Retry",
                Message::Open(Page::PlaybackMarkers),
            ))
        } else if self.console.has_marker_library() {
            None
        } else if let Some(next) = self
            .marker_libraries()
            .find(|lib| Some(lib.id) != self.marker_library)
        {
            Some((
                "This library is unavailable",
                "You can switch to another video library to check its scans.",
                "Open another library",
                Message::MarkerReview(crate::review::markers::Action::Open(
                    next.id,
                )),
            ))
        } else if self.marker_libraries().next().is_some() {
            Some((
                "This library is unavailable",
                "Check that this library is enabled and that you can edit it.",
                "Try again",
                Message::Open(Page::PlaybackMarkers),
            ))
        } else {
            Some((
                "No video libraries available",
                "Enable a Films or Series library to check chapters and scan for openings, credits and extra scenes.",
                "Open Libraries",
                Message::Open(Page::Libraries),
            ))
        }
    }

    /// Enter the album list directly for libraries with only album cases.
    /// When repairs or moves are also available, start with the local file list.
    pub fn review_row(&self, row: &crate::review::ReleaseCount) -> Message {
        if row.has_albums()
            && row.pending == 0
            && row.moves == 0
            && row.repairs == 0
            && let Some(open) = self.album_matches(row.library)
        {
            return open;
        }
        Message::ReviewLibrary(Some(row.library))
    }

    /// Use the existing release counts even when the directory is unavailable.
    /// A server that has no matching setting and no cases gets no extra control.
    pub fn album_matches(&self, id: Uuid) -> Option<Message> {
        let library = self
            .console
            .libraries
            .as_ref()
            .and_then(|all| all.library(id));
        if library.is_some_and(|l| !l.on || l.kind != libraries::Kind::Music) {
            return None;
        }
        let counts = self.console.review.known().and_then(|r| {
            r.releases
                .iter()
                .find(|row| row.library == id && row.has_albums())
        });
        if counts.is_none()
            && !library.is_some_and(|l| l.music_lookup == Some(true))
        {
            return None;
        }
        let decided =
            counts.is_some_and(|r| r.music == 0 && r.music_decided > 0);
        let open = Message::AlbumReview(crate::review::albums::Input::Open(
            id, decided,
        ));
        self.may(&open).then_some(open)
    }

    fn album_action(
        &mut self,
        action: crate::review::albums::Input,
    ) -> Vec<Request> {
        use crate::review::albums::Input;
        if let Input::Open(id, decided) = &action
            && self.page() == Page::Libraries
            && self.library.is_none()
            && self.is_subject(&Subject::Library(*id))
            && self.may(&Message::ReviewLibrary(Some(*id)))
            && self.album_matches(*id).is_some()
            && self.console.libraries.as_ref().is_some_and(|all| {
                all.progress(*id).is_some_and(|report| report.enabled)
            })
        {
            let mut requests = self.open(Page::Review);
            if self.page() == Page::Review {
                requests.extend(self.console.review.open_albums(*id, *decided));
            }
            return requests;
        }
        if self.page() != Page::Review
            || !self.may(&Message::AlbumReview(action.clone()))
        {
            return vec![];
        }
        if let Input::Open(id, decided) = action {
            if self.album_matches(id).is_some() {
                return self.console.review.open_albums(id, decided);
            }
            return vec![];
        }
        self.console.review.albums.act(action)
    }

    fn marker_action(
        &mut self,
        action: crate::review::markers::Action,
    ) -> Vec<Request> {
        use crate::review::markers::Action;
        if self.page() != Page::PlaybackMarkers
            || !self.may(&Message::MarkerReview(action.clone()))
            || self.console.is_denied(Page::PlaybackMarkers)
        {
            return vec![];
        }
        if let Action::Open(id) = action {
            let kind = self
                .marker_libraries()
                .find(|lib| lib.id == id)
                .map(|lib| lib.kind);
            if let Some(kind) = kind {
                self.marker_library = Some(id);
                return self
                    .console
                    .review
                    .open_markers(id, kind == libraries::Kind::Series);
            }
            return vec![];
        }
        if !self.console.has_marker_library() {
            return vec![];
        }
        self.console.review.markers.act(action)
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
        // Only what was there before can be another one by now.
        let account = account.map(|one| {
            let behind = one.id.is_some().then_some(&mut one.behind);
            (&mut one.sending, &mut one.wrong, behind)
        });
        let library = library.map(|one| {
            let behind = one.id.is_some().then_some(&mut one.behind);
            (&mut one.sending, &mut one.wrong, behind)
        });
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
            (Err(trouble), Some((sending, wrong, behind))) => {
                *sending = false;
                *wrong = Some(trouble.message);
                let clash = trouble.status == Some(409);
                let Some(behind) = behind.filter(|_| clash) else {
                    return Vec::new();
                };
                *behind = true;
                // The list says what somebody else made of it.
                self.console.open(self.console.page())
            }
            (Err(trouble), None) => {
                let (name, why) = (sent.name, trouble.message);
                let text = format!("{name} is not saved. {why}.");
                self.console.tell(text, true);
                Vec::new()
            }
        }
    }

    /// A form that was refused because somebody else was faster goes on from
    /// what they made of it.
    fn catch_up(&mut self) {
        let console = &self.console;
        if let Some(draft) = &mut self.account
            && let Some(all) = &console.people
        {
            draft.catch_up(all);
        }
        if let Some(draft) = &mut self.library
            && let Some(all) = &console.libraries
        {
            draft.catch_up(all);
        }
    }

    /// Whether there is a form beside the page.
    fn is_writing(&self) -> bool {
        // What was found lies over all of that.
        if !self.search.trim().is_empty() {
            return false;
        }
        match self.page() {
            Page::Connections => self.connection.is_some(),
            Page::Sources => self.source.is_some() || self.share.is_some(),
            _ => self.account.is_some() || self.library.is_some(),
        }
    }

    /// Nobody looks at one thing alone any more.
    fn look_away(&mut self) {
        self.subject = None;
        if self.page() == Page::Sources && self.tab == Tab::Taking {
            self.console.sources.rules.shut();
        }
    }

    /// Closes the form beside the page, or else what is explained there.
    fn close(&mut self) {
        if !self.is_writing() {
            self.look_away();
        } else if self.page() == Page::Sources {
            // What somebody writes about the rules of a source waits there.
            self.source = None;
            self.revealed = None;
            self.leave_share();
        } else if self.page() != Page::Connections {
            // Whoever changed something still wants to look at it.
            self.drop_drafts();
        } else if !self.is_making_a_key() {
            // Whoever closes a new key or a new address has it.
            self.connection = None;
        }
    }

    /// Forgets what somebody typed into a form beside the page. A new key or
    /// a new address waits there until they come back, because it can be seen
    /// only once.
    fn drop_drafts(&mut self) {
        self.broadcast.close();
        self.account = None;
        self.library = None;
        self.source = None;
        self.login = None;
        self.leave_share();
        self.console.sources.rules.discard();
        if !self.has_new_key() {
            self.connection = None;
        }
    }

    /// Nobody writes about a share any more. An invitation that is being made
    /// can be seen only once, so its answer still counts.
    fn leave_share(&mut self) {
        let draft = self.share.take();
        let draft = draft.filter(|one| one.sending && one.is_new());
        self.left = draft.or(self.left.take());
    }

    /// Whether a key is on its way, by itself or as a part of an address.
    fn is_making_a_key(&self) -> bool {
        let draft = self.connection.as_ref();
        draft.is_some_and(|one| one.makes() && one.sending)
    }

    /// Whether there is one that nobody may have yet.
    fn has_new_key(&self) -> bool {
        let draft = self.connection.as_ref();
        self.is_making_a_key() || draft.is_some_and(|one| !one.made.is_empty())
    }

    fn edit_connection(&mut self, edit: How) -> Vec<Request> {
        let Some(draft) = &mut self.connection else {
            return Vec::new();
        };
        let chosen = matches!(edit, How::Way(_));
        draft.edit(edit, self.console.libraries.as_ref());
        if chosen && draft.needs_a_place() {
            // Nobody has to know by heart where programs find this server.
            return self.send_connection(Link::try_it);
        }
        Vec::new()
    }

    /// Sends the form about a connection, to save it or only to try it.
    fn send_connection(
        &mut self,
        how: fn(&mut Link, u64) -> Option<Request>,
    ) -> Vec<Request> {
        let Some(draft) = &mut self.connection else {
            return Vec::new();
        };
        self.forms += 1;
        how(draft, self.forms).into_iter().collect()
    }

    /// What a connection became that was sent to the server.
    fn connected(&mut self, number: u64, answer: Answer) -> Vec<Request> {
        let draft = self.connection.as_mut();
        let Some(draft) = draft.filter(|one| one.expects(number)) else {
            // Whoever left meanwhile still hears that it did not work.
            if let Err(trouble) = done(answer) {
                self.console.tell(format!("{}.", trouble.message), true);
            }
            return self.console.open(self.console.page());
        };
        draft.sending = false;
        let part = draft.part;
        if part == Part::Key {
            let result = read::<NewKey>(answer);
            let failed = result.is_err();
            let said = match result {
                Ok(made) => {
                    draft.made = vec![("The new key", made.key)];
                    "The new key is on the page Connections. Copy it there, \
                     because it can be seen only once."
                        .into()
                }
                Err(trouble) => {
                    let said = format!("{}.", trouble.message);
                    draft.refused(trouble);
                    said
                }
            };
            let page = self.console.page();
            // Whoever left meanwhile still hears what came of it.
            if page != Page::Connections {
                self.console.tell(said, failed);
            }
            // The list should have it at once.
            return self.console.open(page);
        }
        let answer = match part {
            Part::Program => read::<Connected>(answer)
                .map(|Connected { connections, enter }| (connections, enter)),
            _ => read::<Connections>(answer).map(|all| (all, None)),
        };
        let is_here = self.console.page() == Page::Connections;
        match answer {
            Ok((all, enter)) => {
                let before = self.console.connections.as_ref();
                let id = draft.id.clone().or_else(|| all.newest(part, before));
                // A program without a name of its own has one now.
                let name = id.as_ref().and_then(|id| all.name(part, id));
                let name = name.unwrap_or("It");
                let said = match (part, &draft.id) {
                    (Part::Program, None) => format!("{name} is connected"),
                    _ => format!("{name} is saved"),
                };
                self.console.connections = Some(all);
                if let Some(address) = enter {
                    draft.enter(address);
                    if !is_here {
                        let said = "The new address is on the page \
                                    Connections. Copy it there, because it \
                                    can be seen only once.";
                        self.console.tell(said.into(), false);
                        return Vec::new();
                    }
                } else {
                    self.connection = None;
                    self.console.tell(said, false);
                }
                // It may still lack a library, or something else.
                self.subject = id.map(|id| Subject::Connection(part, id));
            }
            Err(trouble) => {
                if draft.makes() && !is_here {
                    self.console.tell(format!("{}.", trouble.message), true);
                }
                draft.refused(trouble);
            }
        }
        Vec::new()
    }

    /// What came of a look at a program, or of a test.
    fn tried(&mut self, number: u64, answer: Answer) {
        let draft = self.connection.as_mut();
        let Some(draft) = draft.filter(|one| one.expects(number)) else {
            return;
        };
        match draft.part {
            Part::Program => draft.looked(read(answer)),
            _ => {
                draft.sent(done(answer));
                if draft.arrived {
                    self.console.tell(connections::draft::SENT.into(), false);
                }
            }
        }
    }

    fn try_connection(&mut self, part: Part, id: &str) -> Vec<Request> {
        let Some(route) = part.tried_at(true) else {
            return Vec::new();
        };
        let path = route.replace("{id}", id);
        let about = format!("try {id}");
        if part == Part::Program {
            let nothing: Option<&()> = None;
            let said = Some("It works, and tells Ferrex what it does");
            return self.console.act(about, Method::Post, path, nothing, said);
        }
        // As it is saved, with the password that nobody can see.
        let all = self.console.connections.as_ref();
        let draft = all.and_then(|all| Link::of(all, part, id));
        match draft.map(|draft| draft.trial()) {
            Some(Ok(trial)) => {
                let said = Some(connections::draft::SENT);
                self.console
                    .act(about, Method::Post, path, Some(&trial), said)
            }
            Some(Err(missing)) => {
                self.console.tell(format!("{missing}."), true);
                Vec::new()
            }
            None => Vec::new(),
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
            self.library = Some(
                libraries::Draft::new()
                    .presets(self.console.libraries.as_ref()),
            );
            // Nobody knows by heart where the folders are.
            return look_into(None, false);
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
        let (said, method, path, body) = match draft.id {
            None => {
                let scan = draft.is_scanned();
                let said = if scan {
                    format!("{name} is there and is being scanned")
                } else {
                    format!("{name} is there")
                };
                let new = libraries::New {
                    library: wanted,
                    scan,
                };
                let path = libraries::LIBRARIES.to_owned();
                (said, Method::Post, path, serde_json::to_string(&new).ok())
            }
            Some(id) => {
                let said = format!("{name} is saved");
                let path = libraries::LIBRARY.replace("{id}", &id.to_string());
                let body = serde_json::to_string(&wanted).ok();
                (said, Method::Put, path, body)
            }
        };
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

    /// Explains something, on the page and in the part of it that it belongs
    /// to.
    fn look(&mut self, subject: Subject) -> Vec<Request> {
        let home = match &subject {
            Subject::Stream(_) => Some((Page::Activity, Tab::Now)),
            Subject::Line(_) => Some((Page::Log, Tab::default())),
            Subject::Account(_) => Some((Page::People, Tab::Accounts)),
            Subject::Library(_) => Some((Page::Libraries, Tab::Libraries)),
            Subject::Connection(part, _) => {
                Some((Page::Connections, part.tab()))
            }
            Subject::Offer(_) => Some((Page::Sources, Tab::Catalogue)),
            _ => None,
        };
        let mut requests = Vec::new();
        if let Some((page, tab)) = home {
            // Whoever searched for it wants to see it, not the search.
            if page != self.page() || !self.search.is_empty() {
                requests = self.open(page);
            }
            if tab != self.tab {
                self.tab = tab;
                requests.extend(self.look_back());
            }
        }
        requests.extend(match &subject {
            Subject::Setting(key) => self.console.look_at_setting(key),
            Subject::Device(id) => self.console.look_at_device(id),
            Subject::Offer(id) => self.console.sources.look_at(*id),
            _ => Vec::new(),
        });
        // A setting that somebody found has nothing to do with the page, and
        // a title of a source does not end what they write about its rules.
        if !matches!(subject, Subject::Setting(_) | Subject::Offer(_)) {
            self.drop_drafts();
        }
        self.subject = Some(subject);
        self.unasked = false;
        requests
    }

    /// Explains a setting that somebody changes or was led to.
    fn update_setting(&mut self, key: String) -> Vec<Request> {
        // Whoever has an explanation open wants to see the next one as well.
        let asked = self.subject.is_some() && !self.explains_unasked();
        let requests = self.look(Subject::Setting(key));
        self.unasked = !asked;
        requests
    }

    /// Whether the explanation beside the page came by itself, because
    /// somebody changed a setting or was led to one. It is for the room beside
    /// the page, and must not lie over what they are doing.
    pub fn explains_unasked(&self) -> bool {
        self.unasked && matches!(self.subject, Some(Subject::Setting(_)))
    }

    /// Asks for what was watched, or what a source has, if that is open.
    fn look_back(&mut self) -> Vec<Request> {
        let of_a_source = self.console.sources.show(self.tab);
        let of_a_share = self.console.sharing.show(self.tab);
        if self.page() == Page::Sources {
            return of_a_source.into_iter().chain(of_a_share).collect();
        }
        let viewing = &mut self.console.viewing;
        let days = viewing.days();
        let mut requests = match self.tab {
            Tab::Broadcast if self.console.access.is_administrator() => {
                return self.broadcast.edit(crate::broadcast::Action::Reload);
            }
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
            health::Remedy::OpenBackups => self.open(Page::Backups),
            health::Remedy::OpenReview => self.open(Page::Review),
            health::Remedy::OpenSources { one, share } => match (one, share) {
                (Some(one), true) => self.open_share(one, Tab::Shared),
                (Some(one), false) => self.open_source(one, Tab::Sources),
                (None, true) => self.turn_to(Page::Sources, Tab::Shared),
                (None, false) => self.open(Page::Sources),
            },
            health::Remedy::OpenConnections { one } => match one {
                Some((part, id)) => self.look(Subject::Connection(part, id)),
                None => self.open(Page::Connections),
            },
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
            // Whoever says yes goes on to what they wanted instead.
            Question::Leave(_) => Vec::new(),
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
            Question::LeaveSource { id, .. } => {
                self.subject = None;
                let path = origins::ORIGIN.replace("{id}", &id.to_string());
                let said = Some("Disconnected");
                self.console.act(about, Method::Delete, path, nothing, said)
            }
            Question::EndShare { id, .. } => {
                let path = shares::SHARE.replace("{id}", &id.to_string());
                self.console.act(about, Method::Delete, path, nothing, None)
            }
            Question::Disconnect { part, id, .. } => {
                self.subject = None;
                let path = part.ended_at().replace("{id}", &id);
                let said = Some(match part {
                    Part::Program => "Disconnected",
                    Part::Target => "Deleted",
                    Part::Key | Part::Unknown => "Revoked",
                });
                self.console.act(about, Method::Delete, path, nothing, said)
            }
        }
    }

    /// Artwork that is shown for the first time.
    fn new_pictures(&mut self) -> Vec<String> {
        let watching = self.console.activity.iter().flat_map(|a| &a.watching);
        let behind = watching.filter_map(|one| one.backdrop);
        let titles = self.console.review.pictures();
        let titles = titles.chain(self.console.sources.pictures()).cloned();
        let shared = self.console.sharing.pictures(self.share.as_ref());
        let titles = titles.chain(shared);
        let shown = behind.map(activity::picture).chain(titles);
        shown
            .filter(|path| self.pictures.insert(path.clone()))
            .collect()
    }
}

/// Asks for the folders in a folder of the server.
fn look_into(path: Option<String>, music: bool) -> Vec<Request> {
    let path = path.unwrap_or_default();
    let mut place = match path.as_str() {
        "" => libraries::FOLDERS.to_owned(),
        path => format!("{}?in={}", libraries::FOLDERS, crate::escape(path)),
    };
    let ask = if music {
        place.push_str(if path.is_empty() {
            "?kind=music"
        } else {
            "&kind=music"
        });
        Ask::MusicFolders(path)
    } else {
        Ask::Folders(path)
    };
    vec![Request {
        ask,
        method: Method::Get,
        path: place,
        body: None,
    }]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        connections::draft::{Blank, Edit as Fill, Way},
        find::Find,
        sample,
    };

    pub(super) fn asked(effects: &[Effect]) -> Vec<String> {
        let asked = effects.iter().filter_map(|effect| match effect {
            Effect::Ask(request) => Some(request.path.clone()),
            _ => None,
        });
        asked.collect()
    }

    pub(crate) fn desk() -> Desk {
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
    fn low_space_is_counted_until_the_next_healthy_read() {
        let mut desk = desk();
        let mut libraries = sample::libraries();
        libraries.disks.truncate(1);
        let disk = &mut libraries.disks[0];
        disk.free = 1;
        let place = disk.place.clone();
        desk.console.libraries = Some(libraries);
        assert_eq!(desk.alarms(), 1);
        assert!(desk.console.alert().is_none());
        desk.update(Message::Issues(true));
        assert!(desk.issues()[0].title.contains(&place));
        let disk = &mut desk.console.libraries.as_mut().unwrap().disks[0];
        disk.free = disk.size;
        assert_eq!(desk.alarms(), 0);
        assert!(desk.issues().is_empty());
    }

    #[test]
    fn a_denied_feed_stops_contributing_to_the_open_issue_list() {
        let mut desk = desk();
        let mut libraries = sample::libraries();
        libraries.disks.truncate(1);
        libraries.disks[0].free = 1;
        desk.console.libraries = Some(libraries);
        desk.console.health = Some(sample::health());
        desk.update(Message::Issues(true));
        assert!(desk.alarms() > 1);
        desk.console.answer(Ask::Health, Ok((403, String::new())));
        assert_eq!(desk.alarms(), 1);
        desk.console
            .answer(Ask::Libraries, Ok((403, String::new())));
        assert!(desk.issues().is_empty());
        assert!(desk.console.alert().is_none());
    }

    #[test]
    fn missing_backups_are_told_beside_the_others() {
        let mut desk = desk();
        let remedy = health::Remedy::OpenBackups;
        let mut health = sample::health();
        let missed = Need {
            key: "backup:missed".into(),
            remedy: Some(remedy.clone()),
            ..health.needs[1].clone()
        };
        health.needs.push(missed.clone());
        desk.console.health = Some(health);
        assert!(desk.remedy(&missed).is_some());
        desk.update(Message::Remedy(remedy));
        assert_eq!(desk.page(), Page::Backups);
        assert_eq!(desk.missed_backups(), Some(&missed));
        assert_eq!(desk.remedy(&missed), None, "it leads to this page");
        assert_eq!(asked(&desk.update(Message::GoOn)), [backup::GO_ON]);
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
    fn a_page_that_no_browser_opens_is_named() {
        let mut desk = desk();
        let effects = desk.update(Message::Read(activity::HELP));
        assert_eq!(effects, [Effect::Browse(activity::HELP)]);
        desk.update(Message::NoBrowser(activity::HELP));
        let [notice] = desk.console.notices() else {
            panic!("nobody hears of it");
        };
        assert!(notice.wrong && notice.text.contains(activity::HELP));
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
            assert_eq!(remedy.page(), Some(page), "messages lead there");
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
    fn marker_bookmark_waits_for_an_eligible_library_without_loading_review() {
        let access = Access::new(false, ["libraries:update"]);
        let mut desk = Desk::new(Place::default(), access);
        let page = Page::named("playback-markers").unwrap();
        let open = desk.update(Message::Open(page));
        assert_eq!(asked(&open), [libraries::LIBRARIES]);
        assert!(desk.console.waiting_for_libraries());
        desk.update(Message::Answered(
            Ask::Libraries,
            Ok((500, String::new())),
        ));
        assert!(!desk.console.waiting_for_libraries());
        let (_, _, _, retry) = desk.marker_setup().unwrap();
        assert_eq!(asked(&desk.update(retry)), [libraries::LIBRARIES]);
        assert!(desk.console.waiting_for_libraries());
        let mut all = sample::libraries();
        all.all[0].on = false;
        all.all[1].kind = libraries::Kind::Music;
        all.all[2].kind = libraries::Kind::Anime;
        let update = |all: &libraries::Libraries| {
            Message::Answered(Ask::Libraries, ok(all))
        };
        assert!(asked(&desk.update(update(&all))).is_empty());
        assert!(desk.marker_setup().is_some());
        assert_eq!(desk.console.review.markers.library(), None);

        all.all[2].kind = libraries::Kind::Series;
        let id = all.all[2].id;
        let load = desk.update(update(&all));
        let path = format!("/api/v1/admin/playback-markers/libraries/{id}");
        assert_eq!(asked(&load), [path]);
        assert_eq!(desk.console.review.markers.library(), Some(id));
        assert!(desk.marker_setup().is_none());
        assert!(asked(&desk.update(update(&all))).is_empty());
        desk.update(Message::Open(Page::Libraries));
        sample::settle(&mut desk, load);
        assert!(desk.console.review.markers.page.is_none());
        assert!(desk.console.review.known().is_none());
    }

    #[test]
    fn marker_drafts_survive_a_refresh_and_confirm_navigation() {
        use crate::review::markers::{Action, Field};
        let mut desk = desk();
        let all = sample::libraries();
        desk.update(Message::Answered(Ask::Libraries, ok(&all)));
        let load = desk.update(Message::Open(Page::PlaybackMarkers));
        sample::settle(&mut desk, load);
        let edit = Message::MarkerReview;
        desk.update(edit(Action::Type(Field::From, "22".into())));
        assert!(desk.has_drafts());
        let changed = desk.update(Message::Answered(Ask::Libraries, ok(&all)));
        assert!(asked(&changed).is_empty());
        let series = sample::marker_series().library_id;
        for leave in [
            Message::Open(Page::Review),
            Message::SignOut,
            edit(Action::Open(series)),
            edit(Action::Failures(true)),
        ] {
            assert!(desk.update(leave).is_empty());
            assert!(matches!(desk.question, Some(Question::Leave(_))));
            desk.update(Message::No);
            assert_eq!(desk.console.review.markers.settings.from, "22");
            assert_eq!(desk.page(), Page::PlaybackMarkers);
        }
        desk.update(edit(Action::Open(series)));
        let switch = desk.update(Message::Yes);
        sample::settle(&mut desk, switch);
        assert!(!desk.has_drafts());
        assert_eq!(desk.console.review.markers.library(), Some(series));
        assert_eq!(desk.console.review.library(), None);
        desk.update(Message::Open(Page::Review));
        assert!(desk.console.review.markers.library().is_none());
        assert!(desk.update(edit(Action::Open(series))).is_empty());
        desk.update(Message::Open(Page::PlaybackMarkers));
        assert_eq!(desk.console.review.markers.library(), Some(series));
    }

    #[test]
    fn a_removed_marker_library_cannot_silently_target_another_one() {
        use crate::review::markers::{Action, ScanMarkers};
        let mut desk = desk();
        let mut all = sample::libraries();
        desk.update(Message::Answered(Ask::Libraries, ok(&all)));
        let load = desk.update(Message::Open(Page::PlaybackMarkers));
        sample::settle(&mut desk, load);
        let file = sample::marker_file().file_id;
        let read = desk.update(Message::MarkerReview(Action::Select(file)));
        assert!(desk.console.review.markers.busy());
        all.all.remove(0);
        desk.update(Message::Answered(Ask::Libraries, ok(&all)));
        sample::settle(&mut desk, read);
        assert!(!desk.console.review.markers.busy());
        assert!(desk.console.review.markers.review.is_none());
        assert!(desk.console.review.markers.library().is_none());
        let again = desk.update(Message::Answered(Ask::Libraries, ok(&all)));
        assert!(asked(&again).is_empty());
        let (_, _, _, reopen) = desk.marker_setup().unwrap();
        let scan = Message::MarkerReview(Action::Scan(ScanMarkers::Analyze));
        assert!(desk.update(scan).is_empty());
        assert!(desk.console.review.markers.confirmation().is_none());
        desk.update(reopen);
        assert_eq!(desk.console.review.markers.library(), Some(all.all[0].id));
    }

    #[test]
    fn losing_marker_access_retires_the_live_request_and_keeps_the_draft() {
        use crate::review::{
            About,
            markers::{Action, Field},
        };
        let mut desk = desk();
        desk.update(Message::Answered(
            Ask::Libraries,
            ok(&sample::libraries()),
        ));
        let load = desk.update(Message::Open(Page::PlaybackMarkers));
        sample::settle(&mut desk, load);
        desk.update(Message::MarkerReview(Action::Type(
            Field::From,
            "22".into(),
        )));
        let tick = |ms: i64| Message::Tick(Clock::new(1_000_000 + ms, 0));
        desk.update(tick(0));
        let active = desk
            .update(tick(5_000))
            .into_iter()
            .find_map(|e| match e {
                Effect::Ask(r)
                    if matches!(r.ask, Ask::Review(_, About::MarkerStatus)) =>
                {
                    Some(r.ask)
                }
                _ => None,
            })
            .expect("an active scan asks for status");
        desk.update(Message::Answered(
            Ask::Libraries,
            Ok((403, String::new())),
        ));
        assert!(!desk.console.has_marker_library());
        let mut late = sample::marker_library().status.unwrap();
        late.failed = 45;
        desk.update(Message::Answered(active, ok(&late)));
        let editor = &desk.console.review.markers;
        assert!(editor.suspended());
        assert_eq!(editor.settings.from, "22");
        assert_ne!(editor.page.as_ref().unwrap().failed, late.failed);
        let next = desk.update(tick(45_000));
        assert!(
            !asked(&next)
                .iter()
                .any(|p| p.contains("/playback-markers/"))
        );
        desk.update(Message::Open(Page::Review));
        assert!(matches!(desk.question, Some(Question::Leave(_))));
    }

    #[test]
    fn musicbrainz_inspector_only_opens_the_selected_library_and_never_runs_a_probe()
     {
        let mut desk = desk();
        let mut all = sample::libraries();
        let one = &mut all.all[0];
        let id = one.id;
        one.kind = libraries::Kind::Music;
        one.on = true;
        one.music_lookup = Some(true);
        all.music_progress.push(libraries::MusicProgress {
            library: id,
            enabled: true,
            ..Default::default()
        });
        desk.console.libraries = Some(all);
        desk.update(Message::Open(Page::Libraries));
        desk.update(Message::Look(Subject::Library(id)));
        let open = desk.album_matches(id).unwrap();
        desk.update(Message::Shut);
        assert!(asked(&desk.update(open.clone())).is_empty());
        assert_eq!(desk.page(), Page::Libraries);
        desk.update(Message::Look(Subject::Library(id)));
        let requests = asked(&desk.update(open));
        assert_eq!(desk.page(), Page::Review);
        assert_eq!(desk.console.review.albums.library(), Some(id));
        assert_eq!(
            requests
                .iter()
                .filter(|path| path.as_str() == crate::review::music::PATH)
                .count(),
            1
        );
        assert!(
            requests
                .iter()
                .all(|path| path != crate::review::music::REFERENCE)
        );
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

    #[test]
    fn an_explanation_knows_whether_somebody_asked_for_it() {
        let mut desk = desk();
        desk.update(Message::Open(Page::AllSettings));
        let [every, on] = ["scanning.watch.every", "scanning.watch.on"];
        let typed = |key: &str| Message::Type(key.into(), "5".into());
        let look = |key: &str| Message::Look(Subject::Setting(key.into()));
        desk.update(typed(every));
        assert!(desk.explains_unasked());
        desk.update(look(every));
        assert!(desk.subject.is_some() && !desk.explains_unasked());
        // From then on it follows whoever changes another one.
        desk.update(typed(on));
        assert!(desk.is_subject(&Subject::Setting(on.into())));
        assert!(!desk.explains_unasked());
        desk.update(look(on));
        assert_eq!(desk.subject, None);
        desk.update(typed(on));
        assert!(desk.explains_unasked());
        // Everything else beside a page is there because somebody wants it.
        desk.update(Message::Open(Page::Libraries));
        desk.update(Message::WriteLibrary(None));
        assert!(!desk.explains_unasked());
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
            desk.update(Message::Yes);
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
        desk.update(Message::Yes);
        desk.update(Message::WriteLibrary(None));
        desk.update(Message::Answered(clara, Ok((200, "{}".into()))));
        assert!(desk.library.is_some());
        assert_eq!(told(&desk), ("Clara is saved".into(), false));
    }

    #[test]
    fn whoever_goes_on_from_a_changed_form_is_asked_first() {
        let mut desk = with_people();
        desk.update(Message::WriteAccount(None));
        assert!(!desk.has_drafts(), "nobody typed anything");
        let typed = people::Edit::Name("Ben".into());
        desk.update(Message::EditAccount(typed));
        assert!(desk.has_drafts());
        desk.update(Message::WriteAccount(None));
        let leave = Message::Open(Page::Libraries);
        assert_eq!(desk.update(leave.clone()), []);
        let question = desk.question.clone().unwrap();
        let said = "The new account is not saved yet, and would be lost.";
        assert_eq!(question.consequence(), said);
        desk.update(Message::No);
        assert_eq!(desk.update(Message::Yes), [], "that was a no");
        assert_eq!(desk.page(), Page::People);
        assert_eq!(desk.account.as_ref().unwrap().name, "Ben");

        desk.update(leave);
        desk.update(Message::Yes);
        assert_eq!((desk.page(), &desk.question), (Page::Libraries, &None));
        assert!(!desk.has_drafts());
        desk.update(Message::Open(Page::People));
        assert_eq!(desk.account, None);
    }

    #[test]
    fn whoever_goes_on_too_early_waits_until_it_is_saved() {
        for (answer, saved) in [(refused(), false), (ok(&()), true)] {
            let mut desk = with_people();
            desk.update(Message::WriteAccount(None));
            for edit in [
                people::Edit::Name("Ben".into()),
                people::Edit::Password("secret words".into()),
            ] {
                desk.update(Message::EditAccount(edit));
            }
            let sent = form(&desk.update(Message::SaveAccount));
            assert!(desk.has_drafts());
            assert_eq!(desk.update(Message::Open(Page::Libraries)), []);
            let said = |desk: &Desk| {
                desk.question.as_ref().map(|asked| asked.consequence())
            };
            let expected = "The new account is still being saved, and would \
                            be lost if that fails.";
            assert_eq!(said(&desk).as_deref(), Some(expected));
            desk.update(Message::Answered(sent, answer));
            if saved {
                assert_eq!((desk.page(), said(&desk)), (Page::Libraries, None));
                assert!(!desk.has_drafts());
                continue;
            }
            let expected =
                "The new account is not saved yet, and would be lost.";
            assert_eq!(said(&desk).as_deref(), Some(expected));
            desk.update(Message::No);
            assert_eq!(desk.page(), Page::People);
            let open = desk.account.as_ref().unwrap();
            assert_eq!((&*open.name, open.sending), ("Ben", false));
        }
    }

    #[test]
    fn a_new_key_that_waits_is_no_reason_to_forget_another_form() {
        let mut desk = with_people();
        let save = make_key(&mut desk, &sample::connections());
        let made = Message::Answered(save.ask, ok(&sample::new_key()));
        desk.update(Message::Open(Page::People));
        assert_eq!(desk.question, None, "it waits there");
        desk.update(Message::WriteAccount(None));
        let typed = people::Edit::Name("Ben".into());
        desk.update(Message::EditAccount(typed));
        for before in [Message::No, made] {
            desk.update(before);
            desk.update(Message::Open(Page::Overview));
            assert!(desk.question.is_some());
            desk.update(Message::No);
            assert_eq!(desk.account.as_ref().unwrap().name, "Ben");
        }

        // Nothing waits for somebody who signs out.
        assert_eq!(desk.update(Message::SignOut), []);
        let what = "The new account".to_owned();
        let form = Question::Leave(Lost::Typed(what));
        assert_eq!(desk.question, Some(form));
        desk.update(Message::No);
        desk.update(Message::Close);
        assert_eq!(desk.update(Message::SignOut), []);
        assert_eq!(desk.question, Some(Question::Leave(Lost::New)));
        assert_eq!(desk.update(Message::Yes), [Effect::Leave]);
    }

    #[test]
    fn settings_wait_on_every_page_but_not_for_somebody_who_signs_out() {
        let mut desk = desk();
        let settings = ferrex_settings::Settings::default();
        let view = ferrex_settings::wire::SettingsView::new(
            &settings,
            &settings,
            1,
            vec![],
            "/c".into(),
        );
        desk.update(Message::Answered(Ask::Settings, ok(&view)));
        assert_eq!(desk.update(Message::SignOut), [Effect::Leave]);
        let every = "scanning.watch.every".to_owned();
        desk.update(Message::Type(every, "5".into()));
        desk.update(Message::Open(Page::Libraries));
        assert_eq!(desk.question, None);
        assert_eq!(desk.update(Message::SignOut), []);
        assert_eq!(desk.question, Some(Question::Leave(Lost::Settings)));
        assert_eq!(desk.update(Message::Yes), [Effect::Leave]);
    }

    #[test]
    fn nobody_is_asked_about_a_form_that_they_cannot_see() {
        let mut desk = with_people();
        desk.update(Message::WriteAccount(None));
        let typed = people::Edit::Name("Ben".into());
        desk.update(Message::EditAccount(typed));
        let refused = Ok((403, String::new()));
        desk.update(Message::Answered(Ask::People, refused));
        assert!(desk.console.is_denied(Page::People));
        desk.update(Message::Open(Page::Libraries));
        assert_eq!((desk.page(), &desk.question), (Page::Libraries, &None));
    }

    #[test]
    fn opening_live_tv_from_search_waits_for_an_unsaved_form() {
        let mut desk = with_people();
        desk.update(Message::WriteAccount(None));
        desk.update(Message::EditAccount(people::Edit::Name("Ben".into())));
        desk.update(Message::Search("DVR".into()));
        assert_eq!(desk.update(Message::OpenBroadcast), []);
        assert!(matches!(desk.question, Some(Question::Leave(_))));
        desk.update(Message::No);
        assert_eq!(desk.page(), Page::People);
        assert_eq!(desk.account.as_ref().unwrap().name, "Ben");
        assert_eq!(desk.search, "DVR");
        desk.update(Message::OpenBroadcast);
        desk.update(Message::Yes);
        assert_eq!((desk.page(), desk.tab), (Page::Libraries, Tab::Broadcast));
        assert!(desk.account.is_none() && desk.search.is_empty());
    }

    #[test]
    fn a_search_does_not_touch_the_form_behind_it() {
        let mut desk = with_people();
        desk.update(Message::WriteAccount(None));
        let typed = people::Edit::Name("Ben".into());
        desk.update(Message::EditAccount(typed));
        desk.update(Message::Search("watch".into()));
        let every = "scanning.watch.every".to_owned();
        desk.update(Message::Look(Subject::Setting(every)));
        // That is about the setting, because nobody sees the form.
        desk.update(Message::Close);
        assert_eq!((&desk.subject, &desk.question), (&None, &None));
        desk.update(Message::Search(String::new()));
        assert_eq!(desk.account.as_ref().unwrap().name, "Ben");
        desk.update(Message::Close);
        assert_eq!(desk.account, None);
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
    fn a_form_goes_on_from_what_somebody_else_did_meanwhile() {
        fn news(ask: Ask, list: &impl serde::Serialize) -> Message {
            Message::Answered(ask, Ok((200, sample::answer(list))))
        }
        let mut desk = desk();
        let mut all = sample::people();
        let clara = 2;
        desk.update(Message::Open(Page::People));
        desk.update(news(Ask::People, &all));
        desk.update(Message::WriteAccount(Some(all.accounts[clara].id)));
        let name = people::Edit::Name("Clara B.".into());
        desk.update(Message::EditAccount(name));
        let sent = form(&desk.update(Message::SaveAccount));
        let effects = desk.update(Message::Answered(sent, refused()));
        assert_eq!(asked(&effects), [people::PEOPLE], "to see what they did");
        all.accounts[clara].libraries = None;
        desk.update(news(Ask::People, &all));
        let draft = desk.account.as_ref().unwrap();
        assert!(draft.wrong.is_some(), "it still says why");
        let wanted = draft.wanted().unwrap();
        assert_eq!((&*wanted.name, wanted.libraries), ("Clara B.", None));
        assert_eq!(wanted.seen, Some(all.accounts[clara].seen()));

        let mut all = sample::libraries();
        desk.update(Message::Open(Page::Libraries));
        desk.update(Message::Yes);
        desk.update(news(Ask::Libraries, &all));
        desk.update(Message::WriteLibrary(Some(all.all[0].id)));
        let every = libraries::Edit::Every("90".into());
        desk.update(Message::EditLibrary(every));
        let sent = form(&desk.update(Message::SaveLibrary));
        let effects = desk.update(Message::Answered(sent, refused()));
        assert_eq!(asked(&effects), [libraries::LIBRARIES]);
        all.all[0].name = "Kids".into();
        desk.update(news(Ask::Libraries, &all));
        let wanted = desk.library.as_ref().unwrap().wanted().unwrap();
        assert_eq!((&*wanted.name, wanted.every_minutes), ("Kids", 90));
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
        assert!(body.contains(r#""scan":true"#), "{body}");
        let sent = request.ask.clone();
        desk.update(Message::Answered(sent, Ok((200, "{}".into()))));
        assert_eq!(desk.library, None);
        let said = "Films is there and is being scanned";
        assert_eq!(desk.console.notices().last().unwrap().text, said);
    }

    #[test]
    fn nobody_hears_of_a_scan_that_does_not_begin() {
        use libraries::Edit::{Now, On, Regular};
        for (edits, scan) in [
            (vec![], true),
            (vec![Regular(false)], true),
            (vec![Regular(false), Now(false)], false),
            (vec![On(false)], false),
        ] {
            let mut desk = desk();
            let folder = "/mnt/films".to_owned();
            let fill = Message::FillLibrary(libraries::Kind::Films, folder);
            desk.update(fill);
            assert!(!desk.has_drafts(), "nobody typed that");
            for edit in edits {
                desk.update(Message::EditLibrary(edit));
            }
            let request = only(desk.update(Message::SaveLibrary));
            let body = request.body.unwrap();
            let new: libraries::New = serde_json::from_str(&body).unwrap();
            assert_eq!(new.scan, scan, "{body}");
            let done = Ok((200, "{}".into()));
            desk.update(Message::Answered(request.ask, done));
            let notice = &desk.console.notices().last().unwrap().text;
            assert_eq!(notice.ends_with("scanned"), scan, "{notice}");
        }
    }

    pub(crate) fn ok(data: &impl serde::Serialize) -> Answer {
        Ok((200, sample::answer(data)))
    }

    fn typed(blank: Blank, text: &str) -> Message {
        Message::EditConnection(Fill::Text(blank, text.into()))
    }

    pub(super) fn only(effects: Vec<Effect>) -> Request {
        let [Effect::Ask(request)] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        request.clone()
    }

    #[test]
    fn a_form_takes_nothing_while_it_is_being_saved() {
        let name = |desk: &Desk| {
            let account = desk.account.as_ref().map(|one| one.name.clone());
            let library = desk.library.as_ref().map(|one| one.name.clone());
            let place = desk.connection.as_ref();
            let place = place.map(|one| one.text(Blank::Name).to_owned());
            account.or(library).or(place).unwrap()
        };
        let names = ["Kids", "Children", "Children"];
        let password = people::Edit::Password("secret words".into());
        let folder = libraries::Edit::Take("/media/kids".into());
        let mut desk = with_people();
        for (begin, edits, save) in [
            (
                vec![
                    Message::WriteAccount(None),
                    Message::EditAccount(password),
                ],
                names.map(|name| {
                    Message::EditAccount(people::Edit::Name(name.into()))
                }),
                Message::SaveAccount,
            ),
            (
                vec![
                    Message::Open(Page::Libraries),
                    Message::Yes,
                    Message::WriteLibrary(None),
                    Message::EditLibrary(folder),
                ],
                names.map(|name| {
                    Message::EditLibrary(libraries::Edit::Name(name.into()))
                }),
                Message::SaveLibrary,
            ),
            (
                vec![
                    Message::Open(Page::Connections),
                    Message::Yes,
                    Message::Connect(Part::Target),
                    typed(Blank::Address, "https://ntfy.sh/attic"),
                ],
                names.map(|name| typed(Blank::Name, name)),
                Message::SaveConnection,
            ),
        ] {
            let [first, meanwhile, later] = edits;
            for message in begin.into_iter().chain([first]) {
                desk.update(message);
            }
            let sent = form(&desk.update(save));
            desk.update(meanwhile);
            assert_eq!(name(&desk), "Kids", "that is on its way");
            desk.update(Message::Answered(sent, refused()));
            desk.update(later);
            assert_eq!(name(&desk), "Children");
        }
    }

    #[test]
    fn a_program_is_explained_once_it_is_connected() {
        let mut desk = desk();
        let effects = desk.update(Message::Open(Page::Connections));
        assert!(asked(&effects).contains(&connections::CONNECTIONS.into()));
        let mut all = sample::connections();
        let finder = all.programs.remove(0);
        desk.update(Message::Answered(Ask::Connections, ok(&all)));
        desk.update(Message::Connect(Part::Program));
        desk.update(typed(Blank::Address, "nas:8080"));
        assert_eq!(desk.update(Message::TryDraft), [], "it has no key");
        desk.update(typed(Blank::Key, "0123"));
        let look = only(desk.update(Message::TryDraft));
        assert_eq!(look.path, connections::VISIT);
        let refused = r#"{"error":{"message":"It does not answer"}}"#;
        let refused = Ok((422, refused.to_owned()));
        desk.update(Message::Answered(look.ask, refused));
        let wrong = desk.connection.as_ref().unwrap().wrong.clone();
        assert_eq!(wrong.unwrap().1, "It does not answer");

        let look = only(desk.update(Message::TryDraft));
        desk.update(Message::Answered(look.ask, ok(&sample::sight())));
        assert!(!desk.connection.as_ref().unwrap().needs_a_look());
        let save = only(desk.update(Message::SaveConnection));
        assert_eq!(
            (save.method, &*save.path),
            (Method::Post, connections::PROGRAMS)
        );
        let id = finder.id.clone();
        all.programs.insert(0, finder);
        let all = Connected {
            connections: all,
            enter: None,
        };
        desk.update(Message::Answered(save.ask, ok(&all)));
        assert_eq!(desk.connection, None);
        assert!(desk.is_subject(&Subject::Connection(Part::Program, id)));

        // A folder without a library gets one, with its path filled in.
        let folder = "/mnt/media/anime".to_owned();
        let kind = libraries::Kind::Series;
        desk.update(Message::FillLibrary(kind, folder.clone()));
        assert_eq!(desk.page(), Page::Libraries);
        let draft = desk.library.as_ref().unwrap();
        assert_eq!((draft.kind, &draft.folders), (kind, &vec![folder]));
    }

    #[test]
    fn whoever_changes_a_connection_comes_back_to_it() {
        let mut desk = desk();
        let all = sample::connections();
        let (part, id) = (Part::Program, all.programs[0].id.clone());
        let finder = Subject::Connection(part, id.clone());
        desk.update(Message::Answered(Ask::Connections, ok(&all)));
        desk.update(Message::Look(finder.clone()));
        desk.update(Message::Reconnect(part, id));
        desk.update(Message::Shut);
        assert!(desk.connection.is_some(), "somebody writes there");
        assert!(desk.is_subject(&finder));
        desk.update(Message::Close);
        assert_eq!(desk.connection, None);
        assert!(desk.is_subject(&finder));
        desk.update(Message::Shut);
        assert_eq!(desk.subject, None);
    }

    #[test]
    fn what_does_not_work_is_found_in_its_own_tab() {
        let mut desk = desk();
        let mut all = sample::connections();
        all.programs.remove(1);
        desk.update(Message::Answered(Ask::Connections, ok(&all)));
        assert!(!desk.warns(Tab::Programs), "the others are well");
        assert!(desk.warns(Tab::Messages) && desk.warns(Tab::Keys));
        assert!(!desk.warns(Tab::Rules), "it is not about connections");
        let (part, id) = (Part::Target, all.targets[1].id.clone());
        let subject = Subject::Connection(part, id.clone());
        let one = Some((part, id));
        let remedy = health::Remedy::OpenConnections { one };
        desk.update(Message::Remedy(remedy));
        assert_eq!((desk.page(), desk.tab), (Page::Connections, Tab::Messages));
        assert!(desk.is_subject(&subject));
        // The search leads to another tab of the page that is open.
        desk.update(Message::Search("script".into()));
        let [script]: [Find; 1] = desk.found().try_into().unwrap();
        desk.update(script.message());
        assert_eq!((desk.search.as_str(), desk.tab), ("", Tab::Keys));
    }

    /// Sends the form for a new key.
    fn make_key(desk: &mut Desk, all: &Connections) -> Request {
        desk.update(Message::Open(Page::Connections));
        desk.update(Message::Answered(Ask::Connections, ok(all)));
        desk.update(Message::Connect(Part::Key));
        desk.update(typed(Blank::Name, "Homepage"));
        only(desk.update(Message::SaveConnection))
    }

    #[test]
    fn a_new_key_stays_until_somebody_has_it() {
        let mut desk = desk();
        let all = sample::connections();
        let save = make_key(&mut desk, &all);
        assert_eq!(save.path, connections::KEYS);
        desk.update(Message::Close);
        assert!(desk.connection.is_some(), "it would be lost");
        let made = sample::new_key();
        let effects = desk.update(Message::Answered(save.ask, ok(&made)));
        assert!(asked(&effects).contains(&connections::CONNECTIONS.into()));

        stays(&mut desk, &made.key);
        desk.update(Message::Close);
        assert_eq!((&desk.connection, &desk.subject), (&None, &None));
        desk.update(Message::Connect(Part::Target));
        assert!(desk.connection.is_some());
    }

    /// Whatever somebody looks at instead, it is there when they come back.
    fn stays(desk: &mut Desk, secret: &str) {
        let finder = sample::connections().programs[0].id.clone();
        for elsewhere in [
            Message::Shut,
            Message::Look(Subject::Connection(Part::Program, finder.clone())),
            Message::Tab(Tab::Messages),
            Message::Connect(Part::Target),
            Message::Renew(finder),
            Message::Open(Page::People),
            Message::Close,
            Message::Look(Subject::Account(Uuid::from_u128(1))),
            Message::Close,
            Message::Type("scanning.watch.every".into(), "5".into()),
            Message::Open(Page::Connections),
        ] {
            desk.update(elsewhere);
            let draft = desk.connection.as_ref().unwrap();
            let mut made = draft.made.iter().map(|(_, text)| text);
            assert!(made.any(|text| text.contains(secret)));
            assert!(desk.has_drafts());
        }
        assert!(!format!("{desk:?}").contains(secret));
    }

    #[test]
    fn an_address_to_enter_by_hand_stays_until_somebody_has_it() {
        let mut desk = desk();
        desk.update(Message::Open(Page::Connections));
        let mut all = sample::connections();
        let id = all.programs.remove(2).id;
        desk.update(Message::Answered(Ask::Connections, ok(&all)));
        desk.update(Message::Connect(Part::Program));
        let by_hand = Message::EditConnection(Fill::Way(Way::Hand));
        let place = only(desk.update(by_hand));
        assert_eq!(place.path, connections::VISIT);
        desk.update(Message::Answered(place.ask, ok(&sample::sight())));
        assert_eq!(desk.update(Message::SaveConnection), [], "no name yet");
        desk.update(typed(Blank::Name, "TV recorder"));
        let save = only(desk.update(Message::SaveConnection));
        desk.update(Message::Close);
        assert!(desk.connection.is_some(), "it would be lost");
        let made = sample::connected();
        desk.update(Message::Answered(save.ask, ok(&made)));
        let program = Subject::Connection(Part::Program, id.clone());
        assert!(desk.is_subject(&program), "it says when a message came");
        let secret = made.enter.unwrap();
        stays(&mut desk, &secret);
        desk.update(Message::Close);
        assert_eq!(desk.connection, None);

        // Whoever lost it gets another one, also if they do not wait for it.
        desk.update(Message::Renew(id));
        let save = only(desk.update(Message::SaveConnection));
        assert_eq!(save.method, Method::Put);
        desk.update(Message::Open(Page::People));
        desk.update(Message::Answered(save.ask, ok(&sample::connected())));
        let notice = desk.console.notices().last().unwrap();
        assert!(notice.text.starts_with("The new address"), "{notice:?}");
        assert!(!notice.wrong);
        assert!(desk.issues().iter().any(|issue| matches!(
            issue.remedy,
            Some((_, Message::Open(Page::Connections), false))
        )));
        assert_eq!(desk.subject, None);
        stays(&mut desk, &secret);
    }

    #[test]
    fn whoever_left_meanwhile_hears_where_their_new_key_is() {
        let refused = r#"{"error":{"message":"The disk is full"}}"#;
        let refused = Ok((507, refused.to_owned()));
        for (answer, said) in [
            (
                ok(&sample::new_key()),
                "The new key is on the page Connections",
            ),
            (refused, "The disk is full."),
        ] {
            let mut desk = desk();
            let save = make_key(&mut desk, &sample::connections());
            desk.update(Message::Open(Page::People));
            desk.update(Message::Look(Subject::Account(Uuid::from_u128(1))));
            desk.update(Message::Close);
            assert_eq!(desk.subject, None, "the key is not in the way");
            desk.update(Message::Answered(save.ask, answer));
            let notice = desk.console.notices().last().unwrap();
            assert!(notice.text.starts_with(said), "{}", notice.text);
            assert_eq!(notice.wrong, said == "The disk is full.");
            assert_eq!(desk.console.alert().is_some(), notice.wrong);
            assert_eq!(desk.alarms(), desk.issues().len());
        }
    }

    #[test]
    fn a_late_answer_does_not_end_up_in_another_form() {
        let refused: Answer = Ok((
            422,
            r#"{"error":{"message":"It does not answer"}}"#.to_owned(),
        ));
        let mut desk = desk();
        desk.update(Message::Open(Page::Connections));
        let mut sent = |address: &str, how: Message| {
            desk.update(Message::Close);
            desk.update(Message::Connect(Part::Target));
            desk.update(typed(Blank::Address, address));
            only(desk.update(how)).ask
        };
        let first = sent("https://ntfy.sh/a", Message::SaveConnection);
        let test = sent("https://ntfy.sh/b", Message::TryDraft);
        let last = sent("https://ntfy.sh/c", Message::SaveConnection);
        desk.update(Message::Answered(first, refused.clone()));
        desk.update(Message::Answered(test, ok(&())));
        let notice = desk.console.notices().last().unwrap();
        assert_eq!(notice.text, "It does not answer.");
        let draft = desk.connection.as_ref().unwrap();
        assert_eq!(draft.text(Blank::Address), "https://ntfy.sh/c");
        assert_eq!((&draft.wrong, draft.arrived), (&None, false));
        assert!(draft.sending, "nobody has answered this one yet");
        desk.update(Message::Answered(last, refused));
        let draft = desk.connection.as_ref().unwrap();
        assert!(draft.wrong.is_some() && !draft.sending);
    }

    #[test]
    fn what_a_program_was_not_told_has_to_be_done_by_hand() {
        let mut desk = desk();
        desk.update(Message::Open(Page::Connections));
        let question = Question::Disconnect {
            part: Part::Program,
            id: "film-finder-5ij2".into(),
            name: "Film finder".into(),
        };
        desk.update(Message::Ask(question));
        let request = only(desk.update(Message::Yes));
        assert_eq!(request.method, Method::Delete);
        let left = "Film finder still has a webhook to this server";
        let parted = connections::Parted {
            connections: sample::connections(),
            left: Some(left.into()),
        };
        desk.update(Message::Answered(request.ask, ok(&parted)));
        let notice = desk.console.notices().last().unwrap();
        assert_eq!((&*notice.text, notice.wrong), (&*format!("{left}."), true));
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
