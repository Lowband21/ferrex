//! Original, synthetic dialogue with a labelled setup and a decoy.
//! This measures one retrieval task. It does not rate editorial quality.
use super::*;

fn span(file: u128, start_ms: u64, end_ms: u64, text: &str) -> Span {
    Span {
        file: Uuid::from_u128(file),
        start_ms: 0,
        end_ms: 60_000,
        cues: vec![Cue {
            start_ms,
            end_ms,
            text: text.to_owned(),
        }],
    }
}

fn exchange(file: u128, text: &str) -> Span {
    let turns = text.split('|').collect::<Vec<_>>();
    assert!((2..=3).contains(&turns.len()));
    let mut scene = span(file, 0, 1, "");
    scene.cues.clear();
    let end = if file == 3 { 14_000 } else { 12_000 };
    for (index, turn) in turns.iter().enumerate() {
        assert!(!turn.trim().is_empty());
        let at = end - 2_000 * (turns.len() - index) as u64;
        scene.cues.push(Cue {
            start_ms: at,
            end_ms: at + 2_000,
            text: turn.to_string(),
        });
    }
    scene
}

#[derive(Clone, Copy, Debug)]
struct Scores {
    offered: usize,
    setups: usize,
    correct: usize,
    quiet: usize,
    searches: Searches,
    automatic: usize,
    linked: usize,
}

/// The fixtures label an earlier setup, if any. They can disprove
/// a cross-episode cut or an interrupted exchange. They cannot tell
/// whether a viewer felt caught up.
fn recap_before(input: &[Span]) -> Option<Clip> {
    let current = input.last().unwrap();
    let mut reel =
        personal_preview(input, current.file, 15_000, Mode::Recap).unwrap();
    let focus = reel.clips.pop().unwrap();
    assert_eq!(focus.file, current.file);
    assert!(focus.start_ms <= current.cues[0].start_ms);
    assert!(focus.end_ms >= current.cues.last().unwrap().end_ms);
    assert!(reel.clips.len() <= 1);
    reel.clips.pop()
}

fn score_cut(
    before: Option<Clip>,
    target: Option<&Span>,
    suite: &str,
    row: usize,
) -> usize {
    let Some(lead) = before else {
        return 0;
    };
    assert!(
        target.is_some_and(|part| {
            part.file == lead.file
                && lead.start_ms <= part.cues[0].start_ms
                && lead.end_ms >= part.cues.last().unwrap().end_ms
        }),
        "unexpected recap cut in {suite}, row {row}"
    );
    eprintln!("Story recap {suite} row {row}");
    1
}

/// Score the unsolicited subset separately. A correct retrieval is a
/// necessary condition for an offer, not a judgement of its usefulness.
/// Treat each synthetic source as a separate episode, in input order.
fn quotes_on_pause(input: &[Span], p: Pause) -> bool {
    use crate::api::types::story::{StoryContext, StoryDialogue, StoryQuote};

    if !p.earlier_adds_detail {
        return false;
    }
    let episode = |file| {
        let at = input.iter().position(|s| s.file == file).unwrap();
        Some(u16::try_from(at + 1).unwrap())
    };
    let quote = |q: Quote| StoryQuote {
        source_ms: q.start_ms,
        season: Some(1),
        episode: episode(q.file),
        text: q.text,
    };
    recommended_thread(&StoryContext {
        season: Some(1),
        episode: episode(input.last().unwrap().file),
        dialogue: StoryDialogue::Available,
        line: p.line.map(quote),
        earlier: p.earlier.map(quote),
        authored: false,
        callback: p.callback,
        recap: p.recap,
        thread: p.thread,
        can_search: p.can_search,
        earlier_unavailable: false,
        suggestions: p.suggestions,
        threads: p.threads,
        pause_thread: None,
        recent_ms: p.recent_ms,
        can_include_earlier: false,
        can_recap_movie: false,
        includes_earlier: false,
    })
    .is_some()
}

#[test]
fn a_repeated_object_alone_does_not_justify_a_prompt() {
    let earlier = span(
        1,
        4_000,
        7_000,
        "Hide the silver whistle behind the portrait in the library.",
    );
    for (line, expected) in [
        ("A silver whistle will cost you three pounds.", false),
        ("Someone bought a silver whistle yesterday.", false),
        ("Who brought the silver whistle into the library?", true),
    ] {
        let here = span(2, 12_000, 14_000, line);
        let file = here.file;
        let input = [earlier.clone(), here];
        let answer = pause(&input, file, 15_000);
        assert_eq!(quotes_on_pause(&input, answer), expected);
    }
}

/// Track optional searches separately from automatic answers. Credit
/// a search only if one offered word plays the entire labelled exchange
/// with no unrelated earlier exchange. This is an upper bound. A viewer
/// can pick a different word or decline the search altogether.
#[derive(Default, Clone, Copy, Debug)]
struct Searches {
    shown: usize,
    first: usize,
    reached: usize,
}

impl Searches {
    fn check(&mut self, input: &[Span], target: Option<&Span>) {
        let here = input.last().unwrap().file;
        let miss =
            personal_preview(input, here, 15_000, Mode::Callback).unwrap_err();
        let Some(options) = miss.suggestions else {
            return;
        };
        assert_eq!(miss.reason, StoryMiss::NoMatch);
        assert!(options.valid());
        assert!((1..=3).contains(&options.phrases.len()));
        self.shown += 1;
        let mut reached = false;
        for (rank, query) in options.phrases.into_iter().enumerate() {
            let mode = Mode::Thread {
                query: &query,
                offset: 0,
            };
            let replay = plan(input, here, 15_000, mode);
            assert!(replay.clips.iter().any(|c| c.file != here));
            assert!(replay.clips.iter().any(|c| c.file == here));
            if let Some(target) = target {
                let mut prior = replay.clips.iter().filter(|c| c.file != here);
                let found = prior.next().is_some_and(|clip| {
                    clip.file == target.file
                        && clip.start_ms <= target.cues[0].start_ms
                        && clip.end_ms >= target.cues.last().unwrap().end_ms
                }) && prior.next().is_none();
                self.first += usize::from(found && rank == 0);
                reached |= found;
            }
        }
        self.reached += usize::from(reached);
    }
}

fn evaluate(suite: &str, corpus: &str) -> Scores {
    let mut searches = Searches::default();
    let mut automatic = 0;
    let mut linked = 0;
    let mut correct = 0;
    let mut setups = 0;
    let mut missed = vec![];
    let mut incorrect = vec![];
    let mut quiet = 0;
    let mut cases = 0;
    let began = std::time::Instant::now();
    for (index, row) in corpus.lines().enumerate() {
        if row.starts_with('#') || row.is_empty() {
            continue;
        }
        let mut columns = row.split('\t');
        let expected = match columns.next().unwrap() {
            "0" => false,
            "1" => true,
            _ => panic!("invalid label on row {}", index + 1),
        };
        let mut scene = |file, lo, hi| {
            let words = columns.next().unwrap();
            if suite == "exchanges" {
                exchange(file, words)
            } else {
                span(file, lo, hi, words)
            }
        };
        let mut setup = scene(1, 9_000, 11_000);
        let other = scene(2, 7_000, 9_000);
        let mut latest = scene(3, 12_000, 14_000);
        assert!(columns.next().is_none());
        latest.end_ms = 15_000;
        let here = latest.file;
        let input = [setup.clone(), other.clone(), latest.clone()];
        let result = plan(&input, here, 15_000, Mode::Callback);
        let hint = pause(&input, here, 15_000);
        assert_eq!(hint.callback.is_none(), !result.clips.is_empty());
        assert_eq!(
            hint.earlier.as_ref().map(|q| q.file),
            result.clips.first().map(|c| c.file),
            "pause quote on row {}",
            index + 1
        );
        // The distractor may have happened before or after the setup.
        // An answer only counts when both orderings return the right scene.
        let reversed = [other.clone(), setup.clone(), latest.clone()];
        let swapped = plan(&reversed, here, 15_000, Mode::Callback);
        let lead = recap_before(&input);
        assert_eq!(lead, recap_before(&reversed));
        linked += score_cut(lead, expected.then_some(&setup), suite, index + 1);
        let shown = quotes_on_pause(&input, hint.clone());
        assert_eq!(
            shown,
            quotes_on_pause(&reversed, pause(&reversed, here, 15_000)),
            "unstable suggestion in {suite}, row {}",
            index + 1
        );
        let before = correct;
        cases += 1;
        setups += usize::from(expected);
        if result.clips.is_empty() && swapped.clips.is_empty() {
            searches.check(&input, expected.then_some(&setup));
            if expected {
                missed.push(index + 1);
            } else {
                quiet += 1;
            }
        } else if expected
            && result == swapped
            && result.clips.len() == 1
            && result.clips[0].file == setup.file
            && result.clips[0].start_ms <= setup.cues[0].start_ms
            && result.clips[0].end_ms >= setup.cues.last().unwrap().end_ms
        {
            correct += 1;
        } else {
            incorrect.push(index + 1);
        }
        if shown {
            assert_eq!(correct, before + 1, "{suite} row {}", index + 1);
            eprintln!("Story quote {suite} row {}", index + 1);
            automatic += 1;
        }
        // A fabricated future that exactly quotes both candidates, and an
        // apparent perfect hit crossing a skip, must never change selection.
        latest.end_ms = 60_000;
        for prior in [&setup, &other] {
            latest.cues.push(Cue {
                start_ms: 14_500,
                end_ms: 15_001,
                text: prior.cues[0].text.clone(),
            });
            latest.cues.push(Cue {
                start_ms: 25_000,
                end_ms: 26_000,
                text: prior.cues[0].text.clone(),
            });
        }
        setup.cues.push(Cue {
            start_ms: 59_999,
            end_ms: 61_000,
            text: latest.cues[0].text.clone(),
        });
        let changed = [setup, other, latest];
        assert_eq!(
            pause(&changed, here, 15_000),
            hint,
            "pause evidence on row {}",
            index + 1
        );
        assert_eq!(
            plan(&changed, here, 15_000, Mode::Callback),
            result,
            "row {}",
            index + 1
        );
        if result.clips.is_empty() {
            assert_eq!(
                personal_preview(&changed, here, 15_000, Mode::Callback),
                personal_preview(&input, here, 15_000, Mode::Callback),
                "miss reason or suggestions on row {}",
                index + 1
            );
        }
        assert_eq!(
            threads(&input, here, 15_000),
            threads(&changed, here, 15_000),
            "row {}",
            index + 1
        );
    }
    let offered = correct + incorrect.len();
    assert!(
        cases >= 100 && setups >= 40 && cases - setups >= 40 && offered > 0
    );
    if suite == "exchanges" {
        assert_eq!((cases, setups), (100, 50));
    }
    eprintln!(
        "Story {suite} cases={cases} setups={setups} offered={offered} correct={correct} quiet={quiet} wrong={} missed={} precision={:.1}% recall={:.1}% elapsed={:?}",
        incorrect.len(),
        missed.len(),
        correct as f64 * 100. / offered as f64,
        correct as f64 * 100. / setups as f64,
        began.elapsed()
    );
    eprintln!(
        "Story {suite} incorrect rows {incorrect:?}, missed rows {missed:?}"
    );
    Scores {
        offered,
        setups,
        correct,
        quiet,
        searches,
        automatic,
        linked,
    }
}

/// Exercise the maximum request in a development slot. The timings are
/// informational. They include normalization and planning, with no I/O.
#[test]
#[ignore = "full-size synthetic planning measurement"]
fn selection_at_evidence_limits() {
    let per = MAX_CUES / MAX_FILES;
    let mut bytes = 0;
    let mut input = Vec::new();
    for number in 1..=MAX_FILES {
        let mut part = span(number as u128, 0, 1, "");
        part.end_ms = per as u64 * 2_000;
        part.cues.clear();
        for i in 0..per {
            let start = i as u64 * 2_000;
            let text = if i == per - 1 && (number == 2 || number == MAX_FILES) {
                "Where did you leave the copper locket?".to_owned()
            } else {
                format!(
                    "We took station {number} to the old trailhead for inspection {i}. The ferry only runs on weekdays. How will we bring the rest of them back before dark?"
                )
            };
            bytes += text.len();
            part.cues.push(Cue {
                start_ms: start,
                end_ms: start + 1400,
                text,
            });
        }
        input.push(part);
    }
    assert_eq!(per * MAX_FILES, MAX_CUES);
    assert!(bytes <= MAX_TEXT_BYTES);
    let last = input.last().unwrap();
    let at = last.end_ms;
    for mode in [
        Mode::Callback,
        Mode::Recap,
        Mode::Thread {
            query: "copper locket",
            offset: 0,
        },
    ] {
        let began = std::time::Instant::now();
        let result = plan(&input, last.file, at, mode);
        eprintln!(
            "Story planning {mode:?} files={MAX_FILES} cues={MAX_CUES} bytes={bytes} elapsed={:?}",
            began.elapsed()
        );
        assert!(!result.clips.is_empty());
        assert!(result.clips.len() <= MAX_CLIPS);
        assert!(
            result
                .clips
                .iter()
                .map(|clip| clip.end_ms - clip.start_ms)
                .sum::<u64>()
                <= MAX_REEL_MS
        );
        if matches!(mode, Mode::Callback) {
            assert_eq!(result.clips.len(), 1);
            assert_eq!(result.clips[0].file, input[1].file);
        }
    }
    let began = std::time::Instant::now();
    let labels = threads(&input, last.file, at);
    eprintln!("Story thread selection elapsed={:?}", began.elapsed());
    assert!(labels.iter().any(|label| label == "copper locket"));
    let began = std::time::Instant::now();
    let hint = pause(&input, last.file, at);
    eprintln!("Story pause elapsed={:?}", began.elapsed());
    assert_eq!(hint.earlier.unwrap().file, input[1].file);
    assert_eq!(hint.threads.phrases, labels);
    assert_eq!(hint.recent_ms, MOMENT_MS);
}

/// A two-scene comparison is unusually easy. Put every setup and every
/// distractor into the same local history, then ask the same questions.
/// Count a wrong second clip as a miss even if the first one was correct.
/// This measurement doesn't have a labelled absence for every possible
/// pairing, so keep it separate from the controlled examples above.
#[test]
#[ignore = "retrieval with an entire season of possible distractions"]
fn exchanges_among_two_hundred_scenes() {
    let rows = include_str!("../../../tests/fixtures/story/exchanges.tsv")
        .lines()
        .filter(|row| !row.is_empty() && !row.starts_with('#'))
        .map(|row| {
            let mut columns = row.split('\t');
            (
                columns.next().unwrap() == "1",
                columns.next().unwrap(),
                columns.next().unwrap(),
                columns.next().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 100);
    // Twenty episodes with ten short scenes apiece, thirty seconds apart.
    // Group both kinds of candidates in each episode and alternate their
    // order, so proximity and file position cannot give away the answer.
    let mut history = Vec::<Span>::new();
    let mut targets = Vec::new();
    for (index, &(_, setup, distractor, _)) in rows.iter().enumerate() {
        let episode = 100 + index as u128 % 20;
        if index < 20 {
            let mut prior = span(episode, 0, 1, "");
            prior.end_ms = 300_000;
            prior.cues.clear();
            history.push(prior);
        }
        let prior = &mut history[index % 20];
        for slot in 0..2 {
            let answer = slot == (index + index / 20) % 2;
            let offset = (index / 20 * 2 + slot) as u64 * 30_000;
            let scene =
                exchange(episode, if answer { setup } else { distractor });
            if answer {
                targets.push(Clip {
                    file: prior.file,
                    start_ms: offset + scene.cues[0].start_ms,
                    end_ms: offset + scene.cues.last().unwrap().end_ms,
                });
            }
            prior.cues.extend(scene.cues.into_iter().map(|mut cue| {
                cue.start_ms += offset;
                cue.end_ms += offset;
                cue
            }));
        }
    }
    let mut offered = 0;
    let mut correct = 0;
    let mut wrong = Vec::new();
    let mut automatic = 0;
    let started = std::time::Instant::now();
    for (index, &(expected, _, _, latest)) in rows.iter().enumerate() {
        let here = exchange(3, latest);
        let current = here.file;
        history.push(here);
        let replay = plan(&history, current, 15_000, Mode::Callback);
        let shown = quotes_on_pause(&history, pause(&history, current, 15_000));
        history.pop();
        let target = targets[index];
        if replay.clips.is_empty() {
            assert!(!shown);
            continue;
        }
        offered += 1;
        if expected
            && replay.clips.len() == 1
            && replay.clips[0].file == target.file
            && replay.clips[0].start_ms <= target.start_ms
            && replay.clips[0].end_ms >= target.end_ms
        {
            correct += 1;
            automatic += usize::from(shown);
        } else {
            assert!(!shown, "unrelated season quote on row {}", index + 1);
            wrong.push(index + 1);
        }
    }
    eprintln!(
        "Story season scenes=200 cases={} setups=50 offered={offered} correct={correct} automatic={automatic} wrong={wrong:?} elapsed={:?}",
        rows.len(),
        started.elapsed()
    );
    assert!(correct * 3 >= 50 && correct * 4 >= offered * 3);
}

/// Each block contains ten earlier exchanges set in the same series.
/// All ten are available for each independent later scene. The answer can
/// occur anywhere in the block. A second unrelated clip is an error.
fn evaluate_chapters(suite: &str, document: &str) -> Scores {
    let mut searches = Searches::default();
    let mut automatic = 0;
    let mut linked = 0;
    let rows = document
        .lines()
        .map(|row| {
            let mut columns = row.split('\t');
            let block = columns.next().unwrap().parse::<usize>().unwrap();
            let target = columns.next().unwrap().parse::<usize>().unwrap();
            let setup = columns.next().unwrap();
            let current = columns.next().unwrap();
            assert!(columns.next().is_none() && target <= 10);
            (block, target, setup, current)
        })
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 100);
    let mut correct = 0;
    let mut quiet = 0;
    let mut errors = Vec::new();
    let mut misses = Vec::new();
    for (index, chapter) in rows.chunks_exact(10).enumerate() {
        assert!(chapter.iter().all(|row| row.0 == index + 1));
        let targets = chapter
            .iter()
            .filter_map(|row| (row.1 != 0).then_some(row.1))
            .collect::<Vec<_>>();
        assert_eq!(targets.len(), 5);
        assert_eq!(targets.iter().collect::<BTreeSet<_>>().len(), 5);
        let mut input = chapter
            .iter()
            .enumerate()
            .map(|(i, row)| exchange(100 + i as u128, row.2))
            .collect::<Vec<_>>();
        for (question, &(_, answer, _, text)) in chapter.iter().enumerate() {
            let row = index * 10 + question + 1;
            let here = exchange(3, text);
            let current = here.file;
            input.push(here);
            let replay = plan(&input, current, 15_000, Mode::Callback);
            let lead = recap_before(&input);
            linked += score_cut(
                lead,
                answer.checked_sub(1).map(|i| &input[i]),
                suite,
                row,
            );
            let shown = quotes_on_pause(&input, pause(&input, current, 15_000));
            // No inference from episode order alone. An extra or missing
            // scene in either order counts as a wrong answer.
            input[..10].reverse();
            let swapped = plan(&input, current, 15_000, Mode::Callback);
            assert_eq!(lead, recap_before(&input));
            assert_eq!(
                shown,
                quotes_on_pause(&input, pause(&input, current, 15_000)),
                "unstable suggestion in {suite}, row {row}"
            );
            input[..10].reverse();
            if replay.clips.is_empty() && replay == swapped {
                searches
                    .check(&input, answer.checked_sub(1).map(|i| &input[i]));
            }
            input.pop();
            let before = correct;
            if replay != swapped {
                assert!(!shown, "unstable replay in {suite}, row {row}");
                errors.push(row);
                continue;
            }
            match replay.clips.as_slice() {
                [] if answer == 0 => quiet += 1,
                [] => misses.push(row),
                [clip]
                    if answer > 0 && {
                        let target = &input[answer - 1];
                        clip.file == target.file
                            && clip.start_ms <= target.cues[0].start_ms
                            && clip.end_ms >= target.cues.last().unwrap().end_ms
                    } =>
                {
                    correct += 1
                }
                _ => errors.push(row),
            }
            if shown {
                assert_eq!(correct, before + 1, "{suite} row {row}");
                eprintln!("Story quote {suite} row {row}");
                automatic += 1;
            }
        }
    }
    let wrong = errors.len();
    let missed = misses.len();
    let offered = correct + wrong;
    eprintln!(
        "Story {suite} cases=100 setups=50 offered={offered} correct={correct} quiet={quiet} wrong={wrong} missed={missed} precision={:.1}% recall={:.1}%",
        100. * correct as f64 / offered.max(1) as f64,
        2. * correct as f64
    );
    eprintln!(
        "Story {suite} incorrect rows {errors:?}, missed rows {misses:?}"
    );
    assert_eq!(offered + quiet + missed, 100);
    Scores {
        correct,
        offered,
        setups: 50,
        quiet,
        searches,
        automatic,
        linked,
    }
}

/// Independent authors supplied the holdout and multi-turn examples
/// without the selector. Keep the same per-suite floors as the library
/// grows. Also require 90% precision overall. A recall floor prevents
/// reaching that target simply by suppressing all but a handful of hits.
#[test]
fn callback_precision_and_recall_on_controlled_dialogue() {
    let suites = [
        evaluate(
            "dialogue",
            include_str!("../../../tests/fixtures/story/callbacks.tsv"),
        ),
        evaluate(
            "holdout",
            include_str!("../../../tests/fixtures/story/holdout.tsv"),
        ),
        evaluate(
            "exchanges",
            include_str!("../../../tests/fixtures/story/exchanges.tsv"),
        ),
        evaluate_chapters(
            "chapters",
            include_str!("../../../tests/fixtures/story/chapters.tsv"),
        ),
        evaluate_chapters(
            "listener",
            include_str!("../../../tests/fixtures/story/listener.tsv"),
        ),
    ];
    assert_eq!(suites[1].setups, 50);
    let (mut correct, mut offered, mut setups) = (0, 0, 0);
    let mut searches = Searches::default();
    let mut automatic = 0;
    let mut linked = 0;
    for scores in suites {
        assert!(
            scores.correct * 3 >= scores.setups && scores.quiet >= 35,
            "{scores:?}"
        );
        assert!(scores.correct * 4 >= scores.offered * 3, "{scores:?}");
        automatic += scores.automatic;
        linked += scores.linked;
        correct += scores.correct;
        offered += scores.offered;
        setups += scores.setups;
        searches.shown += scores.searches.shown;
        searches.first += scores.searches.first;
        searches.reached += scores.searches.reached;
    }
    eprintln!(
        "Story controlled setups={setups} offered={offered} correct={correct}"
    );
    eprintln!(
        "Story optional searches shown={} additional setups reachable={} with first choice={}",
        searches.shown, searches.reached, searches.first
    );
    eprintln!("Story automatic offers={automatic} recap lead-ins={linked}");
    assert!(linked > 0, "no related clips made it into any recap");
    assert!(automatic > 0, "every correct earlier quote was suppressed");
    assert!(correct * 10 >= offered * 9, "precision {correct}/{offered}");
    assert!(correct * 20 >= setups * 9, "recall {correct}/{setups}");
    // Keep the first remote choice useful. Crediting the best of three
    // searches here would hide a regression in the order of the buttons.
    let first = correct + searches.first;
    assert!(first * 10 >= setups * 7, "first choice {first}/{setups}");
}
