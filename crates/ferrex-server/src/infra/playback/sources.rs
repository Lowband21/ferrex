//! Which of the files that can play a title does.
//!
//! An app asks for the file that the title goes by. Another one plays in its
//! place where the viewer picked it, where they began another cut, or where
//! nothing comes from the first and the other is as good. Whatever is worse or
//! unchecked is only offered.

use ferrex_core::database::repositories::{
    origins::Kind,
    title_sources::{Stopped, Title, TitleSource, Watched},
};
use ferrex_model::playback::{facts::MediaFacts, plan};
use ferrex_sources::{
    SourceError,
    choice::{
        Candidate, Choice, Difference, Place, Preference, State, Unavailable,
        Wish, choose,
    },
    edition::{Cut, Fit, Timeline},
};
use ferrex_transcode::answer::glance;
use std::collections::HashMap;
use uuid::Uuid;

/// Playing one title, until a file of it plays.
#[derive(Debug)]
pub struct Choosing {
    title: Title,
    /// Where the viewer stopped, in the cut that they watched last first.
    stopped: Vec<Stopped>,
    /// The file that the app names.
    asked: Uuid,
    /// The file that the viewer picked, now or some time ago.
    picked: Option<Uuid>,
    /// They picked it just now, so they know what it is.
    is_meant: bool,
    /// The file that plays already, if the app only asks again.
    playing: Option<Uuid>,
    /// Others watch along, or a channel says where the film is. The cut has
    /// to be that of the file that the app names, to the second.
    together: bool,
    /// What came of those that were tried.
    states: HashMap<Uuid, State>,
    /// Files that nobody needs to look into again.
    looked_into: Vec<Uuid>,
}

/// What to do next.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Play(Uuid),
    /// Find out how long it is, and ask again.
    LookInto(Uuid),
    /// Nothing plays unless the viewer agrees to this one.
    Offer {
        file: Uuid,
        /// Why nothing plays by itself, and what is different about it.
        why: String,
    },
    Nothing(Unavailable),
}

impl Choosing {
    /// `asked` is the file that the app names, and `picked` the one that its
    /// viewer has just chosen. `playing` is the one that plays while the app
    /// asks again, for example for another quality.
    pub fn new(
        title: Title,
        watched: Watched,
        asked: Uuid,
        picked: Option<Uuid>,
        playing: Option<Uuid>,
    ) -> Self {
        let has =
            |file: &Uuid| title.sources.iter().any(|one| one.file == *file);
        let now = picked.filter(has);
        // Somebody who may not have that file gets the next best as theirs.
        let first = title
            .sources
            .iter()
            .min_by_key(|one| one.from.as_ref().map(|from| from.position));
        let asked = Some(asked).filter(has).or(first.map(|one| one.file));
        let asked = asked.unwrap_or(title.plays);
        Self {
            picked: now.or(watched.picked.filter(has)),
            is_meant: now.is_some(),
            playing: playing.filter(has),
            together: false,
            title,
            stopped: watched.stopped,
            asked,
            states: HashMap::new(),
            looked_into: Vec::new(),
        }
    }

    /// The same for somebody who is not alone in deciding where the film is.
    /// What they picked or watched by themselves does not count.
    pub fn together(title: Title, asked: Uuid) -> Self {
        let alone = Self::new(title, Watched::default(), asked, None, None);
        Self {
            asked,
            together: true,
            ..alone
        }
    }

    /// What plays unless something is wrong with it. Nobody in the middle of
    /// a film is taken to another one, whatever they chose on another day.
    fn expected(&self) -> Uuid {
        let playing = self.playing.filter(|_| !self.is_meant);
        playing.unwrap_or_else(|| self.usual())
    }

    /// What plays when the title is opened on an ordinary day.
    fn usual(&self) -> Uuid {
        if let Some(picked) = self.picked {
            return picked;
        }
        let Some(last) = self.stopped.first() else {
            return self.asked;
        };
        // Somebody in the middle of a cut goes on with that one.
        let fits = |one: &&TitleSource| {
            one.timeline.measured && is_of(last, &one.timeline)
        };
        let own = self.source(self.asked).filter(fits);
        let other = || self.title.sources.iter().find(fits);
        own.or_else(other).map_or(self.asked, |one| one.file)
    }

    /// The file that plays if the viewer opens the title now, as far as that
    /// is known without a look into any of them.
    pub fn opens(&self, rests: impl Fn(Uuid) -> bool) -> Uuid {
        match self.next(rests) {
            Step::Play(file) => file,
            _ => self.usual(),
        }
    }

    /// Whether nobody knows yet if the file that the app names has the cut in
    /// whose middle the viewer is.
    fn is_open(&self) -> bool {
        self.is_choice()
            && self.picked.is_none()
            && self.playing.is_none()
            && !self.stopped.is_empty()
            && !self.looked_into.contains(&self.asked)
            && !self.states.contains_key(&self.asked)
            && self
                .source(self.asked)
                .is_some_and(|one| !one.timeline.measured)
    }

    pub fn title(&self) -> Uuid {
        self.title.id
    }

    pub fn source(&self, file: Uuid) -> Option<&TitleSource> {
        self.title.sources.iter().find(|one| one.file == file)
    }

    /// Says what to do. `rests` tells which origins have just failed. Nobody
    /// waits for one of those, unless nothing else is left.
    pub fn next(&self, rests: impl Fn(Uuid) -> bool) -> Step {
        match self.step(&rests) {
            Step::Nothing(_) => self.step(&|_| false),
            step => step,
        }
    }

    fn step(&self, rests: &dyn Fn(Uuid) -> bool) -> Step {
        if self.is_open() {
            return Step::LookInto(self.asked);
        }
        if self.together && self.source(self.asked).is_none() {
            // This account has no way to know which cut the others see. What
            // keeps it from that file is what it should hear.
            return match self.states.contains_key(&self.asked) {
                false => Step::Play(self.asked),
                true => Step::Nothing(Unavailable::NotAllowed),
            };
        }
        let expected = self.expected();
        let state = |one: &TitleSource| {
            let known = self.states.get(&one.file).copied();
            known.unwrap_or_else(|| match &one.from {
                Some(from) if !from.enabled => State::Gone,
                // Whoever picks it by hand gets it tried.
                Some(from) if rests(from.id) && !self.means(one.file) => {
                    State::Offline
                }
                _ => State::Ready,
            })
        };
        let cuts = self.cuts(expected);
        let candidates = self.title.sources.iter().zip(cuts);
        let candidates = candidates.map(|(one, (edition, fit))| Candidate {
            id: one.file,
            edition,
            fit,
            place: match one.from.as_ref().map(|from| from.kind) {
                None => Place::Here,
                Some(Kind::Peer) => Place::Peer,
                Some(Kind::Xtream) => Place::Provider,
            },
            state: state(one),
            quality: one.quality,
            bit_rate: one.bit_rate,
            rank: one.from.as_ref().map_or(0, |from| from.position),
        });
        let candidates: Vec<_> = candidates.collect();
        let wish = Wish {
            // The expected one is what the cuts are counted from.
            edition: 0,
            source: Some(expected),
            preference: Preference::Local,
        };
        match choose(&candidates, &wish) {
            Choice::Play(file) => Step::Play(file),
            Choice::Ask { id, differs } => {
                let unknown = [expected, id].into_iter().find(|file| {
                    let is_open = |one: &&TitleSource| !one.timeline.measured;
                    differs.contains(&Difference::Unverified)
                        && !self.looked_into.contains(file)
                        && self.source(*file).as_ref().is_some_and(is_open)
                        && candidates.iter().any(|one| {
                            one.id == *file && one.state == State::Ready
                        })
                });
                match unknown {
                    Some(file) => Step::LookInto(file),
                    None if self.together => Step::Nothing(Unavailable::Gone),
                    None => Step::Offer {
                        file: id,
                        why: self.offer(expected, id, &differs),
                    },
                }
            }
            Choice::Nothing(why) => Step::Nothing(why),
        }
    }

    fn means(&self, file: Uuid) -> bool {
        self.is_meant && self.picked == Some(file)
    }

    /// Nothing came from a file.
    pub fn failed(&mut self, file: Uuid, why: Option<&SourceError>) {
        let state = match why {
            Some(SourceError::Busy) => State::Busy,
            Some(SourceError::Gone) => State::Gone,
            _ => State::Offline,
        };
        self.states.insert(file, state);
    }

    /// Somebody has looked into a file, and found this or nothing.
    pub fn found(&mut self, file: Uuid, facts: Option<&MediaFacts>) {
        self.looked_into.push(file);
        let mut all = self.title.sources.iter_mut();
        let one = all.find(|one| one.file == file);
        if let (Some(one), Some(facts)) = (one, facts) {
            one.learn(facts);
        }
    }

    /// The cut of every source, and how sure that is. The one that the viewer
    /// expects is number 0.
    fn cuts(&self, expected: Uuid) -> Vec<(u32, Fit)> {
        let first = self.source(expected);
        let first = first.map_or_else(Timeline::default, |one| one.timeline);
        let mut known = vec![first];
        let all = self.title.sources.iter().map(|one| {
            if one.file == expected {
                return (0, Fit::Same);
            }
            let mut fits = known.iter().zip(0..);
            let fit = fits.find_map(|(cut, number)| {
                let fit = cut.fit(&one.timeline);
                let is_another =
                    fit == Fit::Other || self.together && fit == Fit::Close;
                (!is_another).then_some((number, fit))
            });
            fit.unwrap_or_else(|| {
                known.push(one.timeline);
                (known.len() as u32 - 1, Fit::Same)
            })
        });
        all.collect()
    }

    /// Whether there is anything to choose.
    pub fn is_choice(&self) -> bool {
        self.title.sources.len() > 1
    }

    /// The file for a viewer who has no choice. An app can have asked for
    /// another one that is not for them.
    pub fn only(&self) -> Uuid {
        self.asked
    }

    /// The list for the viewer, with the cut that they expect first.
    pub fn list(&self, plays: Option<Uuid>) -> Vec<plan::TitleSource> {
        if !self.is_choice() {
            return Vec::new();
        }
        let cuts = self.cuts(self.expected());
        let several = cuts.iter().any(|(cut, _)| *cut != 0);
        let all = self.title.sources.iter().zip(&cuts);
        let mut all: Vec<_> = all
            .filter(|(_, (cut, _))| *cut == 0 || !self.together)
            .collect();
        all.sort_by_key(|(one, (cut, _))| {
            let rank = one.from.as_ref().map(|from| from.position);
            (*cut, rank)
        });
        let all = all.into_iter().map(|(one, _)| {
            let trouble = self.states.get(&one.file).copied();
            let is_off = one.from.as_ref().is_some_and(|from| !from.enabled);
            let trouble = trouble.or(is_off.then_some(State::Gone));
            plan::TitleSource {
                file: one.file,
                name: name(one).into(),
                cut: several.then(|| cut(&one.timeline)).flatten(),
                about: glance(
                    one.quality.height,
                    one.quality.hdr,
                    one.video.as_deref(),
                    one.bit_rate,
                ),
                plays: plays == Some(one.file),
                trouble: trouble.and_then(state).map(Into::into),
            }
        });
        all.collect()
    }

    /// A few words for a viewer who gets another file than they expect.
    pub fn stands_in(&self, plays: Uuid) -> Option<String> {
        let one = self.source(plays)?;
        let is_own = self.playing == Some(plays) && plays == self.asked;
        (plays != self.usual() && !is_own).then(|| match &one.from {
            Some(from) => format!("Plays from {}", from.name),
            None => "Plays from this server".into(),
        })
    }

    /// Where a cut goes on that is not the one its app is in. In that one the
    /// app knows better where it is.
    pub fn starts_at(&self, plays: Uuid) -> Option<f64> {
        let timeline = &self.source(plays)?.timeline;
        let playing = self.playing.and_then(|file| self.source(file));
        let goes_on = match playing {
            Some(playing) => {
                let fit = playing.timeline.fit(timeline);
                playing.file == plays || fit != Fit::Other
            }
            // An app that opens a title has the place in the cut that its
            // viewer watched last.
            None => {
                let last = self.stopped.first()?;
                !timeline.measured || is_of(last, timeline)
            }
        };
        if goes_on {
            return None;
        }
        let before = self.stopped.iter().find(|one| is_of(one, timeline));
        Some(before.map_or(0.0, |one| one.position))
    }

    /// Asks a viewer whether to play something else than they expect.
    fn offer(
        &self,
        expected: Uuid,
        file: Uuid,
        differs: &[Difference],
    ) -> String {
        let why = match self.source(expected) {
            Some(expected) => match &expected.from {
                Some(from) => {
                    format!("Nothing comes from {} right now.", from.name)
                }
                None => "The file on this server is not there.".into(),
            },
            None => "That file is no longer there.".into(),
        };
        let Some(other) = self.source(file) else {
            return why;
        };
        let who = match &other.from {
            Some(from) => format!("{} has", from.name),
            None => "This server has".into(),
        };
        let has = |what| differs.contains(&what);
        let what = if has(Difference::Edition) {
            let cut = cut(&other.timeline);
            match cut {
                Some(cut) => format!("another cut ({cut})"),
                None => "another cut".into(),
            }
        } else if has(Difference::Unverified) {
            "one that nobody has compared with it yet".into()
        } else {
            let about =
                glance(other.quality.height, other.quality.hdr, None, None);
            match about.as_str() {
                "" => "one with a smaller picture".into(),
                about => format!("it in {about}"),
            }
        };
        format!("{why} {who} {what}.")
    }
}

/// Whether somebody stopped in this cut. A position does not say which cut it
/// is from, except by how long that was.
fn is_of(stopped: &Stopped, timeline: &Timeline) -> bool {
    let length = Timeline {
        cut: timeline.cut,
        duration_ms: Some((stopped.duration * 1000.0).round() as u64),
        measured: true,
    };
    timeline.fit(&length) != Fit::Other
}

fn name(one: &TitleSource) -> &str {
    one.from.as_ref().map_or("This server", |from| &from.name)
}

/// `Director's cut, 1 h 56 min`.
fn cut(timeline: &Timeline) -> Option<String> {
    let length = timeline.duration_ms.map(|ms| {
        let minutes = (ms + 30_000) / 60_000;
        match (minutes / 60, minutes % 60) {
            (0, minutes) => format!("{minutes} min"),
            (hours, 0) => format!("{hours} h"),
            (hours, minutes) => format!("{hours} h {minutes} min"),
        }
    });
    let parts = [timeline.cut.map(Cut::label).map(str::to_owned), length];
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn state(state: State) -> Option<&'static str> {
    match state {
        State::Ready => None,
        State::Busy => Some("Every stream is in use"),
        State::Offline => Some("Does not answer"),
        State::Gone => Some("No longer has it"),
        State::NotAllowed => Some("Not for this account"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::database::repositories::title_sources::From;
    use ferrex_sources::choice::Quality;

    const HERE: Uuid = Uuid::from_u128(1);
    const OLIVE: Uuid = Uuid::from_u128(2);
    const BOB: Uuid = Uuid::from_u128(3);

    /// A file of `minutes`, `measured` or as its origin says.
    fn source(
        file: Uuid,
        from: Option<&str>,
        lines: u32,
        minutes: f64,
        measured: bool,
    ) -> TitleSource {
        TitleSource {
            file,
            path: "film.mkv".into(),
            from: from.map(|name| From {
                id: file,
                name: name.into(),
                kind: Kind::Xtream,
                position: 0,
                enabled: true,
            }),
            timeline: Timeline {
                cut: None,
                duration_ms: Some((minutes * 60_000.0) as u64),
                measured,
            },
            quality: Quality {
                height: Some(lines),
                hdr: false,
            },
            video: Some("hevc".into()),
            languages: Vec::new(),
            bit_rate: None,
        }
    }

    fn choosing(sources: Vec<TitleSource>, watched: Watched) -> Choosing {
        let plays = sources[0].file;
        let title = Title {
            id: Uuid::nil(),
            plays,
            sources,
        };
        Choosing::new(title, watched, plays, None, None)
    }

    const NEVER: fn(Uuid) -> bool = |_| false;

    #[test]
    fn an_equal_file_steps_in_once_both_are_known() {
        let mut one = choosing(
            vec![
                source(HERE, None, 1080, 117.0, true),
                source(OLIVE, Some("Olive"), 1080, 117.0, false),
            ],
            Watched::default(),
        );
        assert_eq!(one.next(NEVER), Step::Play(HERE));
        one.failed(HERE, None);
        assert_eq!(one.next(NEVER), Step::LookInto(OLIVE));
        let mut facts = MediaFacts {
            container: "matroska".into(),
            duration: Some(117.0 * 60.0 + 0.5),
            start: 0.0,
            bit_rate: None,
            video: vec![],
            audio: vec![],
            subtitles: vec![],
            fonts: 0,
        };
        one.found(OLIVE, Some(&facts));
        assert_eq!(one.next(NEVER), Step::Play(OLIVE));
        assert_eq!(one.stands_in(OLIVE).unwrap(), "Plays from Olive");
        assert_eq!(one.stands_in(HERE), None);
        // It turns out to be longer than its owner says.
        facts.duration = Some(131.0 * 60.0);
        one.looked_into.clear();
        one.found(OLIVE, Some(&facts));
        let Step::Offer { file, why } = one.next(NEVER) else {
            panic!("another cut must not play by itself");
        };
        assert_eq!(file, OLIVE);
        assert_eq!(
            why,
            "The file on this server is not there. Olive has another cut \
             (2 h 11 min)."
        );
    }

    #[test]
    fn a_file_that_nobody_can_look_into_is_only_offered() {
        let mut one = choosing(
            vec![
                source(OLIVE, Some("Olive"), 1080, 117.0, false),
                source(BOB, Some("Bob"), 1080, 117.0, false),
            ],
            Watched::default(),
        );
        assert_eq!(one.next(NEVER), Step::Play(OLIVE));
        // One that has just failed is not asked again at once, unless nothing
        // else can play.
        let rests = |origin| origin == OLIVE;
        assert_eq!(one.next(rests), Step::LookInto(BOB));
        let mut without = choosing(
            vec![
                source(OLIVE, Some("Olive"), 1080, 117.0, true),
                source(BOB, Some("Bob"), 1080, 117.0, true),
            ],
            Watched::default(),
        );
        without.failed(BOB, None);
        assert_eq!(without.next(rests), Step::Play(OLIVE));
        without.failed(OLIVE, None);
        let nothing = Step::Nothing(Unavailable::Offline);
        assert_eq!(without.next(rests), nothing);
        one.failed(OLIVE, Some(&SourceError::Unreachable));
        assert_eq!(one.next(NEVER), Step::LookInto(BOB));
        one.found(BOB, None);
        assert!(matches!(one.next(NEVER), Step::Offer { file: BOB, .. }));
        one.failed(BOB, Some(&SourceError::Busy));
        assert_eq!(one.next(NEVER), Step::Nothing(Unavailable::Busy));
    }

    #[test]
    fn a_smaller_picture_is_only_offered() {
        let mut one = choosing(
            vec![
                source(OLIVE, Some("Olive"), 2160, 117.0, true),
                source(BOB, Some("Bob"), 720, 117.0, true),
            ],
            Watched::default(),
        );
        one.failed(OLIVE, Some(&SourceError::Unreachable));
        let why = "Nothing comes from Olive right now. Bob has it in 720p.";
        let offer = Step::Offer {
            file: BOB,
            why: why.into(),
        };
        assert_eq!(one.next(NEVER), offer);
        let list = one.list(None);
        assert_eq!(list[0].trouble.as_deref(), Some("Does not answer"));
        assert_eq!(list[1].about, "720p · HEVC");
        assert_eq!(list[1].cut, None, "both are the same cut");
    }

    #[test]
    fn everybody_goes_on_in_the_cut_that_they_began() {
        let sources = || {
            vec![
                source(HERE, None, 1080, 131.0, true),
                source(OLIVE, Some("Olive"), 1080, 117.0, true),
            ]
        };
        let stopped = |minutes: f64| Stopped {
            position: 1800.0,
            duration: minutes * 60.0,
        };
        // They began with a provider's file, and then a longer one arrived.
        let watched = Watched {
            picked: None,
            stopped: vec![stopped(117.0)],
        };
        let one = choosing(sources(), watched.clone());
        assert_eq!(one.next(NEVER), Step::Play(OLIVE));
        assert_eq!(one.starts_at(OLIVE), None, "the app knows where");
        assert_eq!(one.starts_at(HERE), Some(0.0));
        let list = one.list(Some(OLIVE));
        assert_eq!(list[0].name, "Olive");
        assert!(list[0].plays && !list[1].plays);
        assert_eq!(list[1].cut.as_deref(), Some("2 h 11 min"));

        // Whoever picks the other one goes on where they were in that.
        let watched = Watched {
            picked: Some(HERE),
            stopped: vec![stopped(117.0), stopped(131.0)],
        };
        let one = choosing(sources(), watched);
        assert_eq!(one.next(NEVER), Step::Play(HERE));
        assert_eq!(one.starts_at(HERE), Some(1800.0));

        // A length that no file has says nothing.
        let watched = Watched {
            picked: None,
            stopped: vec![stopped(90.0)],
        };
        assert_eq!(choosing(sources(), watched).next(NEVER), Step::Play(HERE));
    }

    #[test]
    fn a_new_file_is_looked_into_before_anybody_goes_on() {
        let watched = Watched {
            picked: None,
            stopped: vec![Stopped {
                position: 1800.0,
                duration: 117.0 * 60.0,
            }],
        };
        // The one that has just arrived may well be the same cut.
        let sources = vec![
            source(HERE, None, 1080, 0.0, false),
            source(OLIVE, Some("Olive"), 1080, 117.0, true),
        ];
        let mut one = choosing(sources, watched);
        assert_eq!(one.next(NEVER), Step::LookInto(HERE));
        one.found(HERE, None);
        assert_eq!(one.next(NEVER), Step::Play(OLIVE));
        one.title.sources[0].timeline.duration_ms = Some(117 * 60_000);
        one.title.sources[0].timeline.measured = true;
        assert_eq!(one.next(NEVER), Step::Play(HERE));
    }

    #[test]
    fn what_somebody_picks_is_tried_whatever_happened_before() {
        let sources = vec![
            source(HERE, None, 1080, 117.0, true),
            source(OLIVE, Some("Olive"), 2160, 117.0, false),
        ];
        let title = Title {
            id: Uuid::nil(),
            plays: HERE,
            sources,
        };
        let pick = |file| {
            let title = title.clone();
            Choosing::new(title, Watched::default(), HERE, Some(file), None)
        };
        assert_eq!(pick(OLIVE).next(|_| true), Step::Play(OLIVE));
        // Nobody can pick a file of another title.
        assert_eq!(pick(BOB).next(NEVER), Step::Play(HERE));
    }

    #[test]
    fn who_may_not_have_a_file_gets_the_next_one_as_theirs() {
        let sources = vec![
            source(OLIVE, Some("Olive"), 720, 117.0, false),
            source(HERE, None, 1080, 117.0, true),
        ];
        // The title goes by Bob's file, which is not for everybody.
        let title = Title {
            id: Uuid::nil(),
            plays: BOB,
            sources,
        };
        let one = Choosing::new(title, Watched::default(), BOB, None, None);
        assert_eq!(one.next(NEVER), Step::Play(HERE));
        assert_eq!(one.only(), HERE);
    }

    #[test]
    fn nobody_is_taken_out_of_the_film_that_plays() {
        // Somebody watched Bob's longer cut on Monday. Today they are in the
        // middle of the usual one, and want another quality.
        let title = |sources: &[TitleSource]| Title {
            id: Uuid::nil(),
            plays: HERE,
            sources: sources.to_vec(),
        };
        let sources = [
            source(HERE, None, 1080, 117.0, true),
            source(OLIVE, Some("Olive"), 1080, 117.0, true),
            source(BOB, Some("Bob"), 1080, 131.0, true),
        ];
        let monday = || Watched {
            stopped: vec![Stopped {
                position: 600.0,
                duration: 131.0 * 60.0,
            }],
            picked: Some(BOB),
        };
        let again = |picked| {
            let playing = Some(HERE);
            Choosing::new(title(&sources), monday(), HERE, picked, playing)
        };
        let mut one = again(None);
        assert_eq!(one.next(NEVER), Step::Play(HERE));
        assert_eq!(one.starts_at(HERE), None);
        assert_eq!(one.stands_in(HERE), None);
        // What steps in goes on at the same place.
        one.failed(HERE, None);
        assert_eq!(one.next(NEVER), Step::Play(OLIVE));
        assert_eq!(one.starts_at(OLIVE), None);
        // A pick is meant for now. The app only knows where it is in the cut
        // that plays.
        let one = again(Some(BOB));
        assert_eq!(one.next(NEVER), Step::Play(BOB));
        assert_eq!(one.starts_at(BOB), Some(600.0));
        // The next time that they open it, Monday counts again.
        let one = Choosing::new(title(&sources), monday(), HERE, None, None);
        assert_eq!(one.next(NEVER), Step::Play(BOB));
    }

    #[test]
    fn whoever_watches_with_others_gets_their_cut() {
        let title = |sources: Vec<TitleSource>| Title {
            id: Uuid::nil(),
            plays: HERE,
            sources,
        };
        // The studio's logo is longer in Bob's file, and the others would
        // hear every sentence five seconds before or after.
        let sources = vec![
            source(HERE, None, 1080, 117.0, true),
            source(OLIVE, Some("Olive"), 1080, 117.0, true),
            source(BOB, Some("Bob"), 2160, 117.1, true),
        ];
        let mut one = Choosing::together(title(sources.clone()), HERE);
        assert_eq!(one.next(NEVER), Step::Play(HERE));
        one.failed(HERE, None);
        assert_eq!(one.next(NEVER), Step::Play(OLIVE));
        assert_eq!(one.starts_at(OLIVE), None);
        let listed: Vec<_> =
            one.list(Some(OLIVE)).iter().map(|one| one.file).collect();
        assert_eq!(listed, [HERE, OLIVE]);
        one.failed(OLIVE, None);
        assert_eq!(one.next(NEVER), Step::Nothing(Unavailable::Gone));
        // By themselves they could go on with Bob's.
        let mut alone = choosing(sources.clone(), Watched::default());
        alone.failed(HERE, None);
        alone.failed(OLIVE, None);
        assert_eq!(alone.next(NEVER), Step::Play(BOB));

        // This account may not have the file that the others watch.
        let mut one = Choosing::together(title(sources[1..].to_vec()), HERE);
        assert_eq!(one.next(NEVER), Step::Play(HERE), "to hear why not");
        one.failed(HERE, None);
        assert_eq!(one.next(NEVER), Step::Nothing(Unavailable::NotAllowed));
    }

    #[test]
    fn lengths_read_like_on_a_ticket() {
        let length = |minutes: f64, name| {
            cut(&Timeline {
                cut: name,
                duration_ms: Some((minutes * 60_000.0) as u64),
                measured: true,
            })
        };
        assert_eq!(length(42.0, None).unwrap(), "42 min");
        assert_eq!(length(120.2, None).unwrap(), "2 h");
        assert_eq!(
            length(116.6, Some(Cut::Directors)).unwrap(),
            "Director's cut, 1 h 57 min"
        );
    }
}
