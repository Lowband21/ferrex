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
use std::{sync::Arc, time::Duration};

const RECENT_FILES: usize = 8;
const MAX_READ: Duration = Duration::from_secs(6);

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
    let settings = state.settings();
    if !settings.get(&subtitles::STORY)
        || !settings.get(&subtitles::EMBEDDED)
        || played.spans.is_empty()
    {
        return Ok(());
    }
    let mut limits = Limits {
        bytes: story::MAX_TEXT_BYTES,
        cues: story::MAX_CUES,
    };
    let mut left = RECENT_FILES;
    let deadline = tokio::time::Instant::now() + MAX_READ;
    let redactor = Arc::new(std::sync::OnceLock::new());
    for spans in played.spans.chunk_by_mut(|a, b| a.file == b.file).rev() {
        let file = spans[0].file;
        let cut = played
            .evidence
            .cut(file)
            .ok_or_else(|| error(StoryError::Changed))?;
        if cut.previously_indexed()
            || spans.iter().any(|span| !span.cues.is_empty())
        {
            limits.indexed(spans);
            continue;
        }
        if left == 0
            || limits.bytes == 0
            || limits.cues == 0
            || tokio::time::Instant::now() >= deadline
        {
            continue;
        }
        left -= 1;
        if revision != state.settings_store().revision() {
            return Err(error(StoryError::Changed));
        }
        let until = deadline.min(
            tokio::time::Instant::now() + settings.get(&subtitles::PATIENCE),
        );
        let Ok(Ok(facts)) = tokio::time::timeout_at(
            until,
            state.inspector().facts(file, cut.path()),
        )
        .await
        else {
            continue;
        };
        if facts.facts.subtitles.is_empty() {
            continue;
        }
        let slot = tokio::time::timeout_at(
            until,
            state
                .playbacks()
                .stories
                .reader(settings.get(&subtitles::AT_ONCE)),
        )
        .await
        .ok()
        .flatten()
        .ok_or_else(busy)?;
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
        let allowed = settings.get(&subtitles::LANGUAGES);
        let redactor = redactor.clone();
        let settings = settings.clone();
        let length =
            story::MAX_CUE_BYTES.min(settings.get(&subtitles::LINE_LENGTH));
        let per_file = Limits {
            bytes: settings.get(&subtitles::LARGEST_FILE).0 as usize,
            cues: settings.get(&subtitles::MOST_LINES),
        };
        let read = tokio::task::spawn_blocking(move || {
            let _permit = slot;
            let mut cues = compiler::dialogue(
                &source,
                &facts.facts,
                &ranges,
                preferred.as_deref(),
                &allowed,
            )?;
            if !cues.is_empty() {
                let filter = redactor
                    .get_or_init(|| {
                        PrivacyTimedTextRedactor::from_config(&redaction(
                            &settings,
                        ))
                        .ok()
                    })
                    .as_ref()
                    .ok_or(compiler::Error::Unsupported)?;
                cues.retain_mut(|cue| {
                    cue.text =
                        filter.redact(&normalize_subtitle_text(&cue.text));
                    !cue.text.is_empty()
                        && cue.text.len() <= story::MAX_CUE_BYTES
                        && cue.text.chars().count() <= length
                });
                cues.sort_unstable_by_key(|cue| (cue.start_ms, cue.end_ms));
            }
            Ok::<_, compiler::Error>(cues)
        });
        let lines = match tokio::time::timeout_at(until, read).await {
            Ok(Ok(Ok(lines))) => lines,
            Ok(Ok(Err(compiler::Error::Changed))) => {
                return Err(error(StoryError::Changed));
            }
            _ => continue,
        };
        if limits.embedded(per_file, spans, &lines) {
            played.evidence.dialogue_revision = Some(revision);
        }
    }
    Ok(())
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
