//! A request can use embedded dialogue without a library-wide index. Never
//! read sidecars here. Only keep fully covered, redacted lines in memory.
//! An existing source row (even a purged one) takes precedence over this path.
use super::*;
use ferrex_core::{
    infra::media::timed_text::{
        PrivacyTimedTextRedactor, TimedTextRedactor, normalize_subtitle_text,
    },
    types::scan::orchestration::config::TranscriptRedactionConfig,
};
use ferrex_settings::Settings;
use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const RECENT_FILES: usize = 8;
const MAX_READ: Duration = Duration::from_secs(6);
const EARLIER_READ: Duration = Duration::from_millis(900);

fn redaction(settings: &Settings) -> TranscriptRedactionConfig {
    TranscriptRedactionConfig {
        enabled: settings.get(&subtitles::REDACT),
        redact_emails: settings.get(&subtitles::REDACT_EMAILS),
        redact_phone_numbers: settings.get(&subtitles::REDACT_PHONES),
        redact_url_secrets: settings.get(&subtitles::REDACT_LINKS),
        redact_bearer_tokens: settings.get(&subtitles::REDACT_TOKENS),
        custom_regexes: settings.get(&subtitles::REDACT_MORE),
    }
}

struct Filter {
    privacy: PrivacyTimedTextRedactor,
    length: usize,
}

type SharedFilter = Arc<OnceLock<Option<Filter>>>;

impl Filter {
    // Compile private regexes once per request on a blocking thread.
    // A bad rule must never turn into a pass-through.
    fn get<'a>(
        shared: &'a SharedFilter,
        settings: &Settings,
    ) -> Option<&'a Self> {
        shared
            .get_or_init(|| {
                Some(Self {
                    privacy: PrivacyTimedTextRedactor::from_config(&redaction(
                        settings,
                    ))
                    .ok()?,
                    length: story::MAX_CUE_BYTES
                        .min(settings.get(&subtitles::LINE_LENGTH)),
                })
            })
            .as_ref()
    }

    // Replacement labels can be larger than their inputs. Bound the
    // filtered payload itself, before combining it with any other source.
    fn clean<T>(
        &self,
        cues: &mut Vec<T>,
        left: &mut usize,
        stop: &CancellationToken,
        text: impl Fn(&mut T) -> &mut String,
    ) {
        cues.reverse();
        cues.retain_mut(|cue| {
            if *left == 0 || stop.is_cancelled() {
                return false;
            }
            let line = text(cue);
            *line = self.privacy.redact(&normalize_subtitle_text(line));
            if line.is_empty()
                || line.len() > story::MAX_CUE_BYTES.min(*left)
                || line.chars().count() > self.length
            {
                return false;
            }
            *left -= line.len();
            true
        });
        cues.reverse();
    }
}

// Indexed cues can predate the current privacy settings or come from a
// manual transcript. Move the bounded SQL payload off the async worker and
// put back only successfully filtered lines. Keep the spans even on timeout
// so a dialogue-free replay remains possible.
async fn protect_index(
    spans: &mut [story::Span],
    shared: SharedFilter,
    settings: Arc<Settings>,
    until: Instant,
) -> bool {
    let mut groups = spans
        .iter_mut()
        .enumerate()
        .filter(|(_, span)| !span.cues.is_empty())
        .map(|(i, span)| (i, std::mem::take(&mut span.cues)))
        .collect::<Vec<_>>();
    let stop = CancellationToken::new();
    let _cancel = stop.clone().drop_guard();
    let read = tokio::task::spawn_blocking(move || {
        let filter = Filter::get(&shared, &settings)?;
        let mut left = story::MAX_TEXT_BYTES;
        for (_, cues) in groups.iter_mut().rev() {
            filter.clean(cues, &mut left, &stop, |cue| &mut cue.text);
        }
        Some(groups)
    });
    let Ok(Ok(Some(groups))) = tokio::time::timeout_at(until, read).await
    else {
        return false;
    };
    for (i, cues) in groups {
        spans[i].cues = cues;
    }
    true
}

struct Limits {
    bytes: usize,
    cues: usize,
}

impl Limits {
    fn admits(&self, text: &str) -> bool {
        self.cues > 0 && self.bytes >= text.len()
    }

    fn charge(&mut self, text: &str) {
        self.cues -= 1;
        self.bytes -= text.len();
    }

    // SQL supplies the newest indexed cues first in the budget, but an
    // unindexed episode may come after every one of them. Reconcile both
    // sources in reverse story order and keep the result chronological.
    fn indexed(&mut self, spans: &mut [story::Span]) {
        for span in spans.iter_mut().rev() {
            span.cues.reverse();
            span.cues.retain(|cue| {
                if !self.admits(&cue.text) {
                    return false;
                }
                self.charge(&cue.text);
                true
            });
            span.cues.reverse();
        }
    }

    fn embedded(
        &mut self,
        mut file: Limits,
        spans: &mut [story::Span],
        lines: &[compiler::Cue],
    ) -> bool {
        let before = self.cues;
        for span in spans.iter_mut().rev() {
            let first =
                lines.partition_point(|line| line.start_ms < span.start_ms);
            let last =
                lines.partition_point(|line| line.start_ms < span.end_ms);
            for line in lines[first..last].iter().rev() {
                if line.end_ms > span.end_ms
                    || line.start_ms >= line.end_ms
                    || !self.admits(&line.text)
                    || !file.admits(&line.text)
                {
                    continue;
                }
                file.charge(&line.text);
                self.charge(&line.text);
                span.cues.push(story::Cue {
                    start_ms: line.start_ms,
                    end_ms: line.end_ms,
                    text: line.text.clone(),
                });
            }
            span.cues.reverse();
        }
        self.cues != before
    }
}

/// Add language-filtered lines only to disjoint played spans. Explicit edit
/// windows can contain unseen scenes and never use this reader.
pub(super) async fn supply(
    state: &AppState,
    played: &mut Played,
    language: Option<&str>,
    revision: u64,
) -> AppResult<()> {
    let Some(current) = played.spans.last().map(|span| span.file) else {
        return Ok(());
    };
    supply_for(state, played, language, revision, current)
        .await
        .map(drop)
}

// An index row can outlive its text after a purge. Never issue an embedded
// read for that file, even when searching the index has since been disabled.
fn existing(
    indexed: bool,
    lines: bool,
    search: bool,
    embedded: bool,
) -> Option<StoryDialogue> {
    if lines {
        Some(StoryDialogue::Available)
    } else if indexed {
        Some(if search {
            StoryDialogue::NoLines
        } else {
            StoryDialogue::Disabled
        })
    } else if !embedded {
        Some(StoryDialogue::Disabled)
    } else {
        None
    }
}

pub(super) struct Report {
    pub current: StoryDialogue,
    pub earlier_unavailable: bool,
}

impl Report {
    pub(super) fn new(current: StoryDialogue) -> Self {
        Self {
            current,
            earlier_unavailable: false,
        }
    }

    // Preserve the current track's reason even when a separate disk is
    // waking up. A timed-out earlier read can make a negative match stale.
    fn explain(&mut self, here: bool, status: StoryDialogue) {
        if here {
            self.current = status;
        } else if status == StoryDialogue::Unavailable {
            self.earlier_unavailable = true;
        }
    }
}

pub(super) async fn supply_for(
    state: &AppState,
    played: &mut Played,
    language: Option<&str>,
    revision: u64,
    current: Uuid,
) -> AppResult<Report> {
    let settings = state.settings();
    let search = settings.get(&subtitles::INDEX);
    let embedded =
        settings.get(&subtitles::STORY) && settings.get(&subtitles::EMBEDDED);
    let mut limits = Limits {
        bytes: story::MAX_TEXT_BYTES,
        cues: story::MAX_CUES,
    };
    let mut left = RECENT_FILES;
    let mut deadline = Instant::now() + MAX_READ;
    let mut earlier = EARLIER_READ;
    let mut status = Report::new(StoryDialogue::NoCoverage);
    let mut explain = |file, reason| status.explain(file == current, reason);
    let redactor = SharedFilter::default();
    let indexed = played
        .spans
        .iter()
        .filter(|span| !span.cues.is_empty())
        .map(|span| span.file)
        .collect::<BTreeSet<_>>();
    let mut ready = true;
    if !indexed.is_empty() {
        if !search || revision != state.settings_store().revision() {
            return Err(error(StoryError::Changed));
        }
        let began = Instant::now();
        let here = indexed.contains(&current);
        let until = if here { deadline } else { began + earlier }
            .min(began + settings.get(&subtitles::PATIENCE));
        ready = protect_index(
            &mut played.spans,
            redactor.clone(),
            settings.clone(),
            until,
        )
        .await;
        if !here {
            earlier = earlier.saturating_sub(began.elapsed());
        }
        if ready {
            played.evidence.dialogue_revision = Some(revision);
        }
    }
    for spans in played.spans.chunk_by_mut(|a, b| a.file == b.file).rev() {
        let file = spans[0].file;
        let cut = played
            .evidence
            .cut(file)
            .ok_or_else(|| error(StoryError::Changed))?;
        if indexed.contains(&file) && !ready {
            explain(file, StoryDialogue::Unavailable);
            continue;
        }
        limits.indexed(spans);
        if let Some(reason) = existing(
            cut.previously_indexed() || indexed.contains(&file),
            spans.iter().any(|span| !span.cues.is_empty()),
            search,
            embedded,
        ) {
            explain(file, reason);
            continue;
        }
        // A slow older episode should not hold up a current line on pause.
        // All earlier files share this shorter budget, including queue time.
        if file != current {
            deadline = deadline.min(Instant::now() + earlier);
        }
        // The fixed library size limits cannot be improved by retrying.
        if left == 0 || limits.bytes == 0 || limits.cues == 0 {
            continue;
        }
        if Instant::now() >= deadline {
            explain(file, StoryDialogue::Unavailable);
            continue;
        }
        left -= 1;
        if revision != state.settings_store().revision() {
            return Err(error(StoryError::Changed));
        }
        let until =
            deadline.min(Instant::now() + settings.get(&subtitles::PATIENCE));
        let Ok(Ok(facts)) = tokio::time::timeout_at(
            until,
            state.inspector().facts(file, cut.path()),
        )
        .await
        else {
            explain(file, StoryDialogue::Unavailable);
            continue;
        };
        if facts.facts.subtitles.is_empty() {
            explain(file, StoryDialogue::NoTrack);
            continue;
        }
        let Ok(Some(slot)) = tokio::time::timeout_at(
            until,
            state
                .playbacks()
                .stories
                .reader(settings.get(&subtitles::AT_ONCE)),
        )
        .await
        else {
            explain(file, StoryDialogue::Unavailable);
            continue;
        };
        // An operator can turn off the on-demand reader while a request
        // is waiting for another file to finish.
        if revision != state.settings_store().revision() {
            return Err(error(StoryError::Changed));
        }
        let source = compiler::Source::new(cut.path().to_owned(), cut.stamp());
        let ranges = spans
            .iter()
            .map(|span| span.start_ms..span.end_ms)
            .collect::<Vec<_>>();
        let preferred = language.map(str::to_owned);
        let require_language = played.evidence.one_shot();
        let allowed = settings.get(&subtitles::LANGUAGES);
        let redactor = redactor.clone();
        let settings = settings.clone();
        let per_file = Limits {
            bytes: settings.get(&subtitles::LARGEST_FILE).0 as usize,
            cues: settings.get(&subtitles::MOST_LINES),
        };
        // Dropping a JoinHandle does not stop a blocking task. On timeout
        // or disconnect, signal it to stop before another disk read.
        let stop = CancellationToken::new();
        let _cancel = stop.clone().drop_guard();
        let read = tokio::task::spawn_blocking(move || {
            let _permit = slot;
            let mut result = compiler::read_dialogue(
                &source,
                &facts.facts,
                &ranges,
                preferred.as_deref(),
                &allowed,
                require_language,
                || stop.is_cancelled(),
            )?;
            if let compiler::Dialogue::Lines(cues) = &mut result
                && !cues.is_empty()
            {
                let filter = Filter::get(&redactor, &settings)
                    .ok_or(compiler::Error::Failed)?;
                cues.sort_unstable_by_key(|cue| (cue.start_ms, cue.end_ms));
                let mut left = story::MAX_TEXT_BYTES;
                filter.clean(cues, &mut left, &stop, |cue| &mut cue.text);
            }
            Ok::<_, compiler::Error>(result)
        });
        let Ok(Ok(result)) = tokio::time::timeout_at(until, read).await else {
            explain(file, StoryDialogue::Unavailable);
            continue;
        };
        let reason = match result {
            Ok(compiler::Dialogue::Lines(lines)) => {
                if limits.embedded(per_file, spans, &lines) {
                    played.evidence.dialogue_revision = Some(revision);
                    StoryDialogue::Available
                } else {
                    StoryDialogue::NoLines
                }
            }
            Ok(compiler::Dialogue::NoTrack) => StoryDialogue::NoTrack,
            Ok(compiler::Dialogue::Restricted) => StoryDialogue::Restricted,
            Ok(compiler::Dialogue::Unsupported)
            | Err(compiler::Error::Unsupported) => StoryDialogue::Unsupported,
            Err(compiler::Error::Changed) => {
                return Err(error(StoryError::Changed));
            }
            Err(_) => StoryDialogue::Unavailable,
        };
        explain(file, reason);
    }
    Ok(status)
}

#[test]
fn earlier_timeouts_are_retryable_without_overruling_the_current_track() {
    use StoryDialogue::*;
    for current in [Available, NoTrack, NoCoverage] {
        let mut report = Report::new(NoCoverage);
        report.explain(true, current);
        for prior in [
            Available,
            NoTrack,
            Unsupported,
            Restricted,
            Disabled,
            NoLines,
        ] {
            report.explain(false, prior);
            assert!(!report.earlier_unavailable);
        }
        report.explain(false, Unavailable);
        report.explain(false, Available);
        assert!(report.earlier_unavailable);
        assert_eq!(report.current, current);
    }
}

#[test]
fn embedded_fallback_requires_permission_and_no_previous_index() {
    use StoryDialogue::*;
    assert_eq!(existing(false, false, false, true), None);
    assert_eq!(existing(false, false, false, false), Some(Disabled));
    assert_eq!(existing(true, false, false, true), Some(Disabled));
    assert_eq!(existing(true, false, true, true), Some(NoLines));
    assert_eq!(existing(true, true, true, false), Some(Available));
    assert_eq!(existing(false, true, true, true), Some(Available));
}

#[tokio::test]
async fn a_broken_privacy_rule_removes_text_but_keeps_coverage() {
    use ferrex_settings::{Layer, Value};

    let file = Uuid::now_v7();
    let mut spans = [story::Span {
        file,
        start_ms: 0,
        end_ms: 5000,
        cues: vec![story::Cue {
            start_ms: 1000,
            end_ms: 2000,
            text: "Private <i>name</i>@example.org".to_string(),
        }],
    }];
    let mut layer = Layer::default();
    layer.set(
        subtitles::REDACT_MORE.setting(),
        Some(Value::List(vec!["(".to_owned()])),
    );
    let settings = Arc::new(Settings::new(Default::default(), layer));
    let result = protect_index(
        &mut spans,
        SharedFilter::default(),
        settings,
        Instant::now() + MAX_READ,
    )
    .await;
    assert!(!result);
    assert!(spans[0].cues.is_empty());
    assert_eq!(spans[0].file, file);
    assert_eq!((spans[0].start_ms, spans[0].end_ms), (0, 5000));
}

#[test]
fn expanding_privacy_labels_still_fit_the_budget_near_the_pause() {
    let filter = Filter {
        privacy: PrivacyTimedTextRedactor::default(),
        length: 120,
    };
    let mut lines = vec!["old".to_string(), "<i>new</i> a@b.co".to_string()];
    let mut left = "new [REDACTED:email]".len();
    let stop = CancellationToken::new();
    filter.clean(&mut lines, &mut left, &stop, |line| line);
    assert_eq!(lines, ["new [REDACTED:email]"]);
    assert_eq!(left, 0);
    stop.cancel();
    let mut left = 128;
    filter.clean(&mut lines, &mut left, &stop, |line| line);
    assert!(lines.is_empty());
}

#[test]
fn mixed_sources_share_one_budget_and_keep_the_line_the_viewer_just_heard() {
    let a = Uuid::now_v7();
    let b = Uuid::now_v7();
    let empty = |file, start_ms, end_ms| story::Span {
        file,
        start_ms,
        end_ms,
        cues: vec![],
    };
    let mut current = [empty(b, 0, 1200), empty(b, 1700, 3900)];
    let mut old = empty(a, 0, 5000);
    for i in 0..4 {
        old.cues.push(story::Cue {
            start_ms: i * 1000,
            end_ms: i * 1000 + 400,
            text: "line".to_string(),
        });
    }
    let line = |start_ms| compiler::Cue {
        start_ms,
        end_ms: start_ms + 500,
        text: "here".to_string(),
    };
    let mut request = Limits { bytes: 12, cues: 4 };
    let newest = Limits {
        bytes: 100,
        cues: 2,
    };
    let lines = [
        line(0),
        line(900),
        line(1500),
        line(2000),
        line(2900),
        line(3500),
    ];
    assert!(request.embedded(newest, &mut current, &lines));
    assert!(current[0].cues.is_empty());
    assert_eq!(
        current[1]
            .cues
            .iter()
            .map(|cue| cue.start_ms)
            .collect::<Vec<_>>(),
        [2000, 2900]
    );
    request.indexed(std::slice::from_mut(&mut old));
    assert_eq!(old.cues.len(), 1);
    assert_eq!(old.cues[0].start_ms, 3000);
    assert_eq!((request.bytes, request.cues), (0, 1));
}
