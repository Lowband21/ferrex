//! The page with sources and shares: what stands on it, and its forms.

use super::{Desk, Message, Tab};
use crate::{
    ask::{Answer, Method, Request, done, read},
    origins::Origin,
    page::Page,
    shares::{self, Asking, Invited, Share},
    sharing::draft::Draft as Sharing,
    sources::draft::Draft as Source,
};
use std::borrow::Cow;
use uuid::Uuid;

/// What the page says while nobody has connected or shared anything.
pub const FIRST: (&str, &str) = (
    "Only your own files so far",
    "Ferrex needs nothing else. If you like, titles from elsewhere can stand \
     beside them, and friends can play yours.",
);

/// A way to begin with that.
#[derive(Debug, Clone)]
pub struct Start {
    /// Its sign in the Lucide set.
    pub sign: &'static str,
    /// What it is about.
    pub name: &'static str,
    /// What that is.
    pub words: &'static str,
    /// The words on its button.
    pub does: &'static str,
    /// What the button does.
    pub open: Message,
}

/// What the page with sources shows between the list of them and the details.
#[derive(Debug, Clone, Copy)]
pub enum Middle<'a> {
    /// Nobody knows yet what there is, or why not.
    Nothing(Option<&'a str>),
    /// Nobody has connected or shared anything yet.
    First,
    /// Somebody connects a source, or changes one.
    Connects(&'a Source),
    /// One source.
    Source(&'a Origin),
    /// Somebody makes an invitation, or changes one that is on its way.
    Shares(&'a Sharing),
    /// One share.
    Share(&'a Share),
}

impl Desk {
    /// What the page with sources shows beside the list of them.
    pub fn middle(&self) -> Middle<'_> {
        let (sources, sharing) = (&self.console.sources, &self.console.sharing);
        if let Some(draft) = &self.source {
            return Middle::Connects(draft);
        }
        let share = sharing.open();
        // One that somebody uses already is changed where it is. And nobody
        // writes anything to get another copy of an invitation.
        let stays = |draft: &&Sharing| match (draft.id, draft.instead) {
            (Some(id), _) => sharing.share(id).is_some_and(Share::is_agreed),
            (None, instead) => instead.is_some() && draft.sending,
        };
        if let Some(draft) = self.share.as_ref().filter(|one| !stays(one)) {
            return Middle::Shares(draft);
        }
        if let Some(share) = share.filter(|_| self.tab.is_of_a_share()) {
            return Middle::Share(share);
        }
        if let Some(source) = sources.open() {
            return Middle::Source(source);
        }
        match (sources.trouble().or(sharing.trouble()), &sources.all) {
            (Some(why), _) => Middle::Nothing(Some(why)),
            (None, Some(_)) if sharing.all.is_some() => Middle::First,
            _ => Middle::Nothing(None),
        }
    }

    /// The ways to begin, before there is anything.
    pub fn starts(&self) -> Vec<Start> {
        let all = [
            Start {
                sign: "cloud",
                name: "A provider",
                words: "You have an account that comes with an address, a \
                        user name and a password. You choose what comes into \
                        your libraries.",
                does: "Connect it",
                open: Message::WriteSource(None),
            },
            Start {
                sign: "users",
                name: "A friend\u{2019}s server",
                words: "Somebody with a Ferrex server of their own has sent \
                        you an invitation. You see only what they share.",
                does: "Use the invitation",
                open: Message::JoinServer,
            },
            Start {
                sign: "arrow-up",
                name: "Your titles for a friend",
                words: "Their server plays your files directly from here. \
                        You choose what, for how many, and until when.",
                does: "Share with a friend",
                open: Message::WriteShare(None),
            },
        ];
        all.into_iter().filter(|one| self.may(&one.open)).collect()
    }

    /// What is in the open share: as somebody writes it, or as it is.
    pub fn written(&self) -> Option<Cow<'_, Sharing>> {
        if let Some(draft) = &self.share {
            return Some(Cow::Borrowed(draft));
        }
        let sharing = &self.console.sharing;
        let (share, used) = sharing.both(sharing.open()?.id)?;
        let draft = Sharing::of(share, used, self.console.clock());
        Some(Cow::Owned(draft))
    }

    /// Whether that page shows the list, where there is no room for both.
    pub fn is_at_list(&self) -> bool {
        let is_one =
            matches!(self.middle(), Middle::Source(_) | Middle::Share(_));
        self.at_list && is_one && self.share.is_none()
    }

    /// The parts of the open source or share, each with how much is in it.
    pub fn parts(&self) -> Vec<(Tab, Option<u32>)> {
        let rules = self.console.sources.open().map_or(0, |one| one.rules);
        let of_a_share = self.tab.is_of_a_share();
        let all = self.console.access.tabs(Page::Sources);
        let all = all.filter(|tab| tab.is_of_a_share() == of_a_share);
        let part =
            |tab| (tab, (tab == Tab::Taking && rules > 0).then_some(rules));
        all.map(part).collect()
    }

    /// Keeps what is open on the page with sources in line with what there
    /// is, and asks what somebody can see now.
    pub(super) fn settle(&mut self) -> Vec<Request> {
        if self.page() != Page::Sources {
            return Vec::new();
        }
        let sources = &self.console.sources;
        let sharing = &self.console.sharing;
        let is_known = sources.all.is_some() || sources.trouble.is_some();
        let has_share = sharing.open().is_some();
        let (source, share) = (sources.open(), sharing.all.is_some());
        let tab = match self.tab.is_of_a_source() {
            true if is_known && source.is_none() && has_share => Tab::Shared,
            false if share && !has_share && source.is_some() => Tab::Sources,
            _ => self.tab,
        };
        // Somebody who refuses the login gets asked for another one.
        let refuses =
            source.filter(|one| tab.is_of_a_source() && one.refuses_login());
        let is_about = |login: &Source| {
            login.sending || login.id == refuses.map(|one| one.id)
        };
        if !self.login.as_ref().is_some_and(is_about) {
            self.login = refuses.and_then(Source::again);
            if self.login.is_some() {
                // Nobody has asked to see the password for this one.
                self.revealed = None;
            }
        }
        let mut requests = Vec::new();
        if tab != self.tab {
            self.tab = tab;
            requests.extend(self.look_back());
        }
        requests.extend(self.look_at_share());
        requests
    }

    /// Asks what the other side sees of a share, if somebody can see that.
    pub(super) fn look_at_share(&mut self) -> Option<Request> {
        let (share, plan) = match &self.share {
            Some(draft) => (draft.id, draft.plan()),
            None if self.tab == Tab::Given => {
                let open = self.console.sharing.open()?.id;
                (Some(open), self.console.sharing.plan()?)
            }
            None => return None,
        };
        self.console.sharing.look(share, plan)
    }

    /// Whether it is about this source, or about a new one.
    pub(super) fn writes_source(&self, id: Option<Uuid>) -> bool {
        let open = self.source.as_ref().filter(|one| !one.sending);
        open.is_some_and(|one| one.id == id)
    }

    /// Whether somebody looks into this source, and writes no form.
    pub(super) fn is_in_source(&self, id: Uuid) -> bool {
        let open = self.console.sources.open().map(|one| one.id);
        self.page() == Page::Sources
            && self.tab.is_of_a_source()
            && !self.is_writing()
            && open == Some(id)
    }

    /// The same for a share.
    pub(super) fn writes_share(&self, id: Option<Uuid>) -> bool {
        let open = self.share.as_ref().filter(|one| !one.sending);
        open.is_some_and(|one| one.id == id)
    }

    /// The same for a share, whose parts can be changed where they are.
    pub(super) fn is_in_share(&self, id: Uuid) -> bool {
        let open = self.console.sharing.open().map(|one| one.id);
        let writes = self.share.as_ref().is_some_and(|one| one.id != Some(id));
        self.page() == Page::Sources
            && self.tab.is_of_a_share()
            && self.source.is_none()
            && !writes
            && open == Some(id)
    }

    pub(super) fn open_source(&mut self, id: Uuid, tab: Tab) -> Vec<Request> {
        if !self.is_in_source(id) {
            self.drop_drafts();
        }
        self.console.sources.choose(id);
        self.turn_to(Page::Sources, tab)
    }

    /// The form takes the place of the source that was open.
    pub(super) fn write_source(&mut self, id: Option<Uuid>) -> Vec<Request> {
        let requests = match id {
            Some(id) => self.open_source(id, Tab::Sources),
            None => {
                self.drop_drafts();
                self.turn_to(Page::Sources, Tab::Sources)
            }
        };
        self.revealed = None;
        let known = |id| self.console.sources.source(id);
        self.source = match id {
            None => Some(Source::default()),
            Some(id) => known(id).and_then(Source::of),
        };
        requests
    }

    /// Somebody says what kind of source the new one is.
    pub(super) fn turn_source(&mut self, joins: bool) -> Vec<Request> {
        let own_name = self.own_name().to_owned();
        if let Some(draft) = &mut self.source {
            draft.turn(joins, &own_name);
        }
        Vec::new()
    }

    /// What this server is called, for whoever has no name for it yet: what
    /// other friends know it as, or its address if that is more than digits.
    pub(super) fn own_name(&self) -> &str {
        let shares = self.console.sharing.all.iter().flatten();
        let mut names = shares.map(|one| one.own_name.as_str());
        if let Some(name) = names.find(|name| !name.is_empty()) {
            return name;
        }
        let name = self.place.server.as_str();
        let is_name = name.chars().any(char::is_alphabetic);
        if is_name && !name.starts_with('[') {
            name
        } else {
            ""
        }
    }

    /// Sends the form about a source, to save it or only to try it.
    pub(super) fn send_source(
        &mut self,
        how: fn(&mut Source, u64) -> Option<Request>,
    ) -> Vec<Request> {
        let Some(draft) = &mut self.source else {
            return Vec::new();
        };
        self.forms += 1;
        how(draft, self.forms).into_iter().collect()
    }

    /// What came of a source that was sent to the server.
    pub(super) fn source_saved(
        &mut self,
        number: u64,
        answer: Answer,
    ) -> Vec<Request> {
        let draft = self.source.take_if(|one| one.expects(number));
        let login = self.login.take_if(|one| one.expects(number));
        let is_login = login.is_some();
        let all = match (read::<Vec<Origin>>(answer), draft.or(login)) {
            (Ok(all), None) => all,
            (Ok(all), Some(draft)) => {
                let new = self.console.sources.newest(&all);
                let id = draft.id.or(new);
                let one = all.iter().find(|one| Some(one.id) == id);
                let name = one.map_or("It", |one| one.name.as_str());
                let said = match draft.id {
                    _ if is_login => format!("{name} works again"),
                    None => format!("{name} is connected"),
                    Some(_) => format!("{name} is saved"),
                };
                self.console.tell(said, false);
                self.revealed = None;
                // It says what happens there now.
                if let Some(id) = id {
                    self.console.sources.choose(id);
                }
                all
            }
            (Err(trouble), Some(mut draft)) => {
                draft.refused(trouble);
                match is_login {
                    true => self.login = Some(draft),
                    false => self.source = Some(draft),
                }
                return Vec::new();
            }
            // Whoever left meanwhile still hears that it did not work.
            (Err(trouble), None) => {
                self.console.tell(format!("{}.", trouble.message), true);
                return Vec::new();
            }
        };
        self.console.sources.hear_all(all)
    }

    /// What came of an invitation that was used. The source is there, and
    /// says which digits to compare.
    pub(super) fn joined(
        &mut self,
        number: u64,
        answer: Answer,
    ) -> Vec<Request> {
        let draft = self.source.as_mut();
        let draft = draft.filter(|one| one.expects(number));
        match (read::<Asking>(answer), draft) {
            (Ok(Asking { origin, code }), draft) => {
                if draft.is_some() {
                    self.source = None;
                    self.console.sources.choose(origin);
                }
                // Whoever has agreed before does not have to do it again.
                let said = match code.is_empty() {
                    true => "The connection is renewed",
                    false => "The other owner has to agree now",
                };
                self.console.tell(said.into(), false);
                self.console.open(self.console.page())
            }
            (Err(trouble), Some(draft)) => {
                draft.refused(trouble);
                Vec::new()
            }
            (Err(trouble), None) => {
                self.console.tell(format!("{}.", trouble.message), true);
                Vec::new()
            }
        }
    }

    pub(super) fn open_share(&mut self, id: Uuid, tab: Tab) -> Vec<Request> {
        if !self.is_in_share(id) {
            self.drop_drafts();
        }
        self.console.sharing.choose(id);
        self.turn_to(Page::Sources, tab)
    }

    /// The form takes the place of the share that was open.
    pub(super) fn write_share(&mut self, draft: Sharing) -> Vec<Request> {
        self.drop_drafts();
        let mut requests = self.turn_to(Page::Sources, Tab::Shared);
        requests.extend(self.console.sharing.ask_choices());
        self.share = Some(draft);
        requests
    }

    /// Somebody wants to change what is in a share, or what it allows.
    pub(super) fn change_share(&mut self, id: Uuid) -> Vec<Request> {
        let clock = *self.console.clock();
        self.console.sharing.choose(id);
        let known = self.console.sharing.both(id);
        let Some((share, used)) = known else {
            return Vec::new();
        };
        let draft = Sharing::of(share, used, &clock);
        // One that somebody uses already shows that in a part of its own.
        if !share.is_agreed() {
            return self.write_share(draft);
        }
        let requests = match self.is_in_share(id) && self.tab == Tab::Given {
            true => Vec::new(),
            false => self.open_share(id, Tab::Given),
        };
        self.share = Some(draft);
        requests
    }

    /// Somebody wants another invitation. If nobody has used the last one,
    /// it gets made at once and takes its place.
    pub(super) fn invite_again(&mut self, id: Uuid) -> Vec<Request> {
        let clock = *self.console.clock();
        let known = self.console.sharing.both(id);
        let Some((share, used)) = known else {
            return Vec::new();
        };
        let (draft, is_over) =
            (Sharing::again(share, used, &clock), share.is_over());
        if is_over {
            return self.write_share(draft);
        }
        self.forms += 1;
        let draft = self.share.insert(draft);
        draft.save(self.forms, &clock).into_iter().collect()
    }

    /// What came of a share that was sent to the server.
    pub(super) fn share_saved(
        &mut self,
        number: u64,
        answer: Answer,
    ) -> Vec<Request> {
        let draft = self.share.take_if(|one| one.expects(number));
        let is_open = draft.is_some();
        let left = || self.left.take_if(|one| one.expects(number));
        let Some(mut draft) = draft.or_else(left) else {
            // Whoever left meanwhile still hears that it did not work.
            if let Err(trouble) = done(answer) {
                self.console.tell(format!("{}.", trouble.message), true);
            }
            return Vec::new();
        };
        let result = match draft.id {
            Some(_) => done(answer).map(|()| None),
            None => read::<Invited>(answer).map(Some),
        };
        let mut requests = Vec::new();
        match result {
            Ok(Some(Invited { share, link })) => {
                if !is_open {
                    let name = &share.name;
                    let said = format!(
                        "The invitation for {name} waits under Sources"
                    );
                    self.console.tell(said, false);
                }
                self.console.sharing.invited(share, link, is_open);
                // The one before would only be in the way.
                if let Some(old) = draft.instead {
                    let path = shares::SHARE.replace("{id}", &old.to_string());
                    let (about, nothing) = (format!("end {old}"), None::<&()>);
                    requests.extend(self.console.act(
                        about,
                        Method::Delete,
                        path,
                        nothing,
                        None,
                    ));
                }
            }
            Ok(None) => {
                let clock = *self.console.clock();
                self.console.sharing.saved(&draft, &clock);
                self.console.tell("Saved".into(), false);
            }
            Err(trouble) if !is_open => {
                self.console.tell(format!("{}.", trouble.message), true);
                return Vec::new();
            }
            Err(trouble) => {
                draft.refused(trouble);
                self.share = Some(draft);
                return Vec::new();
            }
        }
        // The list should have it at once, and the page what is in it.
        requests.extend(self.console.open(self.console.page()));
        requests.extend(self.look_back());
        requests
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ask::{Ask, Trouble},
        desk::{
            Effect, Subject,
            tests::{asked, desk, ok, only},
        },
        health::Remedy,
        origins,
        question::Question,
        sample,
        shares::Stage,
        sharing::draft as sharing,
        sources::{draft, rules::Action, rules::Edit},
    };

    /// A desk that knows the household, and everything that it asks once
    /// somebody does this.
    fn after(message: Message) -> Desk {
        let mut desk = desk();
        for news in sample::news() {
            desk.update(news);
        }
        goes_on(&mut desk, message);
        desk
    }

    fn goes_on(desk: &mut Desk, message: Message) {
        let effects = desk.update(message);
        sample::settle(desk, effects);
    }

    fn source(desk: &Desk) -> &Origin {
        match desk.middle() {
            Middle::Source(one) => one,
            other => panic!("{other:?}"),
        }
    }

    fn share(desk: &Desk) -> &Share {
        match desk.middle() {
            Middle::Share(one) => one,
            other => panic!("{other:?}"),
        }
    }

    fn typed(desk: &mut Desk, texts: &[(draft::Blank, &str)]) {
        for (blank, text) in texts {
            let edit = draft::Edit(*blank, (*text).into());
            desk.update(Message::EditSource(edit));
        }
    }

    #[test]
    fn a_source_is_open_once_it_is_connected() {
        let mut desk = after(Message::Open(Page::Sources));
        let mut all = sample::origins();
        let new = all.remove(1);
        desk.update(Message::Answered(Ask::Sources, ok(&all)));
        desk.update(Message::WriteSource(None));
        assert!(matches!(desk.middle(), Middle::Connects(_)));
        // What it says may lie below what somebody sees.
        let says = [Effect::Reveal(draft::ANSWER)];
        assert_eq!(desk.update(Message::TrySource), says, "all is missing");
        typed(
            &mut desk,
            &[
                (draft::Blank::Address, "films.example.org"),
                (draft::Blank::User, "anna"),
                (draft::Blank::Password, "open sesame"),
            ],
        );
        let trial = only(desk.update(Message::TrySource));
        assert_eq!(trial.path, origins::TRY);
        let why = r#"{"error":{"message":"It does not answer."}}"#;
        let refused = Ok((422, why.to_owned()));
        let effects = desk.update(Message::Answered(trial.ask, refused));
        assert_eq!(effects, says);
        let wrong = desk.source.as_ref().unwrap().wrong.clone();
        assert_eq!(wrong.unwrap().1, "It does not answer");

        let save = only(desk.update(Message::SaveSource));
        all.insert(1, new.clone());
        goes_on(&mut desk, Message::Answered(save.ask, ok(&all)));
        assert_eq!(desk.source, None);
        assert_eq!(source(&desk).id, new.id);
        let notice = &desk.console.notices().last().unwrap().text;
        assert_eq!(notice, "Film shelf is connected");
        assert!(!format!("{desk:?}").contains("open sesame"));
        // The first thing to do is to say what should come in.
        let sources = &desk.console.sources;
        assert!(sources.is_fresh(&new));
        assert_eq!(sources.first().title, "Nothing is chosen yet");
        assert!(sources.form().is_some_and(|form| form.place == 0));

        let end = Question::LeaveSource {
            id: new.id,
            name: new.name,
            friend: false,
        };
        desk.update(Message::Ask(end));
        let end = only(desk.update(Message::Yes));
        assert_eq!(end.method, Method::Delete);
        let path = origins::ORIGIN.replace("{id}", &new.id.to_string());
        assert_eq!(end.path, path);
    }

    #[test]
    fn a_password_that_somebody_looks_at_is_hidden_in_the_next_form() {
        let old = sample::origins()[2].id;
        let mut desk = after(Message::OpenSource(old, Tab::Sources));
        assert!(desk.login.is_some(), "its page asks for another password");
        let field = draft::Blank::Password.id();
        let look = |desk: &mut Desk| {
            desk.update(Message::WriteSource(Some(old)));
            typed(desk, &[(draft::Blank::Password, "open sesame")]);
            desk.update(Message::Reveal(field.to_owned()));
            assert_eq!(desk.revealed.as_deref(), Some(field));
        };
        look(&mut desk);
        desk.update(Message::Close);
        assert_eq!((desk.login.is_some(), &desk.revealed), (true, &None));

        look(&mut desk);
        let save = only(desk.update(Message::SaveSource));
        let all = ok(&sample::origins());
        desk.update(Message::Answered(save.ask, all));
        assert_eq!((desk.login.is_some(), &desk.revealed), (true, &None));
    }

    #[test]
    fn an_invitation_connects_a_server_or_renews_its_connection() {
        let new = sample::asking();
        let known = Asking {
            code: String::new(),
            ..new.clone()
        };
        for (asking, said) in [
            (new, "The other owner has to agree now"),
            (known, "The connection is renewed"),
        ] {
            let mut desk = after(Message::Open(Page::Sources));
            desk.update(Message::JoinServer);
            let Middle::Connects(draft) = desk.middle() else {
                panic!()
            };
            assert!(draft.joins());
            typed(
                &mut desk,
                &[
                    (draft::Blank::Invitation, "ferrex://share/v1/c2VjcmV0"),
                    (draft::Blank::OwnName, "Attic"),
                ],
            );
            let join = only(desk.update(Message::SaveSource));
            assert_eq!(join.path, shares::ACCEPT);
            desk.update(Message::Answered(join.ask, ok(&asking)));
            assert_eq!(source(&desk).id, asking.origin);
            assert_eq!(desk.console.notices().last().unwrap().text, said);
        }
    }

    #[test]
    fn an_older_server_says_that_it_knows_no_sources() {
        let mut desk = desk();
        desk.update(Message::Open(Page::Sources));
        assert!(matches!(desk.middle(), Middle::Nothing(None)));
        let lost = Err(Trouble::unreachable());
        desk.update(Message::Answered(Ask::Sources, lost));
        assert!(matches!(desk.middle(), Middle::Nothing(None)), "it starts");
        let unknown = Ok((404, String::new()));
        desk.update(Message::Answered(Ask::Sources, unknown));
        let Middle::Nothing(why) = desk.middle() else {
            panic!()
        };
        assert_eq!(why, Some("This server cannot do that yet"));
        let none: [Origin; 0] = [];
        desk.update(Message::Answered(Ask::Sources, ok(&none)));
        assert!(matches!(desk.middle(), Middle::Nothing(None)));
        let none: [Share; 0] = [];
        desk.update(Message::Answered(Ask::Shares, ok(&none)));
        assert!(matches!(desk.middle(), Middle::First));
        let all = ok(&sample::shares());
        desk.update(Message::Answered(Ask::Shares, all));
        assert_eq!(share(&desk).id, sample::shares()[0].id);
        assert_eq!(desk.tab, Tab::Shared);
    }

    #[test]
    fn the_overview_leads_to_a_source_or_to_a_share() {
        let lead =
            |one, share| Message::Remedy(Remedy::OpenSources { one, share });
        let refused = sample::origins()[2].id;
        let mut desk = after(lead(Some(refused), false));
        assert_eq!((desk.page(), desk.tab), (Page::Sources, Tab::Sources));
        assert_eq!(source(&desk).id, refused);
        assert!(!desk.is_at_list(), "somebody came for this one");
        // It asks for the new password there.
        assert!(desk.login.as_ref().is_some_and(|one| !one.can_try()));
        let asks = sample::shares()[1].id;
        let effects = desk.update(lead(Some(asks), true));
        assert_eq!((share(&desk).id, desk.tab), (asks, Tab::Shared));
        assert_eq!(desk.login, None);
        let used = shares::USE.replace("{id}", &asks.to_string());
        let asked = asked(&effects);
        assert!(asked.iter().any(|path| path.starts_with(&used)));
        desk.update(Message::Open(Page::Sources));
        assert!(desk.is_at_list(), "where there is no room for both");
        desk.update(Message::OpenShare(asks, Tab::Shared));
        assert!(!desk.is_at_list());
        desk.update(Message::ToList);
        assert!(desk.is_at_list());
    }

    #[test]
    fn rules_that_nobody_has_applied_stay_with_their_source() {
        let mut desk = after(Message::Open(Page::Sources));
        let [north, _, old, _] = [0, 1, 2, 3].map(|at| {
            let all = sample::origins();
            all[at].id
        });
        goes_on(&mut desk, Message::OpenSource(north, Tab::Taking));
        let height = Edit::Height(Some(1_080));
        goes_on(&mut desk, Message::Taking(Action::Edit(0, height)));
        let bar = desk.console.sources.bar().unwrap();
        assert_eq!(bar.title, "1 change not applied yet");
        assert!(bar.can_save, "{bar:?}");
        // The other parts of the same source are only one step away.
        goes_on(&mut desk, Message::OpenSource(north, Tab::Catalogue));
        goes_on(&mut desk, Message::Tab(Tab::Taking));
        assert_eq!(desk.question, None);
        assert_eq!(desk.console.sources.bar(), Some(bar.clone()));
        // So are its titles, and the form of its connection.
        goes_on(&mut desk, Message::OpenSource(north, Tab::Catalogue));
        let title = desk.console.sources.catalogue.offers()[0].id;
        goes_on(&mut desk, Message::Look(Subject::Offer(title)));
        assert_eq!(desk.question, None);
        assert_eq!(desk.console.sources.looked().unwrap().id, title);
        goes_on(&mut desk, Message::WriteSource(Some(north)));
        let form = desk.source.as_ref().unwrap();
        assert!(!form.can_save(), "{}", form.note());
        assert_eq!(desk.update(Message::SaveSource), []);
        goes_on(&mut desk, Message::Close);
        assert_eq!(source(&desk).id, north);
        goes_on(&mut desk, Message::Tab(Tab::Taking));
        assert_eq!(desk.console.sources.bar(), Some(bar));
        desk.update(Message::OpenSource(old, Tab::Sources));
        let Some(Question::Leave(_)) = &desk.question else {
            panic!("it would be lost")
        };
        assert_eq!(source(&desk).id, north);
        goes_on(&mut desk, Message::Yes);
        assert_eq!(source(&desk).id, old);
        assert_eq!(desk.console.sources.bar(), None);
    }

    #[test]
    fn what_a_friend_gets_is_changed_where_it_is() {
        let friend = sample::shares()[0].id;
        let mut desk = after(Message::OpenShare(friend, Tab::Given));
        let names: Vec<_> = desk.parts().iter().map(|(tab, _)| *tab).collect();
        assert_eq!(names, [Tab::Shared, Tab::Given]);
        assert_eq!(desk.console.sharing.sees(), Some((1_204, 87)));
        let children = sample::choices()[2].library;
        let edit = sharing::Edit::Library(children, true);
        goes_on(&mut desk, Message::EditShare(edit));
        assert_eq!(share(&desk).id, friend, "it stays where it is");
        assert_eq!(desk.console.sharing.sees(), Some((1_522, 87)));
        let draft = desk.share.as_ref().unwrap();
        assert!(desk.console.sharing.bar(draft).can_save);
        let save = only(desk.update(Message::SaveShare));
        let path = shares::SHARE.replace("{id}", &friend.to_string());
        assert_eq!((save.method, save.path), (Method::Put, path));
        // Whoever goes on at once goes on from what they have just saved.
        let then = desk.update(Message::Answered(save.ask, ok(&())));
        assert_eq!(desk.share, None);
        let other = sample::choices()[3].library;
        let edit = sharing::Edit::Library(other, true);
        let look = desk.update(Message::EditShare(edit));
        let save = only(desk.update(Message::SaveShare));
        let body = save.body.as_deref().unwrap();
        let wanted: shares::WantedShare = serde_json::from_str(body).unwrap();
        let has = |id| wanted.content.libraries.contains(&id);
        assert!(has(children) && has(other), "{wanted:?}");
        sample::settle(&mut desk, then.into_iter().chain(look).collect());
        goes_on(&mut desk, Message::Answered(save.ask, ok(&())));
        assert_eq!(desk.share, None);

        // One that nobody uses yet is a form again.
        let invited = sample::shares().remove(2);
        assert_eq!(invited.stage, Stage::Invited);
        goes_on(&mut desk, Message::OpenShare(invited.id, Tab::Shared));
        goes_on(&mut desk, Message::WriteShare(Some(invited.id)));
        assert!(matches!(desk.middle(), Middle::Shares(_)));
        assert_eq!(desk.console.sharing.sees(), Some((1_211, 87)));
    }

    #[test]
    fn a_new_invitation_is_there_until_somebody_has_copied_it() {
        let mut desk = after(Message::Open(Page::Sources));
        goes_on(&mut desk, Message::WriteShare(None));
        assert!(matches!(desk.middle(), Middle::Shares(_)));
        let own_name = desk.share.as_ref().unwrap();
        let own_name = own_name.text(sharing::Blank::OwnName);
        assert_eq!(own_name, "Attic", "as the others know it");
        let films = sample::choices()[0].library;
        for edit in [
            sharing::Edit::Text(sharing::Blank::Name, "Dana".into()),
            sharing::Edit::Library(films, true),
        ] {
            goes_on(&mut desk, Message::EditShare(edit));
        }
        assert_eq!(desk.console.sharing.sees(), Some((1_204, 0)));
        goes_on(&mut desk, Message::SaveShare);
        let new = sample::invited();
        assert_eq!(share(&desk).id, new.share.id);
        let link = desk.console.sharing.link(new.share.id);
        assert_eq!(link, Some(new.link.as_str()));
        desk.update(Message::SignOut);
        assert!(matches!(desk.question, Some(Question::Leave(_))));
        desk.update(Message::No);
        desk.update(Message::Copy(new.link));
        desk.update(Message::SignOut);
        assert_eq!(desk.question, None);
    }

    #[test]
    fn an_invitation_waits_for_whoever_left_while_it_was_made() {
        let mut desk = after(Message::Open(Page::Sources));
        goes_on(&mut desk, Message::WriteShare(None));
        let films = sample::choices()[0].library;
        for edit in [
            sharing::Edit::Text(sharing::Blank::Name, "Dana".into()),
            sharing::Edit::Library(films, true),
        ] {
            goes_on(&mut desk, Message::EditShare(edit));
        }
        let save = only(desk.update(Message::SaveShare));
        desk.update(Message::Open(Page::Libraries));
        assert!(matches!(desk.question, Some(Question::Leave(_))));
        goes_on(&mut desk, Message::Yes);
        let new = sample::invited();
        goes_on(&mut desk, Message::Answered(save.ask, ok(&new)));
        assert_eq!(desk.page(), Page::Libraries);
        let said = &desk.console.notices().last().unwrap().text;
        assert_eq!(said, "The invitation for Dana waits under Sources");
        let link = desk.console.sharing.link(new.share.id);
        assert_eq!(link, Some(new.link.as_str()));
    }
}
