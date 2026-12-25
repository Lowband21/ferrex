//! Settings in the forms of earlier versions.
//!
//! The scanner had a file of its own, `scanner.toml` or `scanner.json`, and
//! two variables. What they say counts as declared by the system, so the
//! console shows it under its real name and can change it.

use crate::models::scanner::ScannerConfig;
use ferrex_model::scan::orchestration::config::{
    OrchestratorConfig, WatchStrategy,
};
use ferrex_settings::{
    Key, Layer, Problem, Settings, Size, Typed, Value,
    catalog::{scanning as scan, subtitles as subs},
    write_size, write_time,
};
use std::time::Duration;

/// The scanner's settings from its own file or variables, if there are any.
pub(crate) fn scanner_settings() -> (Layer, Vec<Problem>) {
    match ScannerConfig::load_from_env() {
        Ok((config, _)) => settings_of(&config),
        Err(error) => {
            let place = "the scanner's own settings".into();
            let message = format!("cannot be used: {error:#}");
            (Layer::default(), vec![Problem { place, message }])
        }
    }
}

/// Moves one value between a setting and its place in the older structure.
trait Moves {
    fn number<T>(&mut self, key: &Key<T>, place: &mut T)
    where
        T: Typed + Copy + TryInto<i64>;
    fn switch(&mut self, key: &Key<bool>, place: &mut bool);
    fn texts(&mut self, key: &Key<Vec<String>>, place: &mut Vec<String>);
    fn millis(&mut self, key: &Key<Duration>, place: &mut u64);
    fn bytes(&mut self, key: &Key<Size>, place: &mut usize);
    fn mode(&mut self, key: &Key<String>, place: &mut WatchStrategy);
}

/// The one list of what belongs together, for both directions.
fn all(config: &mut ScannerConfig, to: &mut impl Moves) {
    to.texts(&scan::EXTENSIONS, &mut config.video_extensions);
    to.texts(&scan::SKIP_EXTENSIONS, &mut config.ignored_extensions);
    to.texts(&scan::SKIP_PATHS, &mut config.ignored_path_patterns);

    let OrchestratorConfig {
        queue,
        retry,
        metadata_limits,
        maintenance,
        lease,
        budget,
        watch,
        transcript_indexing: subtitles,
        missing_files,
        ..
    } = &mut config.orchestrator;
    to.mode(&scan::WATCH_MODE, &mut watch.strategy);
    to.millis(&scan::WATCH_EVERY, &mut watch.poll_interval_ms);
    to.millis(&scan::WATCH_SLOWEST, &mut watch.poll_backoff_max_ms);
    to.millis(&scan::WATCH_SETTLE, &mut watch.debounce_window_ms);
    to.number(&scan::WATCH_BATCH, &mut watch.max_batch_events);

    to.switch(&scan::SWEEP, &mut maintenance.enabled);
    to.number(
        &scan::SWEEP_FOLDERS,
        &mut maintenance.max_root_entries_per_library,
    );
    to.number(&scan::SWEEP_JOBS, &mut maintenance.max_jobs_per_library);
    to.millis(&scan::SWEEP_TICK, &mut maintenance.tick_interval_ms);
    to.millis(&scan::SWEEP_AFTER_ERROR, &mut maintenance.error_backoff_ms);
    to.millis(&scan::SWEEP_STALLED, &mut maintenance.run_stall_timeout_ms);
    to.millis(&scan::MISSING_KEEP, &mut missing_files.grace_ms);
    to.millis(&scan::MISSING_CHECK, &mut missing_files.settle_interval_ms);

    to.number(&scan::FOLDERS_AT_ONCE, &mut queue.max_parallel_scans);
    to.number(
        &scan::FOLDERS_PER_DISK,
        &mut queue.max_parallel_scans_per_device,
    );
    to.number(
        &scan::SERIES_AT_ONCE,
        &mut queue.max_parallel_series_resolve,
    );
    to.number(&scan::FILES_AT_ONCE, &mut queue.max_parallel_analyses);
    to.number(&scan::METADATA_AT_ONCE, &mut queue.max_parallel_metadata);
    to.number(&scan::INDEX_AT_ONCE, &mut queue.max_parallel_index);
    to.number(&scan::ARTWORK_AT_ONCE, &mut queue.max_parallel_image_fetch);
    to.number(&scan::REQUESTS_PER_SECOND, &mut metadata_limits.max_qps);
    to.number(&scan::LOOKUPS, &mut budget.metadata_limit);

    to.number(&scan::ATTEMPTS, &mut retry.max_attempts);
    to.millis(&scan::RETRY_FIRST, &mut retry.backoff_base_ms);
    to.millis(&scan::RETRY_LONGEST, &mut retry.backoff_max_ms);
    to.millis(&scan::JOB_TIME, &mut lease.dispatch_timeout_ms);

    to.switch(&subs::INDEX, &mut subtitles.enabled);
    to.switch(&subs::EMBEDDED, &mut subtitles.embedded_enabled);
    to.switch(&subs::SIDECAR, &mut subtitles.sidecar_enabled);
    to.texts(&subs::LANGUAGES, &mut subtitles.allowed_languages);
    to.bytes(&subs::LARGEST_FILE, &mut subtitles.max_subtitle_bytes);
    to.number(&subs::MOST_LINES, &mut subtitles.max_segments_per_media);
    to.number(&subs::LINE_LENGTH, &mut subtitles.max_chars_per_segment);
    to.number(&subs::SNIPPET, &mut subtitles.max_chars_per_snippet);
    to.millis(&subs::PATIENCE, &mut subtitles.extraction_timeout_ms);
    to.number(&subs::AT_ONCE, &mut subtitles.concurrency_budget);
    let redaction = &mut subtitles.redaction;
    to.switch(&subs::REDACT, &mut redaction.enabled);
    to.switch(&subs::REDACT_EMAILS, &mut redaction.redact_emails);
    to.switch(&subs::REDACT_PHONES, &mut redaction.redact_phone_numbers);
    to.switch(&subs::REDACT_LINKS, &mut redaction.redact_url_secrets);
    to.switch(&subs::REDACT_TOKENS, &mut redaction.redact_bearer_tokens);
    to.texts(&subs::REDACT_MORE, &mut redaction.custom_regexes);
}

/// The scanner's structure with every setting in its place. What has no
/// setting stays as it is in `base`.
pub(crate) fn scanner_config(
    settings: &Settings,
    mut base: ScannerConfig,
) -> ScannerConfig {
    all(&mut base, &mut Fill(settings));
    let queue = &base.orchestrator.queue;
    let artwork = queue.max_parallel_image_fetch;
    let subtitles = queue
        .max_parallel_transcript_extract
        .max(base.orchestrator.transcript_indexing.concurrency_budget);
    // The rooms must hold what is allowed to run at the same time.
    let budget = &mut base.orchestrator.budget;
    budget.image_fetch_limit = budget.image_fetch_limit.max(artwork);
    budget.transcript_extraction_limit =
        budget.transcript_extraction_limit.max(subtitles);
    base
}

fn settings_of(config: &ScannerConfig) -> (Layer, Vec<Problem>) {
    let mut collect = Collect(Layer::default(), Vec::new());
    all(&mut config.clone(), &mut collect);
    (collect.0, collect.1)
}

struct Fill<'a>(&'a Settings);

impl Moves for Fill<'_> {
    fn number<T>(&mut self, key: &Key<T>, place: &mut T)
    where
        T: Typed + Copy + TryInto<i64>,
    {
        *place = self.0.get(key);
    }

    fn switch(&mut self, key: &Key<bool>, place: &mut bool) {
        *place = self.0.get(key);
    }

    fn texts(&mut self, key: &Key<Vec<String>>, place: &mut Vec<String>) {
        *place = self.0.get(key);
    }

    fn millis(&mut self, key: &Key<Duration>, place: &mut u64) {
        let millis = self.0.get(key).as_millis();
        *place = u64::try_from(millis).unwrap_or(u64::MAX);
    }

    fn bytes(&mut self, key: &Key<Size>, place: &mut usize) {
        let Size(bytes) = self.0.get(key);
        *place = usize::try_from(bytes).unwrap_or(usize::MAX);
    }

    fn mode(&mut self, key: &Key<String>, place: &mut WatchStrategy) {
        *place = match self.0.get(key).as_str() {
            "listen" => WatchStrategy::Native,
            "timer" => WatchStrategy::Poll,
            _ => WatchStrategy::Auto,
        };
    }
}

/// Keeps what differs from the defaults, so that the console does not call
/// every value declared.
struct Collect(Layer, Vec<Problem>);

impl Collect {
    fn keep<T: Typed>(&mut self, key: &Key<T>, value: Value) {
        let setting = key.setting();
        match setting.kind.check(&value) {
            Ok(value) if value != setting.fallback() => {
                self.0.set(setting, Some(value));
            }
            Ok(_) => {}
            Err(message) => self.1.push(Problem {
                place: "the scanner's own settings".into(),
                message: format!("`{}` {message}", setting.key),
            }),
        }
    }
}

impl Moves for Collect {
    fn number<T>(&mut self, key: &Key<T>, place: &mut T)
    where
        T: Typed + Copy + TryInto<i64>,
    {
        let number = (*place).try_into().unwrap_or(i64::MAX);
        self.keep(key, Value::Number(number));
    }

    fn switch(&mut self, key: &Key<bool>, place: &mut bool) {
        self.keep(key, Value::Switch(*place));
    }

    fn texts(&mut self, key: &Key<Vec<String>>, place: &mut Vec<String>) {
        self.keep(key, Value::List(place.clone()));
    }

    fn millis(&mut self, key: &Key<Duration>, place: &mut u64) {
        let time = write_time(Duration::from_millis(*place));
        self.keep(key, Value::Text(time));
    }

    fn bytes(&mut self, key: &Key<Size>, place: &mut usize) {
        self.keep(key, Value::Text(write_size(*place as u64)));
    }

    fn mode(&mut self, key: &Key<String>, place: &mut WatchStrategy) {
        let mode = match place {
            WatchStrategy::Auto => "automatic",
            WatchStrategy::Native => "listen",
            WatchStrategy::Poll => "timer",
        };
        self.keep(key, Value::Text(mode.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_settings::Declared;

    #[test]
    fn the_catalog_and_the_scanner_have_the_same_defaults() {
        let (layer, problems) = settings_of(&ScannerConfig::default());
        let odd: Vec<_> = layer.iter().collect();
        assert!(odd.is_empty(), "{odd:?}");
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn a_servers_own_scanner_settings_survive_the_move() {
        let older = r#"{"orchestrator":{
            "watch":{"strategy":"poll","poll_interval_ms":120000},
            "maintenance":{"max_root_entries_per_library":8192},
            "queue":{"high_watermark":77}}}"#;
        let config = ScannerConfig::parse_json(older).unwrap();
        let (layer, problems) = settings_of(&config);
        assert!(problems.is_empty(), "{problems:?}");
        let found: Vec<_> = layer
            .iter()
            .map(|(key, value)| format!("{key} {value}"))
            .collect();
        assert_eq!(
            found,
            [
                "scanning.sweep.folders 8192",
                "scanning.watch.every 2m",
                "scanning.watch.mode timer",
            ]
        );
        let declared = Declared {
            layer,
            ..Default::default()
        };
        let settings = Settings::new(declared, Layer::default());
        let back = scanner_config(&settings, config).orchestrator;
        assert_eq!(back.watch.strategy, WatchStrategy::Poll);
        assert_eq!(back.watch.poll_interval_ms, 120_000);
        assert_eq!(back.maintenance.max_root_entries_per_library, 8_192);
        assert_eq!(back.queue.high_watermark, 77, "it has no setting");
    }
}
