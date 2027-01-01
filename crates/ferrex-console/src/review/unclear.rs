//! Titles of sources that nobody can be sure about. They are compared with
//! what they could be in the same table as files.

use super::{
    About, Candidate, Case, Decided, Decision, Evidence, File, Fits, Group,
    Item, Line, Refused, Review, ReviewDesk, Told, Verdict, length,
};
use crate::{
    ask::{Method, Request},
    libraries::Libraries,
    origins::{
        self, COMPARE, Comparison, Doubt, Here, Many, OFFER, OFFERS, Offer,
        Standing, TITLES, UNCLEAR, Unsure,
    },
    sources::{catalogue::PAGE, offered::picture},
};
use std::collections::BTreeMap;
use uuid::Uuid;

/// What the group is called.
pub const TITLE: &str = "From sources";
/// What to say when nothing is in it.
pub const NOTHING: (&str, &str) = (
    "Every title is clear",
    "Titles of your sources that Ferrex is not sure about appear here.",
);
/// Why an older server cannot list them.
pub(super) const OLDER: &str = "Your server is older than this app. After its \
                                next update, you can decide here";
/// What stands where a source leaves something out.
const NONE: &str = "It gives none";
/// So much of a story is enough to tell it from others, in characters.
const BRIEF: usize = 170;

/// Titles of sources in place of files, while somebody looks at those.
#[derive(Debug, Default)]
pub(super) struct Shelf {
    /// The source that they are of, unless they are of all.
    source: Option<Uuid>,
    offers: Vec<Offer>,
    /// Everything about the one that somebody looks at.
    compared: Option<Comparison>,
    /// The one that somebody has come for from its catalogue. They can also
    /// do that to correct one that is clear.
    asked: Option<Uuid>,
}

/// Which titles a request is about, where it goes and what it says.
type Sends = (Vec<String>, String, Option<String>);

impl Shelf {
    fn offer(&self, id: &str) -> Option<&Offer> {
        self.offers.iter().find(|one| one.id.to_string() == id)
    }

    /// The source of a title. One that is further down the list than anybody
    /// has looked is of the source that somebody came from.
    fn source_of(&self, id: &str) -> Option<Uuid> {
        self.offer(id).and_then(|one| one.origin).or(self.source)
    }
}

/// What to call a title, as in `Heat (1995)`.
fn named(one: &Candidate) -> String {
    match one.year {
        Some(year) => format!("{} ({year})", one.title),
        None => one.title.clone(),
    }
}

impl Item {
    fn offered(offer: &Offer) -> Self {
        let doubt = offer.doubt.as_ref();
        let likely = doubt.and_then(|doubt| doubt.likely.as_ref());
        Self {
            id: offer.id.to_string(),
            group: Group::Unmatched,
            name: offer.named(),
            why: doubted(offer),
            library: Uuid::nil(),
            poster: offer.cover.clone(),
            best: likely.map(|one| match one.year {
                Some(year) => format!("{} ({year})", one.title),
                None => one.title.clone(),
            }),
            is_short: false,
            local_version: None,
            local_episode_of: None,
        }
    }

    /// The same in the list, where there is little room for a reason. One
    /// that is clear says where it stands.
    fn listed(offer: &Offer, home: Option<&str>) -> Self {
        let doubt = offer.doubt.as_ref();
        let why = doubt.map(|doubt| doubt.brief(offer.series));
        let why = why.unwrap_or_else(|| "It is not clear".into());
        Self {
            why: match offer.is_unclear() {
                true => why,
                false => offer.stands(home).0,
            },
            ..Self::offered(offer)
        }
    }
}

/// `Two films have this title`, or what one counts as that is clear.
fn why(found: &Comparison) -> String {
    let offer = &found.offer;
    if offer.is_unclear() {
        return doubted(offer);
    }
    let what = if offer.series { "series" } else { "film" };
    let Some(now) = now(offer) else {
        return format!("Nobody has said yet which {what} this is");
    };
    let mut all = found.candidates.iter();
    let now = all
        .find(|one| one.tmdb == now)
        .map_or_else(|| format!("number {now} at TMDB"), named);
    format!("It counts as {now}")
}

/// `Two films have this title`.
fn doubted(offer: &Offer) -> String {
    let what = if offer.series { "series" } else { "film" };
    let doubt = offer.doubt.as_ref();
    doubt.map_or_else(
        || format!("It is not clear which {what} this is"),
        |doubt| doubt.say(offer.series),
    )
}

/// `The length points to 2006`.
fn hint(offer: &Offer, doubt: &Doubt) -> Option<String> {
    let likely = doubt.likely.as_ref().map(|one| match one.year {
        Some(year) if one.title == offer.title => year.to_string(),
        Some(year) => format!("{} ({year})", one.title),
        None => one.title.clone(),
    });
    let likely = likely.map(|one| format!("The length points to {one}"));
    let odd = doubt.minutes.zip(doubt.expected).map(|(long, other)| {
        let what = if offer.series { "series" } else { "film" };
        format!(
            "It is {} long, and the {what} of this name {}",
            length(long),
            length(other)
        )
    });
    likely.or(odd)
}

/// What a title counts as that is clear already, by its number at TMDB.
fn now(offer: &Offer) -> Option<u64> {
    let number = offer.tmdb_id.filter(|_| !offer.is_unclear())?;
    u64::try_from(number).ok()
}

/// Why nobody can be sure, in a sentence or two, or what somebody can do who
/// has come for a title that is clear.
fn explained(found: &Comparison) -> String {
    let (offer, from) = (&found.offer, &found.from);
    if !offer.is_unclear() {
        let what = if offer.series { "series" } else { "film" };
        return format!(
            "You came here from the catalogue of {from}. If it is another \
             {what}, choose that one."
        );
    }
    let why = doubted(offer);
    let is_cut =
        offer.doubt.as_ref().map(|one| one.why) == Some(Unsure::CutShort);
    if is_cut {
        return format!(
            "{from} gives only the beginning of its name, and several titles \
             go on from there."
        );
    }
    let lacks = match (offer.year, &found.claim) {
        (None, None) => "neither a year nor a number",
        (None, Some(_)) => "no year",
        (Some(_), None) => "no number",
        (Some(_), Some(_)) => return format!("{why}."),
    };
    let mut rest = why.chars();
    let first = rest.next().map(|first| first.to_lowercase().to_string());
    let why = first.unwrap_or_default() + rest.as_str();
    format!("{from} gives {lacks} for it, and {why}.")
}

/// The beginning of a story, as far as it helps to tell it from others.
fn brief(story: &str) -> String {
    if story.chars().count() <= BRIEF {
        return story.to_owned();
    }
    let some: String = story.chars().take(BRIEF).collect();
    let end = some.rfind(char::is_whitespace).unwrap_or(some.len());
    let some = some[..end].trim_end_matches([',', ';', ':', '.', ' ']);
    format!("{some}\u{2026}")
}

/// What plays a title here: `Your own file, 1080p`.
fn plays(here: &Here) -> String {
    let Some(first) = here.plays.first() else {
        return "Already there".into();
    };
    let from = match &first.from {
        Some(source) => format!("From {source}"),
        None => "Your own file".into(),
    };
    match picture(first.height, first.hdr) {
        size if size.is_empty() => from,
        size => format!("{from}, {size}"),
    }
}

/// What it changes to take this title for the one of a source.
fn changes(
    found: &Comparison,
    title: &Candidate,
    home: &str,
) -> Option<String> {
    let (offer, from) = (&found.offer, &found.from);
    if offer.is_unclear() {
        return Some(joins(found, title, home));
    }
    let now = now(offer);
    if now == Some(title.tmdb) {
        return None;
    }
    let stays = "It stays out of your libraries";
    Some(match offer.standing {
        Some(Standing::LeftOut) => {
            format!("{stays}, because you left it out.")
        }
        Some(Standing::Out { .. }) => {
            format!("{stays}, because no rule takes it.")
        }
        _ => {
            let mut all = found.candidates.iter();
            let was = all.find(|one| Some(one.tmdb) == now).map(named);
            let was = was.filter(|_| offer.library().is_some());
            let was = was.map(|was| {
                format!(" {was} no longer plays from {from} after that.")
            });
            joins(found, title, home) + &was.unwrap_or_default()
        }
    })
}

/// Where the title of a source goes once it is this one. `home` is what the
/// library is called that this one is in.
fn joins(found: &Comparison, title: &Candidate, home: &str) -> String {
    let from = &found.from;
    let Some(here) = &title.here else {
        return format!(
            "{} is not in your libraries yet. It comes in from {from} within \
             a few minutes.",
            title.title
        );
    };
    let is_own = here.plays.iter().any(|one| one.from.is_none());
    let others = here.plays.iter().filter_map(|one| one.from.as_deref());
    let by = match (is_own, others.clone().next()) {
        (true, _) => ", from your own file".to_owned(),
        (false, Some(source)) => format!(", from {source}"),
        (false, None) => String::new(),
    };
    let size = picture(found.offer.height, found.offer.hdr);
    let has = |one: &origins::Plays| picture(one.height, one.hdr) == size;
    let joins = match size.is_empty() || here.plays.iter().any(has) {
        true => "as one more source".to_owned(),
        false => format!("with an edition in {size}"),
    };
    let first = if is_own {
        " Your own file still plays first."
    } else {
        ""
    };
    format!(
        "{} is in {home} already{by}. {from} joins it {joins}.{first}",
        title.title
    )
}

/// What a source and some titles say, line by line.
fn lines<'a>(
    found: &Comparison,
    titles: impl Iterator<Item = &'a Candidate> + Clone,
    home: &str,
) -> Vec<Line> {
    type Said = (String, Option<Fits>);
    let offer = &found.offer;
    let line = |name: &str,
                said: Option<String>,
                says: &dyn Fn(&Candidate) -> Option<Said>,
                none: &str| {
        let titles = titles.clone().map(|one| {
            let none = || (none.to_owned(), Some(Fits::Unknown));
            says(one).unwrap_or_else(none)
        });
        Line {
            name: name.to_owned(),
            file: match said {
                Some(said) => (said, true),
                None => (NONE.to_owned(), false),
            },
            titles: titles.collect(),
            is_long: false,
        }
    };
    // Where nobody can compare them, they only say it.
    let fits = |one: &Candidate, evidence| {
        Some(one.fits(evidence)).filter(|fits| *fits != Fits::Unknown)
    };
    let title = line(
        "Title",
        Some(offer.title.clone()),
        &|one| {
            let fits = fits(one, Evidence::Title);
            let same = fits == Some(Fits::Same);
            let words = if same { "Same" } else { one.title.as_str() };
            Some((words.to_owned(), fits))
        },
        "",
    );
    let year = line(
        "Year",
        offer.year.map(|year| year.to_string()),
        &|one| Some((one.year?.to_string(), fits(one, Evidence::Year))),
        "Not known",
    );
    let long = line(
        "Length",
        found.minutes.map(length),
        &|one| Some((length(one.minutes?), fits(one, Evidence::Length))),
        "Not known",
    );
    let story = line(
        "Story",
        found.story.as_deref().map(brief),
        &|one| Some((brief(one.story.as_deref()?), None)),
        "None listed",
    );
    let number = line(
        "Number",
        found.claim.clone(),
        &|one| {
            let number = format!("TMDB {}", one.tmdb);
            let same = found.claim.as_ref() == Some(&number);
            Some((number, same.then_some(Fits::Same)))
        },
        "",
    );
    let size = picture(offer.height, offer.hdr);
    let adds = match (size.is_empty(), offer.library().is_some()) {
        (true, true) => "There already".into(),
        (true, false) => "Would add it".into(),
        (false, true) => format!("There in {size}"),
        (false, false) => format!("Would add {size}"),
    };
    let here = line(
        &format!("In {home}"),
        Some(adds),
        &|one| Some((plays(one.here.as_ref()?), None)),
        "Not there",
    );
    let is_told = |line: &Line| {
        line.file.1
            || line
                .titles
                .iter()
                .any(|(_, fits)| *fits != Some(Fits::Unknown))
    };
    let story = Line {
        is_long: true,
        ..story
    };
    let all = [title, year, long, story, number, here];
    all.into_iter().filter(is_told).collect()
}

impl ReviewDesk {
    /// What the libraries are called, to name the one that a title is in.
    pub(crate) fn hear_libraries(&mut self, all: &Libraries) {
        let all = all.all.iter().map(|one| (one.id, one.name.clone()));
        self.homes = all.collect();
    }

    /// Whether titles of sources are listed in place of files.
    pub fn is_of_sources(&self) -> bool {
        self.unclear.is_some()
    }

    /// The source whose titles are listed, unless they are of all.
    pub fn source(&self) -> Option<Uuid> {
        self.unclear.as_ref()?.source
    }

    /// The source of the title that somebody looks at.
    pub fn source_of_it(&self) -> Option<Uuid> {
        self.offered()?.offer.origin.or(self.source())
    }

    /// The title of a source that somebody looks at, if it is no file.
    pub(super) fn offered(&self) -> Option<&Comparison> {
        let case = self.case()?;
        let found = self.unclear.as_ref()?.compared.as_ref()?;
        (found.offer.id.to_string() == case.item.id).then_some(found)
    }

    /// Whether somebody corrects what the one counts as that they look at.
    pub fn corrects(&self) -> bool {
        self.offered().is_some_and(|one| !one.offer.is_unclear())
    }

    /// Whether the list marks why one is there. It does so for those that are
    /// picked, but nothing is wrong with one that somebody came to correct.
    pub fn warns(&self, item: &Item) -> bool {
        // Every other title of a source is there because it is unclear.
        let corrects = self.unclear.as_ref().is_some_and(|shelf| {
            let asked = shelf.asked.map(|asked| asked.to_string());
            let came = asked.as_ref() == Some(&item.id);
            came && shelf.offer(&item.id).is_none()
        });
        self.is_picked(&item.id) && !corrects
    }

    /// The only library that it is about: where it is itself, and every one of
    /// those titles that is there already.
    fn home(&self) -> &str {
        let own = self.offered().and_then(|found| found.offer.library());
        let here = self.titles().iter().filter_map(|one| one.here.as_ref());
        let here = here.map(|here| here.library);
        let mut all = own.into_iter().chain(here);
        let first = all.next();
        let only = first.filter(|first| all.all(|one| one == *first));
        only.and_then(|home| self.named(home))
            .unwrap_or("your libraries")
    }

    /// What a library is called.
    fn named(&self, library: Uuid) -> Option<&str> {
        let home = self.homes.iter().find(|(id, _)| *id == library);
        home.map(|(_, name)| name.as_str())
    }

    /// The same as [`Case::lines`] for the title of a source.
    pub(super) fn offered_lines<'a>(
        &self,
        titles: impl Iterator<Item = &'a Candidate> + Clone,
    ) -> Option<Vec<Line>> {
        Some(lines(self.offered()?, titles, self.home()))
    }

    /// What it changes to take the chosen title for the one of a source.
    pub(super) fn offered_changes(&self) -> Option<String> {
        let (found, title) = (self.offered()?, self.chosen()?);
        let here = title.here.as_ref();
        let home = here.and_then(|here| self.named(here.library));
        changes(found, title, home.unwrap_or("your libraries"))
    }

    /// Lists the titles of one source that nobody can be sure about, or those
    /// of all. One of them is open at once, if somebody has come for it.
    pub fn look_at(
        &mut self,
        source: Option<Uuid>,
        offer: Option<Uuid>,
    ) -> Vec<Request> {
        self.close_editors();
        self.is_chosen = true;
        let offer = offer.filter(|_| source.is_some());
        self.unclear = Some(Shelf {
            source,
            asked: offer,
            ..Shelf::default()
        });
        self.pick_nothing();
        self.empty_list();
        let mut requests = Vec::new();
        if self.known.is_none() {
            // The other groups say how many are in them.
            let path = format!("{}?group=unmatched", super::REVIEW);
            requests.push(self.get(About::Counts, path));
        }
        requests.push(self.list(None));
        if let Some(offer) = offer {
            self.picked.push(offer.to_string());
            requests.extend(self.look());
        }
        requests
    }

    /// Where more of them are, after the last one.
    pub(super) fn offers_path(&self, after: Option<&str>) -> Option<String> {
        let source = self.unclear.as_ref()?.source.map(|id| id.to_string());
        let parts = [("origin", source.as_deref()), ("after", after)];
        let parts = parts.into_iter().filter_map(|(name, value)| {
            value.map(|value| format!("{name}={value}"))
        });
        let parts: Vec<_> = parts.collect();
        Some(match parts.is_empty() {
            true => UNCLEAR.to_owned(),
            false => format!("{UNCLEAR}?{}", parts.join("&")),
        })
    }

    /// Where the server says more about one of them.
    pub(super) fn offer_path(&self, route: &str, id: &str) -> Option<String> {
        let source = self.unclear.as_ref()?.source_of(id)?;
        let path = route.replace("{id}", &source.to_string());
        Some(path.replace("{offer}", id))
    }

    /// Asks for everything about one of them.
    pub(super) fn compare(&mut self, id: &str, again: bool) -> Vec<Request> {
        let Some(path) = self.offer_path(COMPARE, id) else {
            return Vec::new();
        };
        let again = if again { "?again=true" } else { "" };
        self.waits.case = true;
        self.trouble = None;
        vec![self.get(About::Compare, path + again)]
    }

    /// Where to look for a title by some words.
    pub(super) fn offer_search(&self, id: &str, words: &str) -> Option<String> {
        let path = self.offer_path(TITLES, id)?;
        Some(format!("{path}?for={}", crate::escape(words)))
    }

    /// Takes in a page of them, as a list like that of files.
    pub(super) fn shelve(&mut self, offers: Vec<Offer>, more: bool) -> Review {
        let known = self.known.as_ref();
        let last = offers.last().map(|one| one.id.to_string());
        let review = Review {
            releases: known.map(|one| one.releases.clone()).unwrap_or_default(),
            groups: known.map(|one| one.groups.clone()).unwrap_or_default(),
            libraries: known.map_or(0, |one| one.libraries),
            items: offers.iter().map(|one| Item::listed(one, None)).collect(),
            next: last.filter(|_| offers.len() >= PAGE),
        };
        if let Some(shelf) = &mut self.unclear {
            if !more {
                shelf.offers.clear();
            }
            shelf.offers.extend(offers);
        }
        review
    }

    /// The one that somebody has come for is in sight, also if it is further
    /// down the list.
    pub(super) fn keep_in_sight(&mut self) {
        let item = self.offered().map(|one| {
            let home = one.offer.library().and_then(|home| self.named(home));
            Item::listed(&one.offer, home)
        });
        let Some((item, known)) = item.zip(self.known.as_mut()) else {
            return;
        };
        if !known.items.iter().any(|one| one.id == item.id) {
            known.items.insert(0, item);
        }
    }

    /// Takes in everything about one of them, as about a file. There is
    /// nothing to compare if it has become clear which title it is, unless
    /// somebody has come for it to correct that.
    pub(super) fn lay_out(&mut self, found: Comparison) -> Option<Case> {
        let offer = &found.offer;
        let (id, is_unclear) = (offer.id, offer.is_unclear());
        let asked = self.unclear.as_mut().map(|shelf| &mut shelf.asked);
        match asked {
            // From here on, it is like any other one of the list.
            Some(asked) if is_unclear => {
                asked.take_if(|asked| *asked == id);
            }
            Some(asked) if *asked == Some(id) => {}
            _ if is_unclear => {}
            _ => return None,
        }
        let offer = &found.offer;
        let doubt = offer.doubt.as_ref().filter(|_| is_unclear);
        let item = Item {
            why: why(&found),
            ..Item::offered(offer)
        };
        let can = match is_unclear {
            true => vec![Verdict::LookAgain, Verdict::Ignore],
            // Everything else about it is said in its catalogue.
            false => Vec::new(),
        };
        let case = Case {
            item,
            hint: doubt.and_then(|doubt| hint(offer, doubt)),
            story: explained(&found),
            shoko: None,
            local_title: None,
            file: File {
                name: offer.name.clone(),
                place: found.sections.join(", "),
                path: String::new(),
                holds: None,
                title: Some(offer.title.clone()),
                year: offer.year.map(i32::from),
                minutes: found.minutes,
                spoken: offer.speaks().into_iter().collect(),
                notes: Vec::new(),
            },
            candidates: found.candidates.clone(),
            now: now(offer),
            can,
        };
        if let Some(shelf) = &mut self.unclear {
            shelf.compared = Some(found);
        }
        Some(case)
    }

    /// What can be done about several of them.
    pub(super) fn can_offers(&self) -> Vec<Verdict> {
        let best = self.picked().all(|item| item.best.is_some());
        let best = best.then_some(Verdict::ChooseBest);
        [Some(Verdict::Ignore), best]
            .into_iter()
            .flatten()
            .collect()
    }

    /// What to send to decide about some of them. Each source hears of its
    /// own.
    pub(super) fn decide_offers(
        &self,
        Decision { ids, verdict }: &Decision,
    ) -> Vec<Request> {
        let sent: Vec<_> = match verdict {
            Verdict::Choose { tmdb } => {
                let is = ids.iter().filter_map(|id| self.is(id, *tmdb));
                is.collect()
            }
            Verdict::ChooseBest => {
                let best = |id: &String| {
                    let doubt = self.offer(id)?.doubt.as_ref()?;
                    self.is(id, doubt.likely.as_ref()?.tmdb)
                };
                ids.iter().filter_map(best).collect()
            }
            Verdict::Ignore => self.out(ids),
            _ => Vec::new(),
        };
        let requests = sent.into_iter().map(|(ids, path, body)| Request {
            method: Method::Put,
            body,
            ..self.get(About::Chosen(ids), path)
        });
        requests.collect()
    }

    /// One of them, as somebody sees it.
    fn offer(&self, id: &str) -> Option<&Offer> {
        let open = self.offered().map(|found| &found.offer);
        let open = open.filter(|one| one.id.to_string() == id);
        open.or_else(|| self.unclear.as_ref()?.offer(id))
    }

    /// Says which title one is. Whether the rules take it stays as it is.
    fn is(&self, id: &str, tmdb: u64) -> Option<Sends> {
        let decision = origins::Decision {
            take: self.offer(id)?.take,
            tmdb: Some(tmdb),
        };
        let body = serde_json::to_string(&decision).ok();
        Some((vec![id.to_owned()], self.offer_path(OFFER, id)?, body))
    }

    /// Leaves some out, whatever the rules say.
    fn out(&self, ids: &[String]) -> Vec<Sends> {
        let mut by: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
        for id in ids {
            let shelf = self.unclear.as_ref();
            if let Some(source) = shelf.and_then(|one| one.source_of(id)) {
                by.entry(source).or_default().push(id.clone());
            }
        }
        let out = by.into_iter().map(|(source, ids)| {
            let offers = ids.iter().filter_map(|id| id.parse().ok());
            let many = Many {
                offers: offers.collect(),
                all: None,
                take: Some(false),
            };
            let path = OFFERS.replace("{id}", &source.to_string());
            (ids, path, serde_json::to_string(&many).ok())
        });
        out.collect()
    }

    /// What to tell if it has become clear which title one is.
    pub(super) fn is_clear(&mut self, offer: &Offer) -> (Vec<Request>, Told) {
        let what = if offer.series { "series" } else { "film" };
        let text = format!(
            "{}: it is clear by now which {what} that is",
            offer.named()
        );
        let told = Told { text, wrong: false };
        let ids = [offer.id.to_string()];
        (self.go_on(&ids, &ids), told)
    }
}

/// What to say once it is done.
pub(super) fn said(verdict: &Verdict, all: &str) -> Option<String> {
    Some(match verdict {
        Verdict::Choose { .. } | Verdict::ChooseBest => {
            format!("{all}: on the way into your libraries")
        }
        Verdict::Ignore => format!("{all}: left out"),
        _ => return None,
    })
}

/// The word on the button for a decision about one of them, or about several.
pub(super) fn word(verdict: &Verdict, several: bool) -> Option<&'static str> {
    Some(match (verdict, several) {
        (Verdict::Ignore, false) => "Leave it out",
        (Verdict::Ignore, true) => "Leave them out",
        (verdict, _) => return verdict.word(),
    })
}

/// Nobody could say what became of some of them.
pub(crate) fn refused(ids: Vec<String>, why: &str) -> Decided {
    let refused = ids.into_iter().map(|id| Refused {
        id,
        why: why.to_owned(),
    });
    Decided {
        done: Vec::new(),
        refused: refused.collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        desk::{
            Desk, Effect, Message,
            tests::{desk, ok},
        },
        sample,
    };

    /// Review with the titles of sources that wait there.
    fn review() -> Desk {
        let mut desk = desk();
        for news in sample::news() {
            desk.update(news);
        }
        goes_on(&mut desk, Message::Unclear(None, None));
        desk
    }

    fn goes_on(desk: &mut Desk, message: Message) {
        let effects = desk.update(message);
        sample::settle(desk, effects);
    }

    /// What is said about the open one, beside the titles.
    fn says(desk: &Desk) -> Vec<(&'static str, String)> {
        let all = desk.console.review.says().into_iter();
        all.map(|one| (one.name, one.words)).collect()
    }

    fn names(desk: &Desk) -> Vec<&str> {
        let known = desk.console.review.known().unwrap();
        known.items.iter().map(|one| one.name.as_str()).collect()
    }

    fn sent(effects: Vec<Effect>) -> Vec<Request> {
        let all = effects.into_iter().filter_map(|effect| match effect {
            Effect::Ask(request) => Some(request),
            _ => None,
        });
        all.collect()
    }

    fn told(desk: &Desk) -> &str {
        &desk.console.notices().last().unwrap().text
    }

    #[test]
    fn a_title_of_a_source_stands_beside_what_it_could_be() {
        let mut desk = review();
        let review = &desk.console.review;
        assert_eq!(names(&desk).len(), 23);
        let case = review.case().expect("the first one is open at once");
        let item = &case.item;
        let said = (&*item.name, &*item.why, item.best.as_deref());
        let why = "Two films have this title";
        assert_eq!(said, ("The Fall", why, Some("The Fall (2006)")));
        let hint = case.hint.as_deref();
        assert_eq!(hint, Some("The length points to 2006"));
        assert_eq!(review.side(), "At North TV");
        let chosen = review.chosen().unwrap();
        let about = "2006 \u{b7} 1:57 \u{b7} Tarsem Singh";
        assert_eq!(review.about(chosen), about);
        // The list has little room.
        let items = &review.known().unwrap().items;
        assert!(review.warns(&items[0]) && !review.warns(&items[1]));
        let listed = [0, 3, 6].map(|at| items[at].why.as_str());
        assert_eq!(
            listed,
            [why, "Its length fits no film", "Three have this title"]
        );
        assert_eq!(
            (&*case.file.name, &*case.file.place),
            ("EN | The Fall 4K", "4K films")
        );

        let lines = review.lines(review.titles().iter());
        let lines: Vec<_> = lines
            .iter()
            .map(|line| {
                let titles = line.titles.iter().map(|(words, _)| &**words);
                let all = std::iter::once(&*line.file.0).chain(titles);
                (&*line.name, all.collect::<Vec<_>>())
            })
            .collect();
        let all = [
            ("Title", vec!["The Fall", "Same", "Same"]),
            ("Year", vec!["It gives none", "2006", "2019"]),
            ("Length", vec!["1:57", "1:57", "0:07"]),
            (
                "Story",
                vec![
                    "An injured stuntman tells a girl a fantastic story",
                    "In a hospital, an injured stuntman tells a little girl a \
                 story",
                    "A masked crowd shakes a man out of a tree",
                ],
            ),
            ("Number", vec!["It gives none", "TMDB 14784", "TMDB 652004"]),
            (
                "In Films",
                vec!["Would add 4K", "Your own file, 1080p", "Not there"],
            ),
        ];
        assert_eq!(lines, all);

        let why = "North TV gives neither a year nor a number for it, and \
                   two films have this title.";
        let changes = "The Fall is in Films already, from your own file. \
                       North TV joins it with an edition in 4K. Your own file \
                       still plays first.";
        let all = [
            ("Why it is here", why.to_owned()),
            ("What this choice changes", changes.to_owned()),
        ];
        assert_eq!(says(&desk), all);
        desk.update(Message::ChooseTitle(652_004));
        let changes = "The Fall is not in your libraries yet. It comes in \
                       from North TV within a few minutes.";
        assert_eq!(says(&desk)[1].1, changes);
    }

    #[test]
    fn a_choice_goes_to_its_source_and_the_next_one_is_open() {
        let mut desk = review();
        let review = &desk.console.review;
        let (words, lead) = review.lead().unwrap();
        assert_eq!(words, "Use The Fall (2006)");
        let others = review.others().into_iter().map(|(word, _)| word);
        assert_eq!(others.collect::<Vec<_>>(), ["Leave it out"]);
        let note = "The rules take it as soon as you choose.";
        assert_eq!(review.note(), note);

        let (north, offer) = (sample::origins()[0].id, sample::unclear()[0].id);
        let [choice]: [Request; 1] =
            sent(desk.update(Message::Decide(lead))).try_into().unwrap();
        assert_eq!(choice.method, Method::Put);
        let path = format!("/api/v1/admin/origins/{north}/offers/{offer}");
        assert_eq!(choice.path, path);
        let body = choice.body.as_deref().unwrap();
        let body: origins::Decision = serde_json::from_str(body).unwrap();
        assert_eq!((body.take, body.tmdb), (None, Some(14_784)));
        assert!(desk.console.review.is_deciding());

        let done = desk.update(Message::Answered(choice.ask, ok(&())));
        assert_eq!(told(&desk), "The Fall: on the way into your libraries");
        assert!(!desk.console.review.is_deciding());
        assert_eq!(names(&desk)[..2], ["Solaris", "Suspiria"]);
        sample::settle(&mut desk, done);
        let open = desk.console.review.picked().next().unwrap();
        assert_eq!(open.name, "Solaris");
    }

    #[test]
    fn several_are_decided_together_and_each_source_hears_of_its_own() {
        let mut desk = review();
        let second = sample::unclear()[1].id;
        desk.update(Message::Also(second.to_string()));
        let words = |desk: &Desk| {
            let review = &desk.console.review;
            let others = review.others().into_iter().map(|(word, _)| word);
            let lead = review.lead().map(|(words, _)| words);
            (lead, others.collect::<Vec<_>>())
        };
        let best = Some("Use the best fits".to_owned());
        assert_eq!(words(&desk), (best, vec!["Leave them out"]));
        let choice = desk.update(Message::Decide(Verdict::ChooseBest));
        let mut choices = sent(choice);
        assert_eq!(choices.len(), 2, "every title is another one");

        // One of them goes well, and the server refuses the other.
        let last = choices.pop().unwrap();
        desk.update(Message::Answered(choices.remove(0).ask, ok(&())));
        assert!(desk.console.review.is_deciding(), "one is on its way");
        let refused = r#"{"error":{"message":"It is gone"}}"#;
        let refused = Ok((404, refused.to_owned()));
        desk.update(Message::Answered(last.ask, refused));
        assert!(told(&desk).ends_with("It is gone."), "{}", told(&desk));

        // Nobody knows what Her could be, so there is no best fit.
        let mut desk = review();
        let her = sample::unclear()[7].id;
        desk.update(Message::Also(her.to_string()));
        assert_eq!(words(&desk), (None, vec!["Leave them out"]));
        let out = sent(desk.update(Message::Decide(Verdict::Ignore)));
        let [out]: [Request; 1] = out.try_into().unwrap();
        let body = out.body.as_deref().unwrap();
        let body: Many = serde_json::from_str(body).unwrap();
        assert_eq!((body.offers.len(), body.take), (2, Some(false)));
        desk.update(Message::Answered(out.ask, ok(&())));
        assert!(told(&desk).ends_with(": left out"), "{}", told(&desk));
        assert_eq!(names(&desk).len(), 21);
    }

    #[test]
    fn somebody_comes_for_one_title_and_sees_it_open() {
        let mut desk = review();
        let (north, all) = (sample::origins()[0].id, sample::unclear());
        let metropolis = all[3].id;
        let come = Message::Unclear(Some(north), Some(metropolis));
        goes_on(&mut desk, come);
        let review = &desk.console.review;
        assert_eq!(review.source(), Some(north));
        let case = review.case().unwrap();
        assert_eq!(case.item.name, "Metropolis");
        let hint = "It is 1:22 long, and the film of this name 2:33";
        assert_eq!(case.hint.as_deref(), Some(hint));

        // The server looks again, and by now it is clear which one it is.
        let again = sent(desk.update(Message::Decide(Verdict::LookAgain)));
        let [again]: [Request; 1] = again.try_into().unwrap();
        assert!(
            again.path.ends_with("/compare?again=true"),
            "{}",
            again.path
        );
        let mut found = sample::compared(&all[3]);
        found.offer.doubt = None;
        found.offer.standing = Some(origins::Standing::Soon);
        desk.update(Message::Answered(again.ask, ok(&found)));
        let words = "Metropolis: it is clear by now which film that is";
        assert_eq!(told(&desk), words);
        assert!(!names(&desk).contains(&"Metropolis"));
    }

    #[test]
    fn a_clear_title_can_be_corrected_by_whoever_comes_for_it() {
        let mut desk = review();
        let north = sample::origins()[0].id;
        let mut all = sample::offers(north).into_iter();
        let clear = all.find(|one| one.title == "Annihilation").unwrap();
        let come = Message::Unclear(Some(north), Some(clear.id));
        goes_on(&mut desk, come);
        let review = &desk.console.review;
        let case = review.case().expect("it is there, although it is clear");
        assert_eq!(case.item.why, "It counts as Annihilation (2018)");
        assert!(review.corrects());
        assert_eq!(review.chosen().map(|one| one.tmdb), case.now);
        // There is nothing to decide before they choose another one.
        assert!(review.lead().is_none() && review.others().is_empty());
        let item = &review.known().unwrap().items[0];
        let listed = (&*item.name, &*item.why);
        assert_eq!(listed, ("Annihilation (2018)", "In Films"));
        let is_open = review.is_picked(&item.id);
        assert!(is_open && !review.warns(item), "nothing is wrong with it");
        let here = review.lines(review.titles().iter()).pop().unwrap();
        assert_eq!(
            (&*here.name, &*here.file.0),
            ("In Films", "There in 4K HDR")
        );
        let why = "You came here from the catalogue of North TV. If it is \
                   another film, choose that one.";
        assert_eq!(says(&desk), [("Why it is here", why.to_owned())]);

        let other = review.titles()[1].tmdb;
        desk.update(Message::ChooseTitle(other));
        let changes = "Annihilation is not in your libraries yet. It comes in \
                       from North TV within a few minutes. Annihilation (2018) \
                       no longer plays from North TV after that.";
        assert_eq!(says(&desk)[1].1, changes);
        let (words, lead) = desk.console.review.lead().unwrap();
        assert_eq!(words, "Use Annihilation (2001)");
        let [choice]: [Request; 1] =
            sent(desk.update(Message::Decide(lead))).try_into().unwrap();
        desk.update(Message::Answered(choice.ask, ok(&())));
        assert_eq!(told(&desk), "Annihilation (2018): corrected");
    }

    #[test]
    fn a_choice_names_the_library_that_has_the_chosen_title() {
        let mut desk = review();
        let again = sent(desk.update(Message::Decide(Verdict::LookAgain)));
        let [again]: [Request; 1] = again.try_into().unwrap();
        let mut found = sample::compared(&sample::unclear()[0]);
        let all = sample::libraries().all;
        let other = all.iter().find(|one| one.name == "Children").unwrap();
        found.candidates[1].here = Some(Here {
            library: other.id,
            plays: Vec::new(),
        });
        desk.update(Message::Answered(again.ask, ok(&found)));
        let review = &desk.console.review;
        let here = review.lines(review.titles().iter()).pop().unwrap();
        assert_eq!(here.name, "In your libraries", "they are in two");
        for (title, home) in [(14_784, "Films"), (652_004, "Children")] {
            desk.update(Message::ChooseTitle(title));
            let changes = &says(&desk)[1].1;
            let is = format!("The Fall is in {home} already");
            assert!(changes.starts_with(&is), "{changes}");
        }
    }

    #[test]
    fn a_title_that_stays_out_does_not_come_in_by_another_name() {
        let north = sample::origins()[0].id;
        for (title, changes) in [
            ("Playtime", "because no rule takes it."),
            ("Anora", "because you left it out."),
        ] {
            let mut desk = review();
            let mut all = sample::offers(north).into_iter();
            let out = all.find(|one| one.title == title).unwrap().id;
            goes_on(&mut desk, Message::Unclear(Some(north), Some(out)));
            let case = desk.console.review.case().unwrap();
            let why = "Nobody has said yet which film this is";
            assert_eq!(case.item.why, why);
            let changes = format!("It stays out of your libraries, {changes}");
            assert_eq!(says(&desk)[1].1, changes);
        }
    }

    #[test]
    fn an_older_server_says_so_in_place_of_a_list() {
        let mut desk = desk();
        for news in sample::news() {
            desk.update(news);
        }
        let asked = sent(desk.update(Message::Unclear(None, None)));
        let list = asked.into_iter().find(|one| one.path == UNCLEAR);
        let none = Ok((404, String::new()));
        desk.update(Message::Answered(list.unwrap().ask, none));
        let review = &desk.console.review;
        assert!(!review.is_waiting());
        assert_eq!(review.trouble(), Some(OLDER));
    }
}
