//! Dialogue links are evidence of a repeated phrase, never a claim about
//! plot or causality. All statistics come from the clipped input.

use super::{
    Clip, Line, MAX_CLIPS, MAX_REEL_MS, MOMENT_MS, Played,
    text::{Phrase, adjacent, compact, normalize},
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};
use uuid::Uuid;

mod aliases;
mod exchange;
mod people;
mod recap;

const JUST_HEARD_MS: u64 = 15_000;
const SAME_SCENE_MS: u64 = 30_000;

// Only used for inferred topics. A viewer may explicitly follow any phrase.
static FILLER: LazyLock<BTreeSet<&str>> = LazyLock::new(|| {
    "about actually after again all already also always and another any
     anybody anyone anything are aren around ask away back bad because been
     before being believe better both but call can cannot care careful come coming
     could couldn course day did didn does doesn doing don down else enough
     even ever everybody everyone everything excuse feel find fine first for
     from gave get give given giving going good got great had happen happened happening has
     have haven hear hello help her here hey him his home how hurt into just
     keep know last leave let life like listen little look love made make
     makes man matter mean minute more morning much must need never nice
     nobody not nothing now off okay once one only other our out over people
     please really remember right run said same say saying second see she
     should shouldn some somebody someone something sorry stay still stop
     sure take talk tell than thank thanks that the their them
     then there these they thing things think this those thought time today
     told too trust understand very wait want was way welcome well went were
     what when where which who why will with won would wouldn wrong yeah yes
     you your yourself
     dear easy finally guess happen hope kind later maybe might mind miss next
     often once perhaps pretty probably promise promised quite rather sort
     sound stuff suddenly suppose true usually whatever while wish worry"
        .split_ascii_whitespace()
        .collect()
});

pub(super) fn meaningful(word: &str) -> bool {
    word.chars().nth(2).is_some() && !FILLER.contains(word)
}

/// A phrase or a run of four characters provides stronger evidence than
/// one shared word. All keys borrow their spelling from the played lines.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Topic<'a> {
    Word(&'a str),
    Named(&'a str, &'a str),
    Near(&'a str, &'a str),
    Pair(&'a str, &'a str),
    Run([&'a str; 4]),
}

impl<'a> Topic<'a> {
    /// A necessary word (or prefix of one) on the first line. Eliminate
    /// irrelevant captions before enumerating their word pairs.
    fn anchor(self) -> &'a str {
        match self {
            Self::Word(word)
            | Self::Pair(word, _)
            | Self::Named(word, _)
            | Self::Near(word, _) => word,
            Self::Run(words) => words[0],
        }
    }

    fn phrase(self) -> bool {
        !matches!(self, Self::Word(_))
    }

    fn strength(self) -> u8 {
        match self {
            Self::Word(_) => 1,
            Self::Near(..) => 2,
            Self::Named(..) | Self::Pair(..) | Self::Run(_) => 3,
        }
    }
}

/// Visit topics anchored on this line. A two-word phrase can straddle a
/// caption break. Cap work on unusually dense cues and keep the end index
/// so that a replay always contains the whole phrase.
fn topics<'a>(
    lines: &'a [Line],
    i: usize,
    mut visit: impl FnMut(Topic<'a>, usize),
) {
    if !lines[i].dialogue {
        return;
    }
    let mut last = None;
    let mut run = [""; 4];
    let mut words = lines[i].text.split_ascii_whitespace();
    for (index, word) in words.by_ref().take(48).enumerate() {
        if compact(word) {
            last = None;
            run.rotate_left(1);
            run[3] = word;
            if !run[0].is_empty() {
                visit(Topic::Run(run), i);
            }
            continue;
        }
        run = [""; 4];
        if !meaningful(word) {
            continue;
        }
        let name = lines[i].capitalized & (1 << index) != 0;
        if word.chars().nth(5).is_some() || name {
            visit(Topic::Word(word), i);
        }
        if let Some(prev) = last.replace(word)
            && prev != word
        {
            visit(Topic::Pair(prev, word), i);
        }
    }
    if let Some(prev) = last
        && !lines[i].ends_sentence
        && words.next().is_none()
        && let Some(next) = adjacent(lines, i)
        && next.dialogue
        && let Some(word) = next
            .text
            .split_ascii_whitespace()
            .take_while(|s| !compact(s))
            .find(|s| meaningful(s))
        && prev != word
    {
        visit(Topic::Pair(prev, word), i + 1);
    }
}

/// Include a little more lead-in than follow-through. Move an outer cut
/// inward when it would interrupt a neighboring line. Never expand across
/// a seek, a source change, or the current playhead.
fn excerpt(
    part: &Played,
    first: usize,
    last: usize,
    budget: u64,
) -> Option<Clip> {
    let lines = &part.lines;
    let begin = lines[first].start_ms;
    let end = lines[last].end_ms;
    let room = budget.checked_sub(end - begin)?;
    let mut start_ms =
        begin.saturating_sub(room * 3 / 5).max(part.clip.start_ms);
    let mut end_ms = start_ms.saturating_add(budget).min(part.clip.end_ms);
    start_ms = end_ms.saturating_sub(budget).max(part.clip.start_ms);
    let left = lines.partition_point(|cue| cue.start_ms < start_ms);
    if left > 0 {
        start_ms = start_ms.max(lines[left - 1].end_ms.min(begin));
    }
    let right = lines.partition_point(|cue| cue.start_ms < end_ms);
    if right > 0 && lines[right - 1].end_ms > end_ms {
        end_ms = lines[right - 1].start_ms.max(end);
    }
    Some(Clip {
        file: part.clip.file,
        start_ms,
        end_ms,
    })
}

pub(super) fn earlier(
    file: Uuid,
    current: Uuid,
    position: u64,
    end: u64,
) -> bool {
    file != current || position.saturating_sub(end) >= SAME_SCENE_MS
}

/// For pairs of words only, permit simple English inflections. Never
/// turn a stem into a searchable name or a label shown to the viewer.
fn root(word: &str) -> &str {
    if !word.is_ascii() || word.len() < 5 {
        return word;
    }
    for suffix in ["ing", "ed", "s"] {
        if let Some(stem) = word.strip_suffix(suffix)
            && stem.len() >= 4
            && !(suffix == "s" && stem.ends_with(['s', 'u', 'i']))
        {
            return stem;
        }
    }
    word
}

/// Ignore filler, temporal expressions, inflections and location
/// prepositions when looking for independent corroboration.
pub(super) fn details<'a>(words: &[&'a str]) -> BTreeSet<&'a str> {
    words
        .iter()
        .copied()
        .filter(|w| meaningful(w) && !temporal(w) && !number(w))
        .map(root)
        .filter(|w| {
            meaningful(w)
                && !temporal(w)
                && !number(w)
                && !matches!(
                    *w,
                    "under"
                        | "above"
                        | "below"
                        | "beside"
                        | "behind"
                        | "inside"
                        | "outside"
                        | "between"
                        | "across"
                        | "through"
                        | "without"
                        | "against"
                        | "around"
                )
        })
        .collect()
}

fn clue_word(word: &str) -> bool {
    meaningful(word)
        || (word.len() == 2 && word.bytes().any(|c| c.is_ascii_digit()))
}

// A time expression like "Friday night" repeats across unrelated
// conversations. Keep dates as modifiers of a more distinctive clue.
pub(super) fn temporal(word: &str) -> bool {
    matches!(
        word,
        "monday"
            | "tuesday"
            | "wednesday"
            | "thursday"
            | "friday"
            | "saturday"
            | "sunday"
            | "january"
            | "february"
            | "march"
            | "april"
            | "may"
            | "june"
            | "july"
            | "august"
            | "september"
            | "october"
            | "november"
            | "december"
            | "tonight"
            | "tomorrow"
            | "yesterday"
            | "afternoon"
            | "evening"
            | "noon"
            | "midnight"
            | "night"
            | "nights"
            | "seconds"
            | "minutes"
            | "hour"
            | "hours"
            | "days"
            | "week"
            | "weeks"
            | "weekend"
            | "month"
            | "months"
            | "year"
            | "years"
    )
}

pub(super) fn number(word: &str) -> bool {
    matches!(
        word,
        "two"
            | "three"
            | "four"
            | "five"
            | "six"
            | "seven"
            | "eight"
            | "nine"
            | "ten"
            | "eleven"
            | "twelve"
            | "twenty"
            | "thirty"
            | "half"
            | "few"
            | "several"
            | "couple"
    ) || word.bytes().all(|c| c.is_ascii_digit())
}

fn time_expression(a: &str, b: &str) -> bool {
    temporal(a) && (temporal(b) || number(b)) || temporal(b) && number(a)
}

pub(super) fn identifier(word: &str) -> bool {
    word.bytes().any(|c| c.is_ascii_digit())
        && word.bytes().any(|c| c.is_ascii_alphabetic())
}

fn title(word: &str) -> bool {
    matches!(
        word,
        "mr" | "mrs"
            | "ms"
            | "dr"
            | "miss"
            | "professor"
            | "captain"
            | "chief"
            | "officer"
            | "detective"
            | "inspector"
            | "sergeant"
            | "doctor"
            | "judge"
            | "queen"
            | "king"
            | "sir"
            | "lady"
    )
}

#[derive(Clone, Copy)]
struct Term<'a> {
    word: &'a str,
    stem: &'a str,
    capital: bool,
    indefinite: bool,
    at: usize,
}

/// A shared name or alphanumeric identifier can stand on its own. For
/// ordinary words require two clues. A nearby pair can reverse order or
/// change inflection, and a literal phrase can cross one caption break.
/// Keep a capitalized full name distinct from a literal description.
fn clues<'a>(
    lines: &'a [Line],
    i: usize,
    recent: bool,
    mut visit: impl FnMut(Topic<'a>, usize),
) {
    let line = &lines[i];
    if !line.dialogue {
        return;
    }
    let mut previous: [Option<Term<'a>>; 4] = [None; 4];
    let mut significant = 0;
    let mut initial = None;
    let mut run = [""; 4];
    let mut words = line.text.split_ascii_whitespace();
    let mut before = "";
    for (at, word) in words.by_ref().take(48).enumerate() {
        let capital = line.capitalized & (1 << at) != 0;
        let after_modifier = title(before) || !meaningful(before);
        let indefinite = matches!(before, "a" | "an" | "any" | "some");
        before = word;
        if compact(word) {
            previous = [None; 4];
            run.rotate_left(1);
            run[3] = word;
            if !run[0].is_empty() {
                visit(Topic::Run(run), i);
            }
            continue;
        }
        run = [""; 4];
        if !clue_word(word)
            || (recent && line.addressed & (1 << at) != 0)
            || (capital
                && title(word)
                && line.capitalized & (1 << (at + 1)) != 0)
        {
            continue;
        }
        significant += 1;
        if identifier(word) {
            visit(Topic::Word(word), i);
        } else if capital
            && !temporal(word)
            && line.capitalized & (1 << (at + 1)) == 0
            && (at == 0
                || after_modifier
                || line.capitalized & (1 << (at - 1)) == 0)
        {
            // People routinely call each other by name. A question about
            // the person or an isolated name is stronger than a greeting.
            if recent && (at == 0 || !line.question) {
                initial = Some(word);
            } else {
                visit(Topic::Word(word), i);
            }
        }
        let stem = root(word);
        for (distance, term) in previous.into_iter().flatten().enumerate() {
            if term.word == word
                || time_expression(term.word, word)
                || (recent && term.indefinite && !capital)
            {
                continue;
            }
            let name = term.capital && capital && term.at + 1 == at;
            if distance == 0 {
                visit(
                    if name {
                        Topic::Named(term.word, word)
                    } else {
                        Topic::Pair(term.word, word)
                    },
                    i,
                );
            }
            if name || at - term.at > 12 {
                continue;
            }
            let prior = term.stem;
            // The English filler list won't recognize function words
            // in many languages. Let two substantial clues span them.
            // Count characters so multi-byte letters are treated alike.
            let strong_pair = || {
                let a = prior.chars().take(6).count();
                let b = stem.chars().take(6).count();
                a + b >= 10
            };
            if prior != stem && (distance < 2 || strong_pair()) {
                visit(Topic::Near(prior.min(stem), prior.max(stem)), i);
            }
        }
        previous.rotate_right(1);
        previous[0] = Some(Term {
            word,
            stem,
            capital,
            at,
            indefinite,
        });
    }
    if significant == 1
        && let Some(word) = initial
    {
        visit(Topic::Word(word), i);
    }
    if let Some(term) = previous[0]
        && !line.ends_sentence
        && words.next().is_none()
        && let Some(next) = adjacent(lines, i)
        && next.dialogue
        && let Some((at, word)) = next
            .text
            .split_ascii_whitespace()
            .take(48)
            .enumerate()
            .take_while(|(_, word)| !compact(word))
            .find(|(_, word)| clue_word(word))
        && !(recent && next.addressed & (1 << at) != 0)
        && word != term.word
        && !time_expression(term.word, word)
    {
        let name = term.capital && next.capitalized & (1 << at) != 0;
        visit(
            if name {
                Topic::Named(term.word, word)
            } else {
                Topic::Pair(term.word, word)
            },
            i + 1,
        );
    }
}

#[derive(Default)]
struct Matches {
    heard_ms: u64,
    count: usize,
    first: Option<Uuid>,
    across_files: bool,
}

impl Matches {
    fn record(&mut self, file: Uuid) {
        self.count += 1;
        self.across_files |= *self.first.get_or_insert(file) != file;
    }
}

pub(super) fn recent(
    lines: &[Line],
    position: u64,
) -> impl Iterator<Item = (usize, &Line)> {
    lines
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, line)| line.dialogue)
        .take(3)
        .filter(move |(_, line)| {
            position.saturating_sub(line.end_ms) <= JUST_HEARD_MS
        })
}

/// Choose a repeated topic from the past few lines. Never fall back to a
/// random nearby scene. An isolated common term is weak evidence.
fn infer(seen: &[Played], current: Uuid, position: u64) -> Option<Topic<'_>> {
    let now = seen.last().filter(|part| part.clip.file == current)?;
    let mut choices = BTreeMap::new();
    for (i, line) in recent(&now.lines, position) {
        clues(&now.lines, i, true, |topic, _| {
            choices.entry(topic).or_insert(Matches {
                heard_ms: line.end_ms,
                ..Default::default()
            });
        });
    }
    // A phrase on the latest line outranks every single word or older
    // phrase. Look for it first so a very common word in the previous
    // exchange cannot force us to enumerate pairs across the whole season.
    // Keep ties in the same pass, including overlaps on the caption track.
    if let Some(latest) = choices
        .iter()
        .filter_map(|(topic, found)| topic.phrase().then_some(found.heard_ms))
        .max()
    {
        let (first, rest) = choices.into_iter().partition(|(topic, found)| {
            topic.phrase() && found.heard_ms == latest
        });
        return strongest(seen, current, position, first)
            .or_else(|| strongest(seen, current, position, rest));
    }
    strongest(seen, current, position, choices)
}

fn strongest<'a>(
    seen: &'a [Played],
    current: Uuid,
    position: u64,
    mut choices: BTreeMap<Topic<'a>, Matches>,
) -> Option<Topic<'a>> {
    if choices.is_empty() {
        return None;
    }
    let anchors = choices
        .keys()
        .map(|topic| topic.anchor())
        .collect::<BTreeSet<_>>();
    // A literal prefix check is enough to rule out the common case of
    // one or two possible anchors. The full tokenizer still decides hits.
    let anchors_present = |text: &str| {
        if anchors.len() <= 2 {
            return anchors.iter().any(|&word| text.contains(word));
        }
        text.split_ascii_whitespace().take(48).any(|word| {
            let stem = root(word);
            anchors.contains(word) || stem != word && anchors.contains(stem)
        })
    };
    for part in seen {
        let lines = &part.lines;
        for (i, line) in lines.iter().enumerate() {
            if !line.dialogue
                || !earlier(part.clip.file, current, position, line.end_ms)
                || !anchors_present(&line.text)
            {
                continue;
            }
            clues(lines, i, false, |topic, last| {
                let end = lines[last].end_ms;
                if let Some(found) = choices.get_mut(&topic)
                    && earlier(part.clip.file, current, position, end)
                    && end - line.start_ms <= MOMENT_MS
                {
                    found.record(part.clip.file);
                }
            });
        }
    }
    choices
        .into_iter()
        // A name common across several episodes gives little reason to
        // choose any one of those conversations.
        .filter(|(topic, found)| {
            found.count > 0
                && (topic.phrase() || !found.across_files && found.count <= 6)
        })
        // If the same phrase occurs in several earlier episodes, a
        // second pair in the same line can identify the specific scene.
        .max_by_key(|(topic, found)| {
            (
                topic.phrase(),
                found.heard_ms,
                !found.across_files,
                topic.strength(),
                Reverse(found.count),
            )
        })
        .map(|(topic, _)| topic)
}

/// Fold repeated mentions into a continuous replay inside a single played
/// span. Limit the size of a run so even a densely repeated search can page.
fn append(clips: &mut Vec<Clip>, mut clip: Clip) {
    if let Some(last) = clips.last_mut()
        && last.file == clip.file
        && clip.start_ms < last.end_ms
    {
        if clip.end_ms <= last.end_ms {
            return;
        }
        if clip.end_ms - last.start_ms <= 2 * MOMENT_MS {
            last.end_ms = clip.end_ms;
            return;
        }
        clip.start_ms = last.end_ms;
    }
    clips.push(clip);
}

pub(super) fn thread(
    seen: &[Played],
    current: Uuid,
    position: u64,
    query: &str,
) -> Vec<Clip> {
    let (normalized, ..) = normalize(query);
    let phrase = Phrase::new(&normalized);
    let topic = query
        .trim()
        .is_empty()
        .then(|| infer(seen, current, position))
        .flatten();
    mentions(seen, current, position, phrase, topic).clips
}

/// Keep the actual matching words separate from the lead-in and tail of
/// the replay. Only the personal pause display needs their provenance.
#[derive(Default)]
pub(super) struct Moments<'a> {
    pub(super) clips: Vec<Clip>,
    pub(super) source: Option<(&'a Played, &'a [Line])>,
}

impl<'a> Moments<'a> {
    fn one(clip: Clip, part: &'a Played, first: usize, last: usize) -> Self {
        Self {
            clips: vec![clip],
            source: Some((part, &part.lines[first..=last])),
        }
    }
}

fn mentions<'a>(
    seen: &'a [Played],
    current: Uuid,
    position: u64,
    phrase: Option<Phrase<'_>>,
    topic: Option<Topic<'_>>,
) -> Moments<'a> {
    let mut found = Moments::default();
    if phrase.is_none() && topic.is_none() {
        return found;
    }

    for part in seen {
        let lines = &part.lines;
        let mut add = |i, last| {
            if let Some(clip) = excerpt(part, i, last, MOMENT_MS) {
                if found.source.is_none() && topic.is_some() {
                    found.source = Some((part, &lines[i..=last]));
                }
                append(&mut found.clips, clip);
            }
        };
        if let Some(phrase) = &phrase {
            phrase.matches(lines, add);
        } else if let Some(target) = topic {
            for i in 0..lines.len() {
                if !lines[i].text.contains(target.anchor()) {
                    continue;
                }
                let mut found = false;
                clues(lines, i, false, |candidate, end| {
                    if !found
                        && target == candidate
                        && earlier(
                            part.clip.file,
                            current,
                            position,
                            lines[end].end_ms,
                        )
                    {
                        add(i, end);
                        found = true;
                    }
                });
            }
        }
    }
    found
}

pub(super) fn callback(
    seen: &[Played],
    current: Uuid,
    position: u64,
) -> Vec<Clip> {
    if let Some(answer) = people::answer(seen, current, position) {
        return answer.clips;
    }
    let topic = infer(seen, current, position);
    by_topic(seen, current, position, topic, || {
        mentions(seen, current, position, None, topic)
    })
    .clips
}

/// A blank thread and an inferred callback use the same topic and earlier
/// mentions. Test the first page before narrowing it to the callback.
pub(super) fn on_pause(
    seen: &[Played],
    current: Uuid,
    position: u64,
) -> (Moments<'_>, bool) {
    let topic = infer(seen, current, position);
    let all = mentions(seen, current, position, None, topic);
    // Every merged mention is at most two moments, well within one page.
    let can_follow = all.clips.iter().any(super::playable);
    let callback = people::answer(seen, current, position)
        .unwrap_or_else(|| by_topic(seen, current, position, topic, || all));
    (callback, can_follow)
}

fn by_topic<'a>(
    seen: &'a [Played],
    current: Uuid,
    position: u64,
    topic: Option<Topic<'_>>,
    mentions: impl FnOnce() -> Moments<'a>,
) -> Moments<'a> {
    if topic.is_none_or(|clue| !clue.phrase())
        && let Some(setup) = exchange::setup(seen, current, position)
    {
        return setup;
    }
    let Some(topic) = topic else {
        return Moments::default();
    };
    let mut result = mentions();
    let clips = &mut result.clips;
    // Two unrelated mentions in one film are as ambiguous as a name
    // heard in different episodes. Literal searches still return both.
    if matches!(topic, Topic::Word(word) if !identifier(word))
        && clips.len() > 1
    {
        return Moments::default();
    }
    if let [direct] = clips.as_slice()
        && let Some(prior) = aliases::introduction(seen, *direct, topic)
    {
        clips.insert(0, prior);
    }
    if clips.len() > 2 {
        clips.drain(1..clips.len() - 1);
    }
    result
}

// The renderer can play individual 100 ms cuts in deliberate edits. A
// seek sample that short on its own would look like a failed reminder.
const MIN_REMINDER_MS: u64 = 1_000;

pub(super) fn personal_recap(seen: &[Played]) -> Vec<Clip> {
    let Some((through, focus)) = recap::focus(seen) else {
        return Vec::new();
    };
    let mut clips = vec![focus];
    if let Some(setup) = recap::lead_in(through, focus) {
        clips.push(setup);
        // Preserve an established chain inside a film. Don't infer a
        // connection from the mere order of the episodes.
        if setup.file == focus.file {
            let start = through
                .iter()
                .rposition(|p| p.clip.file != focus.file)
                .map_or(0, |i| i + 1);
            recap::extend(&through[start..], focus, setup, 3, &mut clips);
            clips.retain(|c| c.end_ms - c.start_ms >= MIN_REMINDER_MS);
        }
        clips.reverse();
    }
    clips
}

/// A single continuous reminder is enough. Only search older material
/// for a matching exchange when the viewer actually asks for playback.
pub(super) fn can_recap(seen: &[Played]) -> bool {
    recap::focus(seen).is_some()
}

/// Trace recurring dialogue back from the last lines of each recent file.
/// If there is no connection, use the last heard line or a short played
/// tail for a file with no usable dialogue. Reserve the ending of the most
/// recent file, which is where the viewer will return.
pub(super) fn recap(seen: &[Played]) -> Vec<Clip> {
    let files: Vec<_> = seen
        .chunk_by(|a, b| a.clip.file == b.clip.file)
        .rev()
        .take(MAX_CLIPS)
        .collect();
    if files.is_empty() {
        return Vec::new();
    }
    let two = files.len() <= MAX_CLIPS / 2;
    let slots = files.len() * if two { 2 } else { 1 };
    let budget = (MAX_REEL_MS / slots as u64).min(MOMENT_MS);
    // For a single film or a short run of episodes there is room to
    // follow more than one connection. Reserve the ending of each file.
    let extra = ((MAX_REEL_MS / MOMENT_MS) as usize / files.len())
        .min(5)
        .saturating_sub(2);
    let mut later = BTreeMap::new();
    let mut clips = Vec::new();
    for file in files {
        let last = file[file.len() - 1].clip;
        let mut tail = None;
        let mut setup = None;
        let mut strength = 0;
        let mut lines_left = 32usize;
        for part in file.iter().rev() {
            let lines = &part.lines;
            for (i, line) in lines.iter().enumerate().rev() {
                if !line.dialogue {
                    continue;
                }
                if tail.is_none() {
                    tail = excerpt(part, i, i, budget);
                }
                topics(lines, i, |topic, end| {
                    let score = 1 + u8::from(topic.phrase());
                    if score > strength
                        && let Some(&(source, at)) = later.get(&topic)
                        && earlier(last.file, source, at, lines[end].end_ms)
                        && let Some(clip) = excerpt(part, i, end, budget)
                        && (!two
                            || tail.is_none_or(|t| clip.end_ms <= t.start_ms))
                    {
                        strength = score;
                        setup = Some(clip);
                    }
                    if lines_left > 0 {
                        later
                            .entry(topic)
                            .or_insert((last.file, line.start_ms));
                    }
                });
                lines_left = lines_left.saturating_sub(1);
            }
        }
        let tail = tail.unwrap_or_else(|| {
            // A brief seek preview can be the newest span in a silent
            // film. Prefer a substantial prior tail over a flash, never
            // bridge the gap or infer that a whole chapter was watched.
            let end = file
                .iter()
                .rev()
                .map(|part| part.clip)
                .find(|clip| clip.end_ms - clip.start_ms >= 2_000)
                .unwrap_or(last);
            Clip {
                start_ms: end.end_ms.saturating_sub(budget).max(end.start_ms),
                ..end
            }
        });
        if two {
            clips.push(tail);
            if let Some(clip) = setup {
                clips.push(clip);
                recap::extend(file, tail, clip, extra, &mut clips);
            }
        } else if clips.is_empty() {
            clips.push(tail);
        } else {
            clips.push(setup.unwrap_or(tail));
        }
    }
    clips.reverse();
    clips
}
