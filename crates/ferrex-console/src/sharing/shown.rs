//! What a console says about shares with the servers of friends.

use crate::{
    Facts, Mood,
    clock::{Clock, count, many},
    libraries::{Libraries, size},
    question::Question,
    shares::{Collection, Limits, Play, Share, Stage, Title, Use},
};
use ferrex_model::playback::names;
use uuid::Uuid;

/// What to say while there is no share.
pub const NONE: &str = "Nothing is shared";
/// What one is good for.
pub const INVITES: &str = "A friend with a Ferrex server can play titles from \
                           here. You choose which ones, and how many play at \
                           once. You send an invitation, and agree once they \
                           have used it.";
/// The words on the button that makes one.
pub const ADD: &str = "Share with a friend";
/// What the digits are good for, before somebody lets a server in.
pub const SAME: &str = "The owner of the other server sees the same ones. Ask \
                        them on the phone, for example. If theirs are others, \
                        somebody stands between you.";
/// What to do with a new invitation.
pub const ONCE: &str = "Send it to the other owner privately. It works once, \
                        within 7 days, and nobody can see it here again. As \
                        soon as they have used it, you have to agree.";
/// What becomes of a share that has ended.
pub const OVER: &str = "It cannot go on. A new invitation to the same server \
                        takes its place there, with all the rules that its \
                        owner had made.";
/// The words above what is in it.
pub const CONTENT: &str = "What they can play";
/// The words above what was watched.
pub const PLAYS: &str = "What was watched";
/// What to say if that is nothing.
pub const NO_PLAYS: &str = "Nobody there has watched anything from here yet.";
/// The words above those who watched, where only so many may.
pub const VIEWERS: &str = "Who watches there";
/// What to do about them.
pub const PLACES: &str = "Each of them takes a place. If somebody does not \
                          watch any more, free it for somebody else.";
/// The word on the button for that.
pub const FREE: &str = "Free the place";

/// So many of the last ones are worth a look.
const RECENT: usize = 50;

/// The sizes of pictures to choose from.
pub(super) const HEIGHTS: [Option<u32>; 4] =
    [None, Some(720), Some(1080), Some(2160)];

/// `1080p`, or that any will do.
pub(super) fn height(height: Option<u32>) -> String {
    height.map_or_else(|| "Any".into(), names::size)
}

impl Limits {
    /// The last day, if there is one.
    fn last_day(&self, clock: &Clock) -> Option<String> {
        let ends = self.ends_at.as_ref()?;
        Some(clock.say_day(clock.day_until(ends)?))
    }

    /// `2 streams at once, for 5 people, up to 1080p, until 31 January`.
    pub fn say(&self, clock: &Clock) -> String {
        let streams = many(self.streams.into(), "stream", "streams");
        let people = self.viewers.map(|some| {
            format!("for {}", many(some.into(), "person", "people"))
        });
        let picture = self.max_height;
        let picture = picture.map(|one| format!("up to {}", height(Some(one))));
        let until = self.last_day(clock).map(|day| format!("until {day}"));
        let all = [Some(format!("{streams} at once")), people, picture, until];
        all.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

impl Share {
    /// Whether nobody can use it any more.
    pub fn is_over(&self) -> bool {
        self.stage == Stage::Ended
    }

    /// Whether another server waits for an answer.
    pub fn is_asked(&self) -> bool {
        self.stage == Stage::Asked
    }

    /// Whether titles play from here, as far as somebody can switch that.
    pub fn runs(&self) -> Option<bool> {
        match self.stage {
            Stage::Active => Some(true),
            Stage::Paused => Some(false),
            _ => None,
        }
    }

    /// What to ask before it ends for good.
    pub fn end(&self) -> Question {
        let name = match self.is_asked() {
            true => self.caller(),
            false => self.name.as_str(),
        };
        Question::EndShare {
            id: self.id,
            name: name.to_owned(),
            stage: self.stage,
        }
    }

    /// What the other server calls itself, or what it is called here.
    pub fn caller(&self) -> &str {
        self.caller_name.as_deref().unwrap_or(&self.name)
    }

    /// How it is, in a line.
    pub fn status(&self, clock: &Clock) -> (String, Mood) {
        let quiet = |words: &str| (words.to_owned(), Mood::Quiet);
        let is_past = |time: &String| {
            let at = clock.read(time).map(|at| at.timestamp_millis());
            at.is_some_and(|at| at <= clock.now_ms())
        };
        match self.stage {
            Stage::Invited => match &self.invitation_ends {
                Some(ends) if is_past(ends) => {
                    let words = "Nobody has used the invitation in time";
                    (words.into(), Mood::Wrong)
                }
                Some(ends) => quiet(&format!(
                    "Nobody has used the invitation yet. It ends {}",
                    clock.say_next(ends)
                )),
                None => quiet("Nobody has used the invitation yet"),
            },
            Stage::Asked => {
                (format!("{} asks to get in", self.caller()), Mood::Wrong)
            }
            Stage::Active if self.streams_in_use > 0 => {
                (self.streams(" streams"), Mood::Busy)
            }
            Stage::Active => quiet("Nobody there watches from here now"),
            Stage::Paused => {
                quiet("It is switched off, so nothing plays from here")
            }
            Stage::Ended => {
                let by = match self.ended_by_them {
                    true => "They ended it",
                    false => "It ended",
                };
                let ago = self.ended_at.as_ref().map(|at| clock.ago(at));
                match ago {
                    Some(ago) => quiet(&format!("{by} {ago}")),
                    None => quiet(by),
                }
            }
            Stage::Unknown => quiet("A newer server knows how it is"),
        }
    }

    /// `1 of 2` streams.
    fn streams(&self, streams: &str) -> String {
        let used = count(self.streams_in_use.into());
        let most = count(self.limits.streams.into());
        format!("{used} of {most}{streams} in use")
    }

    /// What there is to know about it.
    pub fn facts(&self, clock: &Clock) -> Facts {
        let mut facts = Vec::new();
        if let Some(name) = &self.caller_name {
            facts.push(("Calls itself", name.clone()));
        }
        let limits = &self.limits;
        let people = limits.viewers.map_or_else(
            || "Any number".into(),
            |some| format!("Up to {}", count(some.into())),
        );
        let end = limits.last_day(clock);
        facts.extend([
            ("Name there", self.own_name.clone()),
            ("Streams", self.streams("")),
            ("People", people),
            (
                "Picture",
                match limits.max_height {
                    Some(most) => format!("Up to {}", height(Some(most))),
                    None => height(None),
                },
            ),
            ("Last day", end.unwrap_or_else(|| "Without an end".into())),
        ]);
        if let Some(at) = &self.agreed_at {
            facts.push(("Agreed", clock.say(at)));
        }
        facts
    }
}

impl Title {
    /// `Heat (1995)`.
    pub fn named(&self) -> String {
        match self.year {
            Some(year) => format!("{} ({year})", self.title),
            None => self.title.clone(),
        }
    }
}

impl Play {
    /// `Blue Fox, yesterday 19:30, 4.2 GB`. The name of the viewer is made up.
    pub fn say(&self, clock: &Clock) -> String {
        let (began, sent) = (clock.say(&self.began_at), self.bytes);
        let sent = size(sent.unsigned_abs());
        format!("{}, {began}, {sent}", self.alias)
    }
}

impl Use {
    /// Everybody who has watched something, the last one first.
    pub fn viewers(&self) -> Vec<&str> {
        let mut all: Vec<&str> = Vec::new();
        for play in &self.plays {
            if !all.contains(&&*play.alias) {
                all.push(&play.alias);
            }
        }
        all
    }

    /// What was watched last.
    pub fn recent(&self) -> impl Iterator<Item = &Play> {
        self.plays.iter().take(RECENT)
    }

    /// What there is to know about what they can play.
    pub fn facts(
        &self,
        libraries: Option<&Libraries>,
        collections: &[Collection],
    ) -> Facts {
        let of = |ids: &[Uuid], named: &dyn Fn(Uuid) -> Option<String>| {
            let other = || "one that you may not see".to_owned();
            let all = ids.iter().map(|id| named(*id).unwrap_or_else(other));
            all.collect::<Vec<_>>().join(", ")
        };
        let library = |id: Uuid| Some(libraries?.library(id)?.name.clone());
        let collection = |id: Uuid| {
            let one = collections.iter().find(|one| one.id == id)?;
            Some(one.title.clone())
        };
        let single = |wanted| {
            let all = self.singles().filter(|(_, is_in)| *is_in == wanted);
            all.map(|(one, _)| one.named())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let all = [
            ("Libraries", of(&self.content.libraries, &library)),
            ("Collections", of(&self.content.collections, &collection)),
            ("Also", single(true)),
            ("Without", single(false)),
        ];
        all.into_iter()
            .filter(|(_, what)| !what.is_empty())
            .collect()
    }

    /// Whether a single title is in it, whatever the libraries say. Nothing
    /// if they decide.
    fn has(&self, title: &Title) -> Option<bool> {
        let all = match title.series {
            true => &self.content.series,
            false => &self.content.films,
        };
        let one = all.iter().find(|(id, _)| *id == title.id);
        one.map(|(_, is_in)| *is_in)
    }

    /// Single titles, each with whether it is in it.
    pub fn singles(&self) -> impl Iterator<Item = (&Title, bool)> {
        let all = self.titles.iter();
        all.filter_map(|title| Some((title, self.has(title)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    #[test]
    fn a_share_says_how_far_it_is() {
        let clock = Clock::new(sample::NOW, 60);
        let [mut one, asks, ended]: [Share; 3] =
            sample::shares().try_into().unwrap();
        let said = |one: &Share| one.status(&clock);
        let quiet = |words: &str| (words.to_owned(), Mood::Quiet);
        let watches = ("1 of 2 streams in use".to_owned(), Mood::Busy);
        assert_eq!((said(&one), one.runs()), (watches, Some(true)));
        let limits = "2 streams at once, for 5 people, up to 1080p, until 31 \
                      January 2027";
        assert_eq!(one.limits.say(&clock), limits);
        let words = "Clara's flat asks to get in".to_owned();
        assert_eq!((said(&asks), asks.runs()), ((words, Mood::Wrong), None));
        assert_eq!(said(&ended), quiet("They ended it 2 days ago"));

        one.stage = Stage::Invited;
        one.invitation_ends = Some("2027-01-01T18:58:00Z".into());
        let yet = "Nobody has used the invitation yet. It ends on 1 January \
                   2027 at 19:58";
        assert_eq!(said(&one), quiet(yet));
        one.invitation_ends = Some("2026-12-25T18:57:00Z".into());
        assert_eq!(said(&one).1, Mood::Wrong, "it is too late");
    }

    #[test]
    fn whoever_watched_is_named_once() {
        let used = sample::used();
        assert_eq!(used.viewers(), ["Blue Fox", "Quiet Owl"]);
        let clock = Clock::new(sample::NOW, 60);
        let said = "Blue Fox, 19:10, 4.2 GB";
        assert_eq!(used.plays[0].say(&clock), said);
        let facts = [
            ("Libraries", "Films"),
            ("Collections", "Long evenings"),
            ("Also", "Dark (2017)"),
            ("Without", "Paddington 2 (2017)"),
        ];
        let facts = facts.map(|(name, what)| (name, what.to_owned()));
        let (all, collections) = (sample::libraries(), sample::collections());
        assert_eq!(used.facts(Some(&all), &collections), facts);
    }
}
