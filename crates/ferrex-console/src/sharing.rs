//! What the console makes of shares: what the servers of friends may use
//! here. What the server tells about them is in [`crate::shares`].

pub mod draft;
pub mod shown;

use crate::{
    ask::{Ask, Method, Request, Trouble},
    clock::Clock,
    libraries::{self, Libraries},
    origins,
    page::Tab,
    shares::{
        CHOICES, COLLECTIONS, Choice, Collection, Content, PREVIEW, Plan, Seen,
        Share, Stage, Title, USE, Use,
    },
    sources::rules::Bar,
};
use draft::{Draft, Give, Ground, Shelf};
use std::collections::BTreeMap;
use uuid::Uuid;

/// What is there is asked for again after that, in milliseconds: soon if it
/// is known to be another one by now, and else later.
const SOON: i64 = 5_000;
const LATER: i64 = 60_000;
/// So many titles come at once. If there are fewer, that was the end.
const PAGE: usize = 120;

/// What a request about shares is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    /// To make a share, or to change one.
    Form,
    /// What is in this one, and what was watched.
    Use(Uuid),
    /// Titles that could be in one.
    Titles,
    /// Libraries that could be in one.
    Choices,
    /// Collections that could be in one.
    Collections,
    /// What the other side sees of it.
    Seen,
}

/// An invitation that was made here. Nobody can see it again once they have
/// signed out.
#[derive(Clone)]
struct Link {
    text: String,
    is_copied: bool,
}

/// An invitation is as good as a key.
impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link").finish_non_exhaustive()
    }
}

/// What the other side sees of a share, as far as somebody has asked.
#[derive(Debug, Default)]
struct Glimpse {
    /// The share that it is about unless that is a new one, what is in it,
    /// and whether these are series.
    of: Option<(Option<Uuid>, Plan, bool)>,
    seen: Option<Seen>,
    more: bool,
    /// The question that has no answer yet, and whether it is about the
    /// first titles.
    waits: Option<(u64, bool)>,
    /// An older server does not tell.
    is_untold: bool,
}

/// Every share, and what is in the one that somebody looks at.
#[derive(Debug, Default)]
pub struct SharingDesk {
    /// All of them, once the server has told.
    pub all: Option<Vec<Share>>,
    /// Why it has not. An older one shares nothing.
    trouble: Option<String>,
    /// The one that somebody chose to look into.
    chosen: Option<Uuid>,
    /// The open part of the page, if it is about that one.
    part: Option<Tab>,
    used: Option<(Uuid, Use)>,
    /// What time it is, as of a moment ago.
    clock: Clock,
    /// When somebody last asked what is in it, and whether that is another
    /// by now.
    asked_at: i64,
    is_old: bool,
    /// The libraries to choose from, and whether the server has told them
    /// itself. An older one does not.
    shelves: Vec<Shelf>,
    is_told: bool,
    collections: Vec<Collection>,
    /// Whether somebody sees the series that are in it, and not the films.
    pub series: bool,
    glimpse: Glimpse,
    /// Counts the questions, to tell a late answer from one that matters, and
    /// how many there were when somebody last heard or changed what is in it.
    asked: u64,
    since: u64,
    links: BTreeMap<Uuid, Link>,
}

impl SharingDesk {
    fn get(&mut self, about: About, path: String) -> Request {
        self.asked += 1;
        Request {
            ask: Ask::Share(self.asked, about),
            method: Method::Get,
            path,
            body: None,
        }
    }

    /// Why nobody can see any of them.
    pub fn trouble(&self) -> Option<&str> {
        self.trouble.as_deref().filter(|_| self.all.is_none())
    }

    /// The share with this id.
    pub fn share(&self, id: Uuid) -> Option<&Share> {
        self.all.iter().flatten().find(|one| one.id == id)
    }

    /// The one that somebody looks into. Until they choose, it is the first.
    pub fn open(&self) -> Option<&Share> {
        let chosen = self.chosen.and_then(|id| self.share(id));
        chosen.or_else(|| self.all.iter().flatten().next())
    }

    /// What is in a share and what was watched, once somebody knows it.
    pub fn used(&self, id: Uuid) -> Option<&Use> {
        let used = self.used.as_ref().filter(|(of, _)| *of == id);
        used.map(|(_, used)| used)
    }

    /// A share together with what is in it, once both are known.
    pub(crate) fn both(&self, id: Uuid) -> Option<(&Share, &Use)> {
        Some((self.share(id)?, self.used(id)?))
    }

    /// The invitation to this one, as long as somebody can still use it and
    /// this console has made it.
    pub fn link(&self, id: Uuid) -> Option<&str> {
        self.links.get(&id).map(|link| link.text.as_str())
    }

    /// Whether there is an invitation that nobody has copied yet.
    pub(crate) fn has_new_link(&self) -> bool {
        self.links.values().any(|link| !link.is_copied)
    }

    /// Somebody has put a text on the clipboard.
    pub(crate) fn copied(&mut self, text: &str) {
        for link in self.links.values_mut() {
            link.is_copied |= link.text == text;
        }
    }

    /// There is a new one, and this is its invitation. `opens` unless somebody
    /// looks at something else by now.
    pub(crate) fn invited(&mut self, share: Share, link: String, opens: bool) {
        let link = Link {
            text: link,
            is_copied: false,
        };
        self.links.insert(share.id, link);
        if opens {
            self.chosen = Some(share.id);
        }
        // The list should have it at once.
        let all = self.all.get_or_insert_default();
        if !all.iter().any(|one| one.id == share.id) {
            all.push(share);
        }
    }

    fn ground(&self) -> Ground<'_> {
        Ground {
            shelves: &self.shelves,
            collections: &self.collections,
        }
    }

    /// The libraries that somebody can share.
    pub fn to_give(&self, draft: &Draft) -> Vec<Give<Uuid>> {
        draft.libraries(self.ground())
    }

    /// The collections that they can.
    pub fn to_collect(&self, draft: &Draft) -> Vec<Give<Uuid>> {
        draft.collections(self.ground())
    }

    /// Single titles that they have decided about.
    pub fn singles(&self, draft: &Draft) -> Vec<Give<Title>> {
        draft.singles(self.ground())
    }

    /// Others that they have searched for.
    pub fn found(&self, draft: &Draft) -> Option<Vec<Give<Title>>> {
        draft.found(self.ground())
    }

    /// What comes of all that, in a few words and in more.
    pub fn sum(&self, draft: &Draft) -> Option<(String, String)> {
        Some(draft.sum(self.glimpse.seen.as_ref()?))
    }

    /// What the bar below it says.
    pub fn bar(&self, draft: &Draft) -> Bar {
        draft.bar(self.glimpse.seen.as_ref())
    }

    /// How many films and how many series the other side sees, as far as
    /// somebody has asked.
    pub fn sees(&self) -> Option<(i64, i64)> {
        let seen = self.glimpse.seen.as_ref()?;
        Some((seen.films, seen.series))
    }

    /// Some of those titles, the best known first.
    pub fn titles(&self) -> &[origins::Title] {
        let seen = self.glimpse.seen.as_ref();
        seen.map_or(&[], |seen| &seen.titles)
    }

    /// Whether there are more to ask for.
    pub fn has_more(&self) -> bool {
        self.glimpse.more
    }

    /// Whether the server tells what the other side sees.
    pub fn is_told(&self) -> bool {
        !self.glimpse.is_untold
    }

    /// Asks what the other side sees of a share, or of a new one, if it is
    /// like this. What was there before stays until the answer comes.
    pub(crate) fn look(
        &mut self,
        share: Option<Uuid>,
        plan: Plan,
    ) -> Option<Request> {
        let glimpse = &mut self.glimpse;
        let was = glimpse.of.as_ref();
        if was.is_none_or(|(of, ..)| *of != share) {
            // That was about somebody else, and so is what is on its way.
            (glimpse.seen, glimpse.more) = (None, false);
        }
        if glimpse.is_untold || glimpse.waits.is_some() {
            return None;
        }
        let was = glimpse.of.replace((share, plan, self.series));
        if was == glimpse.of {
            return None;
        }
        self.ask_seen(0)
    }

    /// Asks for more of them.
    pub(crate) fn more(&mut self) -> Option<Request> {
        let can = self.glimpse.more && self.glimpse.waits.is_none();
        let from = self.titles().len();
        if can { self.ask_seen(from) } else { None }
    }

    fn ask_seen(&mut self, from: usize) -> Option<Request> {
        let (_, plan, series) = self.glimpse.of.as_ref()?;
        let body = serde_json::to_string(plan).ok();
        let path = format!("{PREVIEW}?series={series}&from={from}");
        self.asked += 1;
        self.glimpse.waits = Some((self.asked, from == 0));
        Some(Request {
            ask: Ask::Share(self.asked, About::Seen),
            method: Method::Post,
            path,
            body,
        })
    }

    pub(crate) fn hear_seen(
        &mut self,
        number: u64,
        seen: Result<Seen, Trouble>,
    ) {
        let glimpse = &mut self.glimpse;
        let asked = glimpse.waits.filter(|(asked, _)| *asked == number);
        let Some((_, is_first)) = asked else {
            return;
        };
        glimpse.waits = None;
        match (seen, &mut glimpse.seen) {
            (Ok(seen), known) => {
                glimpse.more = seen.titles.len() >= PAGE;
                match known.as_mut().filter(|_| !is_first) {
                    Some(known) => known.titles.extend(seen.titles),
                    None => *known = Some(seen),
                }
            }
            (Err(trouble), _) => {
                glimpse.is_untold = matches!(trouble.status, Some(404 | 405));
                // It is asked once more as soon as something is another.
                glimpse.more = false;
            }
        }
    }

    /// What decides about the titles of the open one.
    pub(crate) fn plan(&self) -> Option<Plan> {
        let (share, used) = self.both(self.open()?.id)?;
        Some(Plan {
            content: Content {
                libraries: used.content.libraries.clone(),
                collections: used.content.collections.clone(),
                films: used.content.films.clone(),
                series: used.content.series.clone(),
            },
            max_height: share.limits.max_height,
        })
    }

    /// Somebody wants to look into this one.
    pub(crate) fn choose(&mut self, share: Uuid) {
        self.chosen = Some(share);
    }

    /// Another part of the page is open, or the same once more. Returns what
    /// it has to ask.
    pub(crate) fn show(&mut self, tab: Tab) -> Vec<Request> {
        self.part = Some(tab).filter(|tab| tab.is_of_a_share());
        let mut requests = self.ask();
        if self.part == Some(Tab::Given) {
            requests.extend(self.ask_choices());
        }
        requests
    }

    /// Asks what is in the open one and what was watched.
    fn ask(&mut self) -> Vec<Request> {
        self.is_old = false;
        self.asked_at = self.clock.now_ms();
        let Some(id) = self.open().filter(|_| self.part.is_some()) else {
            return Vec::new();
        };
        let id = id.id;
        let ahead = self.clock.ahead_minutes();
        let path = USE.replace("{id}", &id.to_string());
        vec![self.get(About::Use(id), format!("{path}?ahead={ahead}"))]
    }

    /// Asks what somebody can choose from.
    pub(crate) fn ask_choices(&mut self) -> Vec<Request> {
        let collections = self.get(About::Collections, COLLECTIONS.into());
        vec![self.get(About::Choices, CHOICES.into()), collections]
    }

    /// Time went on. Asks for what somebody sees, once that may be another.
    pub(crate) fn news(&mut self, clock: Clock) -> Vec<Request> {
        self.clock = clock;
        let pause = if self.is_old { SOON } else { LATER };
        let is_time = clock.now_ms() >= self.asked_at + pause;
        match is_time && self.part.is_some() {
            true => self.ask(),
            false => Vec::new(),
        }
    }

    pub(crate) fn hear_choices(&mut self, all: Result<Vec<Choice>, Trouble>) {
        // An older server does not know of them, and its libraries do.
        let Ok(all) = all else {
            return;
        };
        let shelf = |one: Choice| Shelf {
            id: one.library,
            name: one.name,
            series: one.series,
            told: Some([one.titles, one.others, one.bytes]),
        };
        self.shelves = all.into_iter().map(shelf).collect();
        self.is_told = true;
    }

    /// The libraries are known, or others than before.
    pub(crate) fn hear_libraries(&mut self, all: &Libraries) {
        if self.is_told {
            return;
        }
        let fit = all.all.iter().filter(|one| !one.recordings);
        let shelf = |one: &libraries::Library| {
            let series = match one.kind {
                libraries::Kind::Films => false,
                libraries::Kind::Series => true,
                _ => return None,
            };
            Some(Shelf {
                id: one.id,
                name: one.name.clone(),
                series,
                told: None,
            })
        };
        self.shelves = fit.filter_map(shelf).collect();
    }

    pub(crate) fn hear_collections(&mut self, all: Vec<Collection>) {
        self.collections = all;
    }

    /// The server told which shares there are. Returns what to ask because
    /// of that.
    pub(crate) fn hear_all(&mut self, all: Vec<Share>) -> Vec<Request> {
        let was = self.open().cloned();
        for share in &all {
            // Nobody needs an invitation that somebody has used.
            if share.stage != Stage::Invited {
                self.links.remove(&share.id);
            }
        }
        self.all = Some(all);
        let (was, open) = (was.as_ref(), self.open());
        if was.map(|one| one.id) != open.map(|one| one.id) {
            return self.ask();
        }
        self.is_old |= was != open;
        Vec::new()
    }

    pub(crate) fn failed(&mut self, trouble: &Trouble) {
        // One that does not answer may only start.
        self.trouble = trouble.status.map(|_| trouble.message.clone());
    }

    /// Somebody has changed one, and this is how it is now.
    pub(crate) fn saved(&mut self, draft: &Draft, clock: &Clock) {
        // What is on its way says how it was before that.
        self.since = self.asked;
        let mut all = self.all.iter_mut().flatten();
        let share = all.find(|one| Some(one.id) == draft.id);
        let used = self.used.as_mut();
        let used = used.filter(|(of, _)| Some(*of) == draft.id);
        if let Some((share, (_, used))) = share.zip(used) {
            draft.put_into(share, used, clock);
        }
    }

    pub(crate) fn hear_use(&mut self, number: u64, id: Uuid, used: Use) {
        let is_open = self.open().is_some_and(|one| one.id == id);
        if !is_open || number <= self.since {
            return;
        }
        self.since = number;
        if self.used(id).map(|used| &used.content) != Some(&used.content) {
            // Somebody else may have changed it.
            self.glimpse.of = None;
        }
        self.used = Some((id, used));
    }

    /// Where the artwork is that somebody sees here.
    pub(crate) fn pictures(
        &self,
        draft: Option<&Draft>,
    ) -> impl Iterator<Item = String> {
        let used = self.used.iter().map(|(_, used)| used);
        let used = used.filter(|_| self.part == Some(Tab::Shared));
        let used = used.flat_map(|used| {
            let now = used.now.iter().filter_map(|one| one.still());
            let most = used.watched.iter().flat_map(|all| &all.titles);
            let most = most.filter_map(|one| one.title.poster.as_ref());
            now.chain(most).cloned().collect::<Vec<_>>()
        });
        let is_given = self.part == Some(Tab::Given) || draft.is_some();
        let seen = self.titles().iter().filter(move |_| is_given);
        let seen = seen.filter_map(|one| one.poster.clone());
        let single = draft.into_iter().flat_map(|draft| {
            let found = self.found(draft).unwrap_or_default();
            self.singles(draft).into_iter().chain(found)
        });
        let single = single.filter_map(|one| one.poster);
        used.into_iter().chain(seen).chain(single)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ask::Trouble, sample};

    fn desk() -> SharingDesk {
        let mut desk = SharingDesk::default();
        desk.news(Clock::new(sample::NOW, 60));
        desk.hear_all(sample::shares());
        desk
    }

    #[test]
    fn what_a_friend_does_is_asked_for_again_once_it_is_another() {
        let mut desk = desk();
        let asked = desk.show(Tab::Shared);
        let friend = sample::shares()[0].id;
        assert!(asked[0].path.ends_with(&format!("{friend}/use?ahead=60")));
        assert_eq!(asked.len(), 1);
        desk.hear_use(1, friend, sample::used());
        let later = |ms| Clock::new(sample::NOW + ms, 60);
        assert_eq!(desk.news(later(SOON)), []);
        let mut all = sample::shares();
        all[0].streams_in_use = 2;
        assert_eq!(desk.hear_all(all), []);
        assert_eq!(desk.news(later(SOON)).len(), 1, "somebody else watches");
        assert_eq!(desk.news(later(SOON + 1)), []);
        assert_eq!(desk.news(later(SOON + LATER)).len(), 1);
        desk.show(Tab::Sources);
        assert_eq!(desk.news(later(3 * LATER)), [], "nobody looks at it");
    }

    #[test]
    fn a_late_answer_is_about_another_one() {
        let mut desk = desk();
        let [first, second] = [0, 1].map(|at| sample::shares()[at].id);
        let number = |asked: Vec<Request>| match asked[0].ask {
            Ask::Share(number, About::Use(_)) => number,
            _ => panic!("{asked:?}"),
        };
        let early = number(desk.show(Tab::Shared));
        desk.choose(second);
        let late = number(desk.show(Tab::Shared));
        desk.hear_use(late, second, sample::used());
        desk.hear_use(early, first, sample::used());
        assert!(desk.used(second).is_some(), "somebody still looks at it");
        // And what was asked earlier says how it was earlier.
        let empty = Use::default();
        desk.hear_use(late, second, empty);
        assert_eq!(desk.used(second), Some(&sample::used()));
    }

    #[test]
    fn what_a_friend_sees_follows_what_somebody_chooses() {
        let mut desk = desk();
        let friend = sample::shares()[0].id;
        desk.hear_use(1, friend, sample::used());
        let plan = desk.plan().unwrap();
        let number = |asked: &Request| match asked.ask {
            Ask::Share(number, About::Seen) => number,
            _ => panic!("{:?}", asked.ask),
        };
        let asked = desk.look(Some(friend), plan.clone()).unwrap();
        assert!(asked.path.ends_with("preview?series=false&from=0"));
        let other = Plan {
            max_height: Some(720),
            ..plan.clone()
        };
        let next = desk.look(Some(friend), other.clone());
        assert_eq!(next, None, "one after the other");
        desk.hear_seen(number(&asked), Ok(sample::seen(false)));
        let sees = (sample::seen(false).films, sample::seen(false).series);
        assert_eq!(desk.sees(), Some(sees));
        let asked = desk.look(Some(friend), other.clone()).unwrap();
        assert_eq!(desk.sees(), Some(sees), "until the others come");
        assert_eq!(desk.look(None, other.clone()), None);
        assert_eq!(desk.sees(), None, "that was about somebody else");
        desk.hear_seen(number(&asked), Ok(sample::seen(false)));
        let asked = desk.look(None, other.clone()).unwrap();
        assert_eq!(desk.sees(), None, "and so is what came late");

        // An older server does not know of that, and nobody asks it again.
        let gone = Trouble {
            status: Some(404),
            message: String::new(),
            body: String::new(),
        };
        desk.hear_seen(number(&asked), Err(gone));
        assert!(!desk.is_told());
        assert_eq!(desk.look(Some(friend), plan), None);
    }

    #[test]
    fn an_invitation_stays_until_somebody_has_used_it() {
        let mut desk = desk();
        let invited = sample::invited();
        let (mut share, link) = (invited.share, invited.link);
        desk.invited(share.clone(), link.clone(), true);
        assert_eq!(desk.open().unwrap().id, share.id);
        assert_eq!(desk.link(share.id), Some(link.as_str()));
        assert!(desk.has_new_link());
        assert!(!format!("{desk:?}").contains(&link), "nobody logs it");
        desk.copied("something else");
        assert!(desk.has_new_link());
        desk.copied(&link);
        assert!(!desk.has_new_link());
        // The list was on its way before there was this one.
        desk.hear_all(sample::shares());
        assert!(desk.link(share.id).is_some());
        share.stage = Stage::Asked;
        desk.hear_all(vec![share.clone()]);
        assert_eq!(desk.link(share.id), None);
    }
}
