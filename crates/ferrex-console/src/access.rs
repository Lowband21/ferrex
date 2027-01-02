//! What somebody may do on the server, and what a console offers them.
//!
//! The server looks into [`needed`] before it answers an administrative
//! request. Both consoles ask the same table what to show, so that nobody
//! finds a button that is refused.

use crate::{
    ask::Method::{self, Delete, Get, Post, Put},
    backup,
    connections::{self, Part},
    day,
    desk::{Desk, Message, Subject},
    health::{self, Remedy},
    jobs, libraries, log, machine, origins,
    page::{MENU, Page, Tab, Tile},
    people::{self, Draft, Edit},
    question::Question,
    review,
    rights::{self, Held},
    shares,
    sources::catalogue,
    viewing,
};
use ferrex_api_types::api::routes::v1::{
    admin::{self, playback},
    discovery,
};
use ferrex_settings::wire as settings;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

/// Some routes, and rights of which one is enough for them. The one that
/// allows the least comes first, since people are told to ask for it. Where
/// there is none, only administrators get through.
type Row = (Method, &'static [&'static str], &'static [&'static str]);

const TABLE: &[Row] = &[
    (
        Get,
        &[
            admin::USERS,
            admin::USER_SESSIONS,
            admin::USER_CONTENT_ACCESS,
        ],
        &["users:read"],
    ),
    // Nobody can look after accounts without seeing them.
    (
        Get,
        &[people::PEOPLE],
        &[
            "users:read",
            "users:create",
            "users:update",
            "users:delete",
            "users:manage_roles",
        ],
    ),
    (Post, &[admin::USERS, people::PEOPLE], &["users:create"]),
    (Put, &[admin::USER_ITEM], &["users:update"]),
    (
        Delete,
        &[admin::REVOKE_SESSION, people::DEVICE],
        &["users:update"],
    ),
    (Post, &[people::SIGN_OUT], &["users:update"]),
    // It asks again for what is different.
    (
        Put,
        &[people::PERSON],
        &["users:update", "users:manage_roles"],
    ),
    (
        Delete,
        &[admin::USER_ITEM, people::PERSON],
        &["users:delete"],
    ),
    // Whoever decides what others may see can also widen their own view.
    (
        Put,
        &[admin::USER_ROLES, admin::USER_CONTENT_ACCESS],
        &["users:manage_roles"],
    ),
    (
        Get,
        &[
            admin::STATS,
            playback::ACTIVITY,
            playback::DEVICES,
            playback::COVERAGE,
            admin::security::SETTINGS,
            admin::demo::STATUS,
            discovery::MODEL,
            discovery::BUDGET,
            settings::SETTINGS,
            settings::HISTORY,
            machine::MACHINE,
            viewing::HISTORY,
            viewing::STATISTICS,
        ],
        &["server:read_settings"],
    ),
    (Post, &[settings::CHECK], &["server:read_settings"]),
    // Whoever starts jobs and backups has to see what became of them.
    (
        Get,
        &[health::HEALTH, jobs::JOBS, day::DAY],
        &["server:read_settings", "server:manage_tasks"],
    ),
    // Whoever starts from nothing does so there, after a last backup.
    (
        Get,
        &[backup::BACKUPS],
        &[
            "server:read_settings",
            "server:manage_tasks",
            "server:reset_database",
        ],
    ),
    (
        Put,
        &[
            playback::LIMITS,
            admin::security::SETTINGS,
            discovery::MODEL,
            discovery::BUDGET,
            settings::SETTINGS,
        ],
        &["server:update_settings"],
    ),
    (Post, &[settings::UNDO], &["server:update_settings"]),
    (
        Post,
        &[
            playback::TEST,
            playback::STOP,
            admin::demo::RESET,
            admin::demo::RESIZE,
            health::LOOK_AGAIN,
            backup::BACKUPS,
            jobs::TRY_AGAIN,
            jobs::FORGET,
            jobs::RUN,
        ],
        &["server:manage_tasks"],
    ),
    (
        Get,
        &[admin::CHANGES, log::LOG, log::REPORT],
        &["server:read_logs"],
    ),
    // Everybody has libraries:read. This also tells where the files are, and
    // who else sees them.
    (
        Get,
        &[libraries::LIBRARIES],
        &[
            "libraries:scan",
            "libraries:create",
            "libraries:update",
            "libraries:delete",
        ],
    ),
    (Post, &[libraries::LIBRARIES], &["libraries:create"]),
    (Put, &[libraries::LIBRARY], &["libraries:update"]),
    (Delete, &[libraries::LIBRARY], &["libraries:delete"]),
    (Post, &[libraries::RESET], &["libraries:delete"]),
    (Post, &[libraries::SCAN], &["libraries:scan"]),
    (
        Get,
        &[
            admin::playback_markers::LIBRARY,
            admin::playback_markers::STATUS,
            admin::playback_markers::FILE,
        ],
        &["libraries:update"],
    ),
    (
        Post,
        &[
            admin::playback_markers::LIBRARY,
            admin::playback_markers::FILE,
            admin::playback_markers::EDGE,
        ],
        &["libraries:update"],
    ),
    // To choose the folders of a library.
    (
        Get,
        &[admin::MEDIA_ROOT_BROWSER, libraries::FOLDERS],
        &["libraries:create", "libraries:update"],
    ),
    // Whoever has a library scanned has to see what came of it.
    (
        Get,
        &[
            review::REVIEW,
            review::CASE,
            review::SEARCH,
            review::EFFECT,
            review::ART,
        ],
        &["libraries:scan", "libraries:update"],
    ),
    (
        Post,
        &[
            review::DECIDE,
            review::local::PATH,
            review::music::PATH,
            review::SHOKO,
            review::progress::PATH,
        ],
        &["libraries:update"],
    ),
    (Post, &[review::music::REFERENCE], &[]),
    (Get, &[admin::dev::RESET_CHECK], &["server:reset_database"]),
    (
        Post,
        &[admin::dev::RESET_DATABASE, backup::START_FROM_NOTHING],
        &["server:reset_database"],
    ),
    // A backup holds everything there is, passwords and keys included. So
    // only administrators take one away, bring one in, delete, restore or
    // give up one.
    (Get, &[backup::BACKUP], &[]),
    (Delete, &[backup::BACKUP], &[]),
    (Post, &[backup::UPLOAD, backup::RESTORE, backup::GO_ON], &[]),
    // Every connection has a key or a password, and with a new key one can do
    // everything.
    (Get, &[crate::broadcast::SETUP], &[]),
    (Put, &[crate::broadcast::SETUP], &[]),
    (
        Post,
        &[crate::broadcast::LOOKUP, crate::broadcast::ACTIVATE],
        &[],
    ),
    (Get, &[connections::CONNECTIONS], &[]),
    (
        Post,
        &[
            connections::KEYS,
            connections::TARGETS,
            connections::TRY_TARGET,
            connections::PROGRAMS,
            connections::VISIT,
            connections::TRY_PROGRAM,
        ],
        &[],
    ),
    (Put, &[connections::TARGET, connections::PROGRAM], &[]),
    (
        Delete,
        &[connections::KEY, connections::TARGET, connections::PROGRAM],
        &[],
    ),
    // A login for somebody else's system is worth as much as one for this
    // server, and what is taken from there is what everybody sees.
    (
        Get,
        &[
            origins::ORIGINS,
            origins::OVERVIEW,
            origins::SECTIONS,
            origins::LANGUAGES,
            origins::OFFERS,
            origins::NUMBERS,
            origins::OFFER,
            origins::COVER,
            origins::COMPARE,
            origins::TITLES,
            origins::UNCLEAR,
            origins::RULES,
        ],
        &[],
    ),
    (
        Post,
        &[
            origins::ORIGINS,
            origins::TRY,
            origins::REFRESH,
            origins::PREVIEW,
            origins::PREVIEW_TITLES,
        ],
        &[],
    ),
    (
        Put,
        &[
            origins::ORIGIN,
            origins::SWITCH,
            origins::AUDIENCE,
            origins::OFFERS,
            origins::OFFER,
            origins::RULES,
        ],
        &[],
    ),
    (Delete, &[origins::ORIGIN, origins::REFRESH], &[]),
    // The same goes for what other servers may use here.
    (
        Get,
        &[
            shares::SHARES,
            shares::USE,
            shares::CHOICES,
            shares::TITLES,
            shares::COLLECTIONS,
        ],
        &[],
    ),
    (
        Post,
        &[
            shares::SHARES,
            shares::PREVIEW,
            shares::AGREE,
            shares::ACCEPT,
        ],
        &[],
    ),
    (Put, &[shares::SHARE, shares::PAUSE], &[]),
    (Delete, &[shares::SHARE, shares::VIEWER], &[]),
    (Post, &[admin::sessions::REGISTER], &[]),
    (Delete, &[admin::sessions::REMOVE], &[]),
];

/// Rights of which one is enough for an administrative route, by the name
/// that the server knows it by. Only administrators may use one that asks for
/// none, or that is not in the table.
pub fn needed(method: Method, route: &str) -> Option<&'static [&'static str]> {
    look_up(method, |one| one == route)
}

/// The same for an address, such as `/people/7?all` of `/people/{id}`.
pub(crate) fn needed_at(
    method: Method,
    address: &str,
) -> Option<&'static [&'static str]> {
    let path = address.split('?').next().unwrap_or_default();
    // `/backups/upload` is not a backup with that name.
    needed(method, path).or_else(|| look_up(method, |one| holds(one, path)))
}

fn look_up(
    method: Method,
    fits: impl Fn(&str) -> bool,
) -> Option<&'static [&'static str]> {
    let mut rows = TABLE.iter().filter(|(one, ..)| *one == method);
    let row = rows.find(|(_, routes, _)| routes.iter().any(|one| fits(one)));
    row.map(|(.., rights)| *rights)
}

/// Whether a path is one of those that a route stands for.
fn holds(route: &str, path: &str) -> bool {
    let (parts, names) = (|| route.split('/'), || path.split('/'));
    let mut pairs = parts().zip(names());
    parts().count() == names().count()
        && pairs.all(|(part, name)| part == name || part.starts_with('{'))
}

/// Who can help somebody who may not do something.
pub fn help(method: Method, route: &str) -> String {
    let right = needed(method, route).and_then(|rights| rights.first());
    match right.and_then(|right| rights::title(right)) {
        Some(right) => format!(
            "An administrator can give you the right \u{201c}{right}\u{201d}."
        ),
        None => "Only an administrator may do that.".into(),
    }
}

/// What somebody may do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    /// Administrators may do everything, whatever else is decided for them.
    everything: bool,
    /// The names of the rights they have.
    rights: BTreeSet<String>,
}

impl Access {
    /// What an account may do with these rights.
    pub fn new<'a>(
        administrator: bool,
        rights: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self {
            everything: administrator,
            rights: rights.into_iter().map(str::to_owned).collect(),
        }
    }

    /// What an administrator may do.
    pub fn all() -> Self {
        Self::new(true, [])
    }

    /// Whether it is an administrator.
    pub fn is_administrator(&self) -> bool {
        self.everything
    }

    /// Whether they have a right.
    pub fn has(&self, right: &str) -> bool {
        self.everything || self.rights.contains(right)
    }

    /// Whether the server lets them do this at an address.
    pub fn allows(&self, method: Method, address: &str) -> bool {
        // Looking at protected media requires both rights, including when
        // the caller already has permission to correct its metadata.
        if method == Post
            && !self.has("media:stream")
            && holds(
                admin::playback_markers::EDGE,
                address.split('?').next().unwrap_or_default(),
            )
        {
            return false;
        }
        let needed = needed_at(method, address);
        debug_assert!(needed.is_some(), "{address} is not in the table");
        let mut enough = needed.unwrap_or_default().iter();
        self.everything || enough.any(|right| self.has(right))
    }

    /// Whether they may see what is at an address.
    pub fn reads(&self, address: &str) -> bool {
        self.allows(Get, address)
    }

    /// Whether there is something for them on a page.
    pub fn opens(&self, page: Page) -> bool {
        page.reads().iter().any(|route| self.reads(route))
    }

    /// The parts of a page that they may see.
    pub fn tabs(&self, page: Page) -> impl Iterator<Item = Tab> {
        let tabs = page.tabs().iter().copied();
        tabs.filter(move |tab| self.reads(tab.reads()))
    }

    /// Whether they see this part of the overview.
    pub fn shows(&self, tile: Tile) -> bool {
        self.reads(tile.reads())
    }

    /// The headings of the menu, each with the pages that open for them.
    pub fn menu(&self) -> impl Iterator<Item = (&'static str, Vec<Page>)> {
        let groups = MENU.iter().map(move |group| {
            let pages = group.pages.iter().copied();
            (
                group.title,
                pages.filter(|page| self.opens(*page)).collect(),
            )
        });
        groups.filter(|(_, pages): &(_, Vec<_>)| !pages.is_empty())
    }

    /// Whether they look after the server, at least in part.
    pub fn looks_after(&self) -> bool {
        self.menu().next().is_some()
    }
}

impl Desk {
    /// Whether the account may do what this message leads to. What it may not
    /// do is not offered.
    pub fn may(&self, message: &Message) -> bool {
        let access = &self.console.access;
        let (method, route) = match message {
            // Nothing is asked of the server, or it was offered before.
            Message::Tick(_)
            | Message::Answered(..)
            | Message::Leave
            | Message::SignOut
            | Message::Search(_)
            | Message::Close
            | Message::Shut
            | Message::Reveal(_)
            | Message::Discard
            | Message::Copy(_)
            | Message::Read(_)
            | Message::NoBrowser(_)
            | Message::AllRights(_)
            | Message::Saved(_)
            | Message::Brought(_)
            | Message::Yes
            | Message::No
            | Message::ToList
            | Message::Issues(_)
            | Message::Dismiss(_) => return true,
            Message::Open(page) => return access.opens(*page),
            Message::OpenBroadcast => (Get, crate::broadcast::SETUP),
            Message::Broadcast(_) => (Put, crate::broadcast::SETUP),
            Message::Tab(tab) => (Get, tab.reads()),
            Message::Look(subject) => (Get, subject.route()),
            Message::Section(_) => (Get, settings::SETTINGS),
            Message::Type(key, _)
            | Message::Choose(key, _)
            | Message::Step(key, _)
            | Message::Unset(key) => {
                let settings = &self.console.settings;
                let one = settings.setting(key);
                return one.is_some_and(|one| settings.may_change(one));
            }
            Message::Apply => (Put, settings::SETTINGS),
            Message::Undo(_) => (Post, settings::UNDO),
            Message::WriteAccount(id) => return self.may_write(*id),
            Message::EditAccount(edit) => return self.may_edit(edit),
            Message::SaveAccount => {
                let draft = self.account.as_ref();
                return draft.is_some_and(|draft| self.may_write(draft.id));
            }
            Message::WriteLibrary(None) => (Post, libraries::LIBRARIES),
            Message::WriteLibrary(Some(_)) => (Put, libraries::LIBRARY),
            Message::EditLibrary(_) | Message::SaveLibrary => {
                match &self.library {
                    Some(draft) if draft.id.is_some() => {
                        (Put, libraries::LIBRARY)
                    }
                    _ => (Post, libraries::LIBRARIES),
                }
            }
            Message::FillLibrary(..) => (Post, libraries::LIBRARIES),
            Message::LookInto(_) => (Get, libraries::FOLDERS),
            Message::Connect(part) => part.saved_at(false),
            Message::Reconnect(part, _) => part.saved_at(true),
            Message::Renew(_) => Part::Program.saved_at(true),
            Message::EditConnection(_) | Message::SaveConnection => {
                match &self.connection {
                    Some(draft) => draft.part.saved_at(draft.id.is_some()),
                    None => return false,
                }
            }
            Message::TryDraft => {
                let draft = self.connection.as_ref();
                return draft.is_some_and(|one| self.may_try(one.part, false));
            }
            Message::Try(part, _) => return self.may_try(*part, true),
            Message::WriteSource(None) => (Post, origins::ORIGINS),
            Message::WriteSource(Some(_)) => (Put, origins::ORIGIN),
            Message::EditSource(_) | Message::SaveSource => {
                match &self.source {
                    Some(draft) if draft.id.is_some() => (Put, origins::ORIGIN),
                    Some(draft) if draft.joins() => (Post, shares::ACCEPT),
                    _ => (Post, origins::ORIGINS),
                }
            }
            Message::JoinServer => (Post, shares::ACCEPT),
            Message::WriteShare(None) | Message::InviteAgain(_) => {
                (Post, shares::SHARES)
            }
            Message::WriteShare(Some(_)) => (Put, shares::SHARE),
            Message::EditShare(_) | Message::SaveShare => match &self.share {
                Some(draft) if draft.id.is_some() => (Put, shares::SHARE),
                _ => (Post, shares::SHARES),
            },
            Message::FindToShare => (Get, shares::TITLES),
            Message::MoreToShare => (Post, shares::PREVIEW),
            Message::Agree(_) => (Post, shares::AGREE),
            Message::PauseShare(..) => (Put, shares::PAUSE),
            Message::FreeViewer(..) => (Delete, shares::VIEWER),
            Message::TrySource => (Post, origins::TRY),
            Message::SwitchSource(..) => (Put, origins::SWITCH),
            Message::LetWatch(..) => (Put, origins::AUDIENCE),
            Message::LookThrough(_, true) => (Post, origins::REFRESH),
            Message::LookThrough(_, false) => (Delete, origins::REFRESH),
            Message::OpenSource(_, tab) | Message::OpenShare(_, tab) => {
                (Get, tab.reads())
            }
            Message::ShowSeries(_) => (Get, origins::ORIGINS),
            Message::Unclear(..) => (Get, origins::UNCLEAR),
            Message::EditLogin(_) | Message::SaveLogin => {
                (Put, origins::ORIGIN)
            }
            Message::Catalogue(catalogue::Action::Decide(..)) => {
                (Put, origins::OFFER)
            }
            // Several are chosen to decide about them.
            Message::Catalogue(
                catalogue::Action::Many(_)
                | catalogue::Action::Tick(..)
                | catalogue::Action::All
                | catalogue::Action::Clear
                | catalogue::Action::Into(_),
            ) => (Put, origins::OFFERS),
            Message::Offers(_) | Message::Catalogue(_) => {
                (Get, origins::OFFERS)
            }
            Message::Taking(_) => (Put, origins::RULES),
            Message::Scan(..) | Message::ScanAll => (Post, libraries::SCAN),
            Message::Person(_)
            | Message::Title(_)
            | Message::OlderViewings
            | Message::FindWatched(_) => (Get, viewing::HISTORY),
            Message::Days(_) => (Get, viewing::STATISTICS),
            Message::ReviewGroup(_)
            | Message::ReviewLibrary(_)
            | Message::OlderReview
            | Message::Pick(_)
            | Message::ChooseTitle(_) => (Get, review::REVIEW),
            // Several are picked, and other titles searched for, to decide.
            Message::ReviewProgress(_) => (Post, review::progress::PATH),
            Message::MarkerReview(
                review::markers::Action::Audition(_)
                | review::markers::Action::Listen
                | review::markers::Action::UseFrame(_),
            ) => (Post, admin::playback_markers::EDGE),
            Message::MarkerReview(_) => (Post, admin::playback_markers::FILE),
            Message::AlbumReview(review::albums::Input::Probe) => {
                (Post, review::music::REFERENCE)
            }
            Message::AlbumReview(_) => (Post, review::music::PATH),
            Message::LocalReview(_)
            | Message::Also(_)
            | Message::PickRelated
            | Message::TypeTitle(_)
            | Message::CompareShoko
            | Message::FindTitle
            | Message::Decide(_) => (Post, review::DECIDE),
            Message::ChangesOf(_)
            | Message::ChangesOn(_)
            | Message::OlderChanges => (Get, admin::CHANGES),
            Message::Remedy(remedy) => return self.may_help(remedy),
            Message::FindLines(_)
            | Message::LogLevel(_)
            | Message::LogPart(_)
            | Message::LogFind(_)
            | Message::Follow(_)
            | Message::LogBack => (Get, log::LOG),
            Message::Save(file) => return access.reads(&file.path),
            Message::BringBackup => (Post, backup::UPLOAD),
            Message::TryAgain(_) => (Post, jobs::TRY_AGAIN),
            Message::Forget(_) => (Post, jobs::FORGET),
            Message::Run(_) => (Post, jobs::RUN),
            Message::TryConverters => (Post, playback::TEST),
            Message::BackUp => (Post, backup::BACKUPS),
            Message::GoOn => (Post, backup::GO_ON),
            Message::Ask(question) => return self.may_ask(question),
        };
        access.allows(method, route)
    }

    fn may_help(&self, remedy: &Remedy) -> bool {
        let access = &self.console.access;
        match remedy {
            Remedy::OpenSetting { .. } => access.reads(settings::SETTINGS),
            Remedy::OpenLibrary { id } if id.is_empty() => {
                access.allows(Post, libraries::LIBRARIES)
            }
            Remedy::OpenLibrary { .. } => access.reads(libraries::LIBRARIES),
            Remedy::OpenPlayback => access.opens(Page::Playback),
            Remedy::OpenJobs => access.opens(Page::Jobs),
            Remedy::OpenBackups => access.opens(Page::Backups),
            Remedy::OpenReview => access.opens(Page::Review),
            Remedy::OpenConnections { .. } => access.opens(Page::Connections),
            Remedy::OpenSources { .. } => access.opens(Page::Sources),
            Remedy::LookAgain => access.allows(Post, health::LOOK_AGAIN),
            Remedy::Unknown => false,
        }
    }

    fn may_ask(&self, question: &Question) -> bool {
        let (method, route) = match question {
            Question::Leave(_) => return true,
            Question::Stop { .. } => (Post, playback::STOP),
            Question::Restore { .. } => (Post, backup::RESTORE),
            Question::SignOut { .. } => (Post, people::SIGN_OUT),
            Question::RemoveAccount { .. } => (Delete, people::PERSON),
            Question::RemoveDevice { .. } => (Delete, people::DEVICE),
            Question::RemoveLibrary { .. } => (Delete, libraries::LIBRARY),
            Question::ResetLibrary { .. } => (Post, libraries::RESET),
            Question::StartFromNothing => (Post, backup::START_FROM_NOTHING),
            Question::RemoveBackup { .. } => (Delete, backup::BACKUP),
            Question::Disconnect { part, .. } => (Delete, part.ended_at()),
            Question::LeaveSource { .. } => (Delete, origins::ORIGIN),
            Question::EndShare { .. } => (Delete, shares::SHARE),
        };
        let theirs = match question {
            // Nobody should lock themselves out by a slip.
            Question::RemoveAccount { id, .. } => {
                self.may_touch(*id) && !self.is_own(*id)
            }
            Question::SignOut { id, .. }
            | Question::RemoveDevice { account: id, .. } => self.may_touch(*id),
            _ => true,
        };
        theirs && self.console.access.allows(method, route)
    }

    /// Whether they may find out if a connection works, before it is saved or
    /// once it `is_there`.
    fn may_try(&self, part: Part, is_there: bool) -> bool {
        let route = part.tried_at(is_there);
        route.is_some_and(|route| self.console.access.allows(Post, route))
    }

    /// Whether they may add an account, or change the one with this id.
    fn may_write(&self, account: Option<Uuid>) -> bool {
        let access = &self.console.access;
        match account {
            None => access.allows(Post, people::PEOPLE),
            Some(id) => {
                access.allows(Put, people::PERSON) && self.may_touch(id)
            }
        }
    }

    /// Only administrators change, delete or sign out an administrator.
    fn may_touch(&self, account: Uuid) -> bool {
        let people = self.console.people.as_ref();
        self.console.access.is_administrator()
            || people.is_some_and(|all| !all.is_administrator(account))
    }

    fn is_own(&self, account: Uuid) -> bool {
        let people = self.console.people.as_ref();
        let one = people.and_then(|all| all.account(account));
        one.is_some_and(|one| one.you)
    }

    /// Whether they may decide what the account that they add or change may do
    /// and see.
    pub fn may_decide(&self) -> bool {
        self.may_edit(&Edit::Everything(true))
    }

    /// What they can decide about a right of that account. How it is now is
    /// always among it.
    pub fn choices(
        &self,
        held: &Held<'_>,
    ) -> Vec<(Option<bool>, &'static str)> {
        let now = held.choice();
        let mut choices = rights::CHOICES.to_vec();
        choices.retain(|(choice, _)| {
            let edit = Edit::Right(held.right.name.clone(), *choice);
            *choice == now || self.may_edit(&edit)
        });
        choices
    }

    /// Whether they may change this about the account that they add or change.
    /// The server refuses all that is sent if one thing in it is not theirs
    /// to decide.
    pub fn may_edit(&self, edit: &Edit) -> bool {
        let access = &self.console.access;
        let (Some(all), Some(draft)) = (&self.console.people, &self.account)
        else {
            return false;
        };
        if !self.may_write(draft.id) {
            return false;
        }
        let known = draft.id.and_then(|id| all.account(id));
        let own = known.is_some_and(|one| one.you);
        let new = known.is_none();
        // Whoever may add accounts may add those of viewers.
        let before = known.map_or_else(|| Draft::new(all), Draft::of);
        let mut after = draft.clone();
        after.edit(edit.clone());
        // Nobody gives a right that they do not have, or takes one from
        // themselves.
        let turns = |right: &str| match (
            before.allows(all, right),
            after.allows(all, right),
        ) {
            (false, true) => access.has(right),
            (true, false) => !own,
            _ => true,
        };
        let decides = access.has("users:manage_roles");
        match edit {
            Edit::Username(_) => new,
            Edit::Name(_) => new || access.has("users:update"),
            Edit::Active(_) => !own && (new || access.has("users:update")),
            Edit::Password(_) => new || access.is_administrator(),
            Edit::Everything(_) | Edit::Library(..) | Edit::Reason(..) => {
                decides
            }
            Edit::Right(right, _) => decides && turns(right),
            Edit::Role(id, _) => {
                let has = |draft: &Draft| draft.roles.contains(id);
                let role = all.roles.iter().find(|role| role.id == *id);
                decides
                    && match (has(&before), has(&after)) {
                        (false, true) => role.is_some_and(|role| {
                            role.rights.iter().all(|right| turns(right))
                                && (access.is_administrator()
                                    || !role.is_admin())
                        }),
                        (true, false) => !own,
                        _ => true,
                    }
            }
        }
    }
}

impl Subject {
    /// Where the server tells of it.
    fn route(&self) -> &'static str {
        match self {
            Self::Setting(_) => settings::SETTINGS,
            Self::Stream(_) => playback::ACTIVITY,
            Self::Failure(_) => jobs::JOBS,
            Self::Device(_) => playback::COVERAGE,
            Self::Backup(_) => backup::BACKUPS,
            Self::Line(_) => log::LOG,
            Self::Account(_) => people::PEOPLE,
            Self::Library(_) => libraries::LIBRARIES,
            Self::Change(_) => admin::CHANGES,
            Self::Connection(..) => connections::CONNECTIONS,
            Self::Offer(_) => origins::OFFER,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activity,
        changes::Area,
        clock::Clock,
        connections::draft::{Blank, Edit as Fill, Way},
        desk::{Download, Effect, Place},
        libraries::{Edit as Change, Kind, Order},
        log::Level,
        origins::{Asked, Only, Part as Takes},
        review::{Group, Verdict},
        sample,
        sharing::draft::{Blank as Limit, Edit as Shares},
        sources::{
            draft::{Blank as Asks, Edit as Typed},
            rules,
            viewers::Who,
        },
    };
    use ferrex_settings::Value;

    const ANNA: Uuid = Uuid::from_u128(1);
    const BEN: Uuid = Uuid::from_u128(2);
    const CLARA: Uuid = Uuid::from_u128(3);

    fn somebody(rights: &[&str]) -> Access {
        Access::new(false, rights.iter().copied())
    }

    #[test]
    fn a_route_has_one_row_and_its_rights_have_a_title() {
        let mut seen = BTreeSet::new();
        for (method, routes, rights) in TABLE {
            for route in *routes {
                assert!(seen.insert((method.name(), *route)), "{route}");
            }
            for right in *rights {
                assert!(rights::title(right).is_some(), "{right}");
            }
        }
    }

    #[test]
    fn musicbrainz_comparisons_require_library_update() {
        let probe = review::music::REFERENCE;
        assert!(
            !somebody(&["libraries:update", "libraries:scan"])
                .allows(Post, probe)
        );
        assert!(Access::all().allows(Post, probe));
        let path = review::music::PATH;
        assert!(!somebody(&["libraries:scan"]).allows(Post, path));
        assert!(somebody(&["libraries:update"]).allows(Post, path));
    }

    #[test]
    fn playback_markers_require_both_editor_and_stream_access_to_audition() {
        let route = admin::playback_markers::EDGE;
        let path = route.replace("{file_id}", "1");
        for address in [route, &path] {
            assert!(!somebody(&["libraries:update"]).allows(Post, address));
            assert!(!somebody(&["media:stream"]).allows(Post, address));
            assert!(
                somebody(&["libraries:update", "media:stream"])
                    .allows(Post, address)
            );
        }
    }

    #[test]
    fn an_address_needs_what_its_route_needs() {
        let root = "/api/v1/admin";
        for (method, address, route) in [
            (Get, "log?after=7", log::LOG),
            (Get, "log/report", log::REPORT),
            (Get, "backups/a.tar", backup::BACKUP),
            (Post, "backups/a.tar/restore", backup::RESTORE),
            (Post, "backups/upload", backup::UPLOAD),
            (Get, "review/art/w342/a.jpg", review::ART),
            (Delete, "people/7/devices/8", people::DEVICE),
        ] {
            let found = needed_at(method, &format!("{root}/{address}"));
            assert!(found.is_some(), "{address}");
            assert_eq!(found, needed(method, route), "{address}");
        }
        for address in ["backups/a.tar", "people/7", "backups/a/b/restore"] {
            let found = needed_at(Post, &format!("{root}/{address}"));
            assert_eq!(found, None, "{address}");
        }
    }

    #[test]
    fn album_comparisons_require_the_same_permission_as_other_release_edits() {
        for (rights, can_edit) in [
            ("libraries:scan", false),
            ("libraries:read", false),
            ("media:stream", false),
            ("libraries:update", true),
        ] {
            let access = somebody(&[rights]);
            assert_eq!(access.allows(Post, review::music::PATH), can_edit);
            let desk = Desk::new(Place::default(), access);
            assert_eq!(
                desk.may(&Message::AlbumReview(review::albums::Input::Reload)),
                can_edit
            );
        }
    }

    #[test]
    fn the_menu_has_the_pages_that_open() {
        let cases: [(&[&str], &[Page]); 7] = [
            (&["media:stream", "libraries:read"], &[]),
            (&["users:read"], &[Page::People]),
            (
                &["libraries:scan"],
                &[Page::Overview, Page::Libraries, Page::Review],
            ),
            (
                &["libraries:update"],
                &[
                    Page::Overview,
                    Page::Libraries,
                    Page::Review,
                    Page::PlaybackMarkers,
                ],
            ),
            (
                &["server:manage_tasks"],
                &[Page::Overview, Page::Jobs, Page::Backups],
            ),
            (&["server:read_logs"], &[Page::Log, Page::People]),
            (&["server:reset_database"], &[Page::Backups]),
        ];
        for (rights, pages) in cases {
            let access = somebody(rights);
            let menu = access.menu().flat_map(|(_, pages)| pages);
            assert_eq!(menu.collect::<Vec<_>>(), pages, "{rights:?}");
            assert_eq!(access.looks_after(), !pages.is_empty());
            let desk = Desk::new(Place::default(), access);
            if let Some(first) = pages.first() {
                assert_eq!(desk.page(), *first, "{rights:?}");
            }
        }
    }

    #[test]
    fn a_page_opens_at_the_part_that_can_be_seen() {
        let access = somebody(&["server:read_logs"]);
        let mut desk = Desk::new(Place::default(), access);
        desk.update(Message::Open(Page::People));
        assert_eq!(desk.tab, Tab::Changes);
        let access = somebody(&["server:read_settings"]);
        let mut desk = Desk::new(Place::default(), access);
        desk.update(Message::Open(Page::Libraries));
        assert_eq!(desk.tab, Tab::Scanning);
    }

    /// One of everything that can be done in a console.
    fn everything() -> Vec<Message> {
        let mut all = vec![Message::Tick(Clock::new(sample::NOW, 60))];
        for page in MENU.iter().flat_map(|group| group.pages) {
            all.push(Message::Open(*page));
            all.extend(page.tabs().iter().map(|tab| Message::Tab(*tab)));
        }
        let every = || "scanning.watch.every".to_owned();
        let film = || "the-fall".to_owned();
        let backup = || "a.tar".to_owned();
        let which = || sample::jobs().failed[0].which.clone();
        let folder = || "/mnt/media/Films".to_owned();
        let library = Uuid::from_u128(21);
        let words = || "dune".to_owned();
        let known = sample::connections();
        let finder = || known.programs[0].id.clone();
        let phone = || known.targets[0].id.clone();
        let source = sample::origins()[0].id;
        let title = sample::offers(source)[0].id;
        let share = sample::shares().remove(0);
        for subject in [
            Subject::Setting(every()),
            Subject::Stream(sample::key(1)),
            Subject::Failure(which()),
            Subject::Device(ANNA.to_string()),
            Subject::Backup(backup()),
            Subject::Line(7),
            Subject::Account(BEN),
            Subject::Library(library),
            Subject::Change(ANNA),
            Subject::Connection(Part::Program, finder()),
        ] {
            all.push(Message::Look(subject));
        }
        for remedy in [
            Remedy::OpenSetting { key: every() },
            Remedy::OpenLibrary { id: String::new() },
            Remedy::OpenLibrary {
                id: library.to_string(),
            },
            Remedy::OpenPlayback,
            Remedy::OpenJobs,
            Remedy::OpenBackups,
            Remedy::OpenReview,
            Remedy::OpenSources {
                one: Some(share.id),
                share: true,
            },
            Remedy::OpenConnections { one: None },
            Remedy::OpenConnections {
                one: Some((Part::Target, phone())),
            },
            Remedy::LookAgain,
        ] {
            all.push(Message::Remedy(remedy));
        }
        all.extend([
            Message::Search(words()),
            Message::Section("database".into()),
            Message::Type(every(), "5".into()),
            Message::Step(every(), 1),
            Message::Choose(every(), Value::from("9m")),
            Message::Apply,
            Message::Unset(every()),
            Message::Undo(7),
            Message::Open(Page::People),
            Message::WriteAccount(None),
            Message::EditAccount(Edit::Name("Dora".into())),
            Message::EditAccount(Edit::Password("secret words".into())),
            Message::SaveAccount,
            Message::WriteAccount(Some(BEN)),
            Message::EditAccount(Edit::Active(false)),
            Message::SaveAccount,
            Message::Open(Page::Libraries),
            Message::WriteLibrary(None),
            Message::LookInto(Some(folder())),
            Message::EditLibrary(Change::Take(folder())),
            Message::SaveLibrary,
            Message::WriteLibrary(Some(library)),
            Message::LookInto(None),
            Message::SaveLibrary,
            Message::FillLibrary(Kind::Films, folder()),
            Message::Open(Page::Connections),
            Message::Connect(Part::Program),
            Message::EditConnection(Fill::Text(Blank::Address, words())),
            Message::EditConnection(Fill::Text(Blank::Key, words())),
            Message::TryDraft,
            Message::SaveConnection,
            Message::Connect(Part::Program),
            Message::EditConnection(Fill::Way(Way::Hand)),
            Message::EditConnection(Fill::Text(Blank::Name, words())),
            Message::SaveConnection,
            Message::Close,
            Message::Connect(Part::Target),
            Message::EditConnection(Fill::Text(Blank::Address, words())),
            Message::TryDraft,
            Message::SaveConnection,
            Message::Connect(Part::Key),
            Message::EditConnection(Fill::Text(Blank::Name, words())),
            Message::SaveConnection,
            Message::Close,
            Message::Reconnect(Part::Program, finder()),
            Message::SaveConnection,
            Message::Try(Part::Program, finder()),
            Message::Reconnect(Part::Target, phone()),
            Message::SaveConnection,
            Message::Try(Part::Target, phone()),
            Message::Renew(known.programs[2].id.clone()),
            Message::SaveConnection,
            Message::WriteSource(None),
            Message::EditSource(Typed(Asks::Address, words())),
            Message::EditSource(Typed(Asks::User, words())),
            Message::EditSource(Typed(Asks::Password, words())),
            Message::TrySource,
            Message::SaveSource,
            Message::WriteSource(Some(source)),
            Message::SaveSource,
            Message::SwitchSource(source, false),
            Message::LetWatch(source, Who::Everybody(false)),
            Message::LookThrough(source, true),
            Message::LookThrough(source, false),
            Message::EditLogin(Typed(Asks::Password, words())),
            Message::SaveLogin,
            Message::OpenSource(source, Tab::Sources),
            Message::ShowSeries(true),
            Message::Offers(Asked::default()),
            Message::OpenSource(source, Tab::Catalogue),
            Message::Look(Subject::Offer(title)),
            Message::Catalogue(catalogue::Action::Section(Some("1".into()))),
            Message::Catalogue(catalogue::Action::Only(Some(Only::Taken))),
            Message::Catalogue(catalogue::Action::Newest(true)),
            Message::Catalogue(catalogue::Action::Find(words())),
            Message::Catalogue(catalogue::Action::More),
            Message::Catalogue(catalogue::Action::Tick(title, true)),
            Message::Catalogue(catalogue::Action::Many(Some(false))),
            Message::Catalogue(catalogue::Action::Decide(title, Some(true))),
            Message::OpenSource(source, Tab::Taking),
            Message::Taking(rules::Action::Look(Some(1))),
            Message::Taking(rules::Action::Remove(1)),
            Message::Taking(rules::Action::Show(Takes::Leaves)),
            Message::Taking(rules::Action::Save),
            Message::ToList,
            Message::OpenSource(source, Tab::Viewers),
            Message::Unclear(None, None),
            Message::Unclear(Some(source), Some(title)),
            Message::Open(Page::Sources),
            Message::JoinServer,
            Message::EditSource(Typed(Asks::Invitation, words())),
            Message::EditSource(Typed(Asks::OwnName, words())),
            Message::SaveSource,
            Message::WriteShare(None),
            Message::EditShare(Shares::Library(library, true)),
            Message::EditShare(Shares::Collection(library, true)),
            Message::EditShare(Shares::Find(words())),
            Message::FindToShare,
            Message::MoreToShare,
            Message::EditShare(Shares::Text(Limit::Name, words())),
            Message::EditShare(Shares::Text(Limit::OwnName, words())),
            Message::SaveShare,
            Message::Close,
            Message::OpenShare(share.id, Tab::Shared),
            Message::OpenShare(share.id, Tab::Given),
            Message::WriteShare(Some(share.id)),
            Message::SaveShare,
            Message::InviteAgain(share.id),
            Message::Agree(share.id),
            Message::PauseShare(share.id, true),
            Message::FreeViewer(share.id, "Blue Fox".into()),
            Message::Scan(library, Order::Start),
            Message::ScanAll,
            Message::Person(Some("Ben".into())),
            Message::Title(words()),
            Message::OlderViewings,
            Message::FindWatched(words()),
            Message::Days(7),
            Message::ReviewLibrary(Some(library)),
            Message::ReviewGroup(Group::Doubtful),
            Message::OlderReview,
            Message::Pick(film()),
            Message::ChooseTitle(652_004),
            Message::TypeTitle(words()),
            Message::FindTitle,
            Message::CompareShoko,
            Message::Decide(Verdict::Ignore),
            Message::Also("himmel".into()),
            Message::PickRelated,
            Message::ChangesOf(Some("anna".into())),
            Message::ChangesOn(Area::Accounts),
            Message::OlderChanges,
            Message::OpenBroadcast,
            Message::FindLines(words()),
            Message::LogLevel(Level::Warn),
            Message::LogPart(Some("scan".into())),
            Message::LogFind(words()),
            Message::Follow(true),
            Message::LogBack,
            Message::BringBackup,
            Message::TryAgain(which()),
            Message::Forget(which()),
            Message::Run("backup".into()),
            Message::TryConverters,
            Message::Read(activity::HELP),
            Message::BackUp,
            Message::GoOn,
            Message::SignOut,
        ]);
        for path in [
            log::REPORT.to_owned(),
            backup::BACKUP.replace("{name}", &backup()),
        ] {
            let name = "file".into();
            all.push(Message::Save(Download { path, name }));
        }
        let (name, made) = (|| "It".to_owned(), || "today".to_owned());
        for question in [
            Question::Stop {
                key: sample::key(1),
                person: name(),
                title: name(),
            },
            Question::Restore {
                name: backup(),
                made: made(),
            },
            Question::SignOut {
                id: BEN,
                name: name(),
            },
            Question::RemoveAccount {
                id: BEN,
                name: name(),
            },
            Question::RemoveDevice {
                account: BEN,
                id: CLARA,
                name: name(),
            },
            Question::RemoveLibrary {
                id: library,
                name: name(),
            },
            Question::ResetLibrary {
                id: library,
                name: name(),
            },
            Question::StartFromNothing,
            Question::RemoveBackup {
                name: backup(),
                made: made(),
            },
        ] {
            all.extend([Message::Ask(question), Message::Yes]);
        }
        for part in Part::ALL {
            let question = Question::Disconnect {
                part,
                id: words(),
                name: name(),
            };
            all.extend([Message::Ask(question), Message::Yes]);
        }
        for question in [
            Question::LeaveSource {
                id: source,
                name: name(),
                friend: false,
            },
            Question::EndShare {
                id: share.id,
                name: name(),
                stage: share.stage,
            },
        ] {
            all.extend([Message::Ask(question), Message::Yes]);
        }
        all
    }

    /// Does all that somebody is offered. Returns the addresses that this
    /// asked for.
    fn walk(access: &Access) -> BTreeSet<(&'static str, String)> {
        let mut desk = Desk::new(Place::default(), access.clone());
        let mut asked = BTreeSet::new();
        for message in everything() {
            // An address in the browser opens any page.
            let opens = matches!(message, Message::Open(_));
            if !opens && !desk.may(&message) {
                continue;
            }
            let mut effects = desk.update(message.clone());
            if let Some(Question::Leave(_)) = &desk.question {
                effects = desk.update(Message::Yes);
            }
            for effect in &effects {
                let (method, path) = match effect {
                    Effect::Ask(request) => (request.method, &request.path),
                    Effect::Save(file) => (Get, &file.path),
                    Effect::Bring(path) => (Post, path),
                    Effect::Picture(path) if path.contains("/admin/") => {
                        (Get, path)
                    }
                    // Everybody with an account gets artwork.
                    Effect::Picture(_)
                    | Effect::Copy(_)
                    | Effect::Browse(_)
                    | Effect::Show(_)
                    | Effect::Reveal(_)
                    | Effect::Leave => continue,
                };
                assert!(
                    access.allows(method, path),
                    "{message:?} asks for {path}, but {access:?}"
                );
                let path = path.split('?').next().unwrap_or_default();
                asked.insert((method.name(), path.to_owned()));
            }
            sample::settle(&mut desk, effects);
        }
        asked
    }

    #[test]
    fn nobody_is_offered_what_the_server_refuses() {
        for right in rights::all() {
            walk(&somebody(&[right.name.as_str()]));
        }
        for access in [sample::only_reads(), sample::only_people()] {
            assert!(!walk(&access).is_empty());
        }
        let all = walk(&Access::all());
        assert!(all.len() > 40, "{all:?}");
    }

    #[test]
    fn nothing_that_somebody_typed_is_lost_without_a_question() {
        let fill = |blank| Fill::Text(blank, "words".into());
        let forms = [
            [
                Message::Open(Page::People),
                Message::WriteAccount(Some(BEN)),
                Message::EditAccount(Edit::Name("Benno".into())),
            ],
            [
                Message::Open(Page::Libraries),
                Message::WriteLibrary(None),
                Message::EditLibrary(Change::Name("Anime".into())),
            ],
            [
                Message::Open(Page::Connections),
                Message::Connect(Part::Target),
                Message::EditConnection(fill(Blank::Address)),
            ],
            [
                Message::Open(Page::Sources),
                Message::WriteSource(None),
                Message::EditSource(Typed(Asks::Address, "words".into())),
            ],
            [
                Message::Open(Page::Sources),
                Message::Tab(Tab::Taking),
                Message::Taking(rules::Action::Edit(
                    0,
                    rules::Edit::Adult(true),
                )),
            ],
            [
                Message::Open(Page::Sources),
                Message::WriteShare(None),
                Message::EditShare(Shares::Text(Limit::Name, "words".into())),
            ],
        ];
        for form in forms {
            let mut asks = 0;
            for message in everything() {
                let is_of_the_form = matches!(
                    message,
                    Message::Close
                        | Message::EditAccount(_)
                        | Message::SaveAccount
                        | Message::EditLibrary(_)
                        | Message::SaveLibrary
                        | Message::EditConnection(_)
                        | Message::SaveConnection
                        | Message::EditSource(_)
                        | Message::SaveSource
                        | Message::Taking(_)
                        | Message::EditShare(_)
                        | Message::SaveShare
                );
                if is_of_the_form {
                    continue;
                }
                let mut desk = Desk::new(Place::default(), Access::all());
                for before in form.clone() {
                    let effects = desk.update(before);
                    sample::settle(&mut desk, effects);
                }
                let said = format!("{:?}, then {message:?}", form[1]);
                let (typed, page) = (desk.unsaved(), desk.page());
                assert!(typed.is_some(), "{said}");
                desk.update(message);
                assert_eq!(desk.unsaved(), typed, "{said}");
                if matches!(desk.question, Some(Question::Leave(_))) {
                    asks += 1;
                    desk.update(Message::No);
                    assert_eq!(desk.unsaved(), typed, "{said}");
                    assert_eq!(desk.page(), page, "{said}");
                }
            }
            assert!(asks > 20, "{:?} was asked {asks} times", form[1]);
        }
    }

    /// Somebody who looks after accounts, while they change one.
    fn changing(you: Uuid, access: Access, account: Option<Uuid>) -> Desk {
        let mut people = sample::people();
        for one in &mut people.accounts {
            one.you = one.id == you;
        }
        let mut desk = Desk::new(Place::default(), access);
        desk.console.people = Some(people);
        desk.update(Message::WriteAccount(account));
        desk
    }

    fn right(name: &str, choice: Option<bool>) -> Edit {
        Edit::Right(name.into(), choice)
    }

    const ADMIN: Uuid = Uuid::from_u128(10);
    const VIEWER: Uuid = Uuid::from_u128(11);
    const GUEST: Uuid = Uuid::from_u128(12);

    #[test]
    fn nobody_gives_more_than_they_have() {
        let desk = changing(BEN, sample::only_people(), Some(CLARA));
        for (edit, allowed) in [
            (Edit::Name("Clara".into()), true),
            (Edit::Active(false), true),
            // It would let them sign in as somebody else.
            (Edit::Password("secret words".into()), false),
            (Edit::Everything(true), true),
            (right("users:create", Some(true)), true),
            (right("server:read_logs", Some(true)), false),
            (right("media:stream", Some(false)), true),
            // What was denied comes back with the role.
            (right("sync:create", None), false),
            (Edit::Role(ADMIN, true), false),
            // She may do all that already.
            (Edit::Role(GUEST, true), true),
            (Edit::Role(VIEWER, false), true),
        ] {
            assert_eq!(desk.may_edit(&edit), allowed, "{edit:?}");
        }
    }

    #[test]
    fn nobody_locks_themselves_out() {
        for (you, access) in
            [(ANNA, Access::all()), (BEN, sample::only_people())]
        {
            let desk = changing(you, access, Some(you));
            assert!(desk.may_edit(&Edit::Name("Me".into())));
            assert!(!desk.may_edit(&Edit::Active(false)));
            let role = if you == ANNA { ADMIN } else { VIEWER };
            assert!(!desk.may_edit(&Edit::Role(role, false)));
            let name = String::new();
            let remove = Question::RemoveAccount { id: you, name };
            assert!(!desk.may(&Message::Ask(remove)));
        }
        let desk = changing(BEN, sample::only_people(), Some(BEN));
        assert!(!desk.may_edit(&right("media:stream", Some(false))));
    }

    #[test]
    fn only_administrators_touch_an_administrator() {
        let touches = |id: Uuid| {
            let name = String::new();
            [
                Message::WriteAccount(Some(id)),
                Message::Ask(Question::SignOut {
                    id,
                    name: name.clone(),
                }),
                Message::Ask(Question::RemoveDevice {
                    account: id,
                    id,
                    name,
                }),
            ]
        };
        let ben = changing(BEN, sample::only_people(), None);
        let anna = changing(ANNA, Access::all(), None);
        for message in touches(CLARA) {
            assert!(ben.may(&message) && anna.may(&message), "{message:?}");
        }
        for message in touches(ANNA) {
            assert!(!ben.may(&message), "{message:?}");
            assert!(anna.may(&message), "{message:?}");
        }
    }

    #[test]
    fn whoever_only_adds_accounts_adds_those_of_viewers() {
        let access = || somebody(&["users:create"]);
        let desk = changing(BEN, access(), None);
        let password = Edit::Password("secret words".into());
        assert!(desk.may_edit(&Edit::Name("Dora".into())));
        assert!(desk.may_edit(&password));
        assert!(!desk.may_edit(&Edit::Everything(false)));
        assert!(!desk.may_edit(&Edit::Role(GUEST, true)));
        let desk = changing(BEN, access(), Some(CLARA));
        assert!(!desk.may_edit(&Edit::Name("Clara".into())));
        assert!(!desk.may(&Message::SaveAccount));
    }
}
