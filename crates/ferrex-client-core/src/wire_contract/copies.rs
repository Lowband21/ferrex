//! The copies of the corpus outside this crate, checked against the fixtures
//! the roots render.
//!
//! - **iOS.** The client test bundle cannot read `crates/`: scripts/build.py
//!   stages only the presentation and remote corpora into it. So
//!   `mobile/ios/AppTests/Data/ClientCoreCorpus/ClientCoreCorpus.swift`
//!   embeds every fixture answer as a Swift raw string literal, with the
//!   status and `Retry-After` its root decodes it with and the SHA-256 of the
//!   file. [`ios`] renders that file from the fixtures; a copy that differs
//!   fails the test, and the writer regenerates it.
//! - **Android.** The parity tests read the fixtures in place
//!   (`mobile/android/app/build.gradle.kts` adds this directory to their test
//!   resources), so there is no copy to check.
use super::Files;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// The iOS copy, from this crate's directory.
const IOS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../mobile/ios/AppTests/Data/ClientCoreCorpus/ClientCoreCorpus.swift"
);

/// Each fixture's Swift constant and what the answer is, in the copy's
/// order. Every fixture has exactly one entry.
const IOS_ANSWERS: &[(&str, &str, &str)] = &[
    (
        "playback/original.json",
        "playbackOriginal",
        "A film the device plays as it is, with subtitles in and beside it.",
    ),
    (
        "playback/converted.json",
        "playbackConverted",
        "The same film converted, with subtitles drawn into the picture.",
    ),
    (
        "playback/elsewhere.json",
        "playbackElsewhere",
        "Another cut of it from a friend's server, while the file here is away.",
    ),
    (
        "catalog_directory/permitted.json",
        "catalogDirectory",
        "Two permitted libraries including private clips.",
    ),
    (
        "catalog_page/music.json",
        "catalogMusic",
        "One recording with cover artwork and a continuation.",
    ),
    (
        "catalog_open/audio.json",
        "catalogAudio",
        "An audio-only rendition with a saved time.",
    ),
    (
        "admin_scans/manual.json",
        "adminScans",
        "A persisted manual run visible to a library operator.",
    ),
    (
        "admin_libraries/movies.json",
        "adminLibraries",
        "Library configuration without media.",
    ),
    (
        "admin_security/complete.json",
        "adminSecurity",
        "All four administrator settings groups.",
    ),
    (
        "admin_users/directory.json",
        "adminUsers",
        "A complete directory including an inactive account.",
    ),
    (
        "admin_roles/default.json",
        "adminRoles",
        "Flattened role and permission names.",
    ),
    (
        "admin_policy/restricted.json",
        "adminPolicy",
        "Only one library is visible to the target.",
    ),
    (
        "account_devices/same_label.json",
        "accountDevices",
        "Two device registrations with the same label.",
    ),
    (
        "account_permissions/operator.json",
        "accountPermissions",
        "A non-admin role with an explicit false override.",
    ),
    (
        "account_preferences/on.json",
        "accountPreferences",
        "The server preference visible to a playback login.",
    ),
    (
        "channel_preview/manual.json",
        "channelPreview",
        "A finite channel preview.",
    ),
    (
        "series_reference/follow.json",
        "seriesReference",
        "A verified local Follow target.",
    ),
    (
        "channel_capabilities/negotiated.json",
        "channelCapabilities",
        "Advertised personal, finite and collection programming.",
    ),
    (
        "channel_capabilities/legacy.json",
        "channelLegacy",
        "A finite-only server.",
    ),
    (
        "channel_directory/both.json",
        "channelDirectory",
        "A private finite and a managed Following channel.",
    ),
    (
        "channel_mode/active.json",
        "channelMode",
        "A session selected by this device.",
    ),
    (
        "channel_forecast/personal.json",
        "channelForecast",
        "A renewable forecast under this grant.",
    ),
    (
        "movie_reference/detail.json",
        "movieReference",
        "A verified movie with its own file outside the sync cache.",
    ),
    (
        "collection_preview/movies.json",
        "collectionPreview",
        "Complete preview of the catalog library movies.",
    ),
    (
        "collection_authoring/v1.json",
        "collectionActions",
        "Atomic edits and ordering without terminal resolution.",
    ),
    (
        "collection_edits/restricted.json",
        "collectionEdit",
        "Complete manual snapshot including an opaque restricted entry.",
    ),
    (
        "collections/personal.json",
        "collectionDirectory",
        "Personal directory with a private row for a different user.",
    ),
    (
        "collection_items/normal.json",
        "collectionItems",
        "Revision-bound members including an unavailable episode.",
    ),
    (
        "discover/suggestions.json",
        "discoverSuggestions",
        "Explicit run with separate catalog facts and model interpretation.",
    ),
    (
        "search/series_matches.json",
        "searchSeries",
        "Series group with a stronger episode match and a continuation.",
    ),
    (
        "media_references/visible_and_missing.json",
        "mediaReferences",
        "Missing movie and series plus a visible season and episode.",
    ),
    (
        "home_capabilities/source_aware.json",
        "homeCapabilitiesSourceAware",
        "Capabilities choosing the source-aware read with channel resume cards.",
    ),
    (
        "home_capabilities/legacy_home.json",
        "homeCapabilitiesLegacyHome",
        "Capabilities of a server with only the legacy Home.",
    ),
    (
        "home_capabilities/newer_row_sources.json",
        "homeCapabilitiesNewerRowSources",
        "Capabilities whose row sources are a newer version: the legacy read.",
    ),
    (
        "home_capabilities/no_home.json",
        "homeCapabilitiesNoHome",
        "Capabilities without a Home service.",
    ),
    (
        "home_sources/every_row.json",
        "homeSourcesEveryRow",
        "A source-aware Home with every row kind and state.",
    ),
    (
        "home_sources/no_channels_saved.json",
        "homeSourcesNoChannelsSaved",
        "A source-aware Home with no saved Channels configuration.",
    ),
    (
        "home_legacy/legacy.json",
        "homeLegacy",
        "A legacy (schema 1) Home.",
    ),
    (
        "home_legacy/unconfigured_catalog.json",
        "homeLegacyUnconfiguredCatalog",
        "A legacy Home whose catalog is not configured.",
    ),
    (
        "catalog_index/all_libraries.json",
        "catalogIndexAllLibraries",
        "An all-libraries index over two libraries (movies and a series), with its normalized query and observation.",
    ),
    (
        "catalog_index/no_readable_library.json",
        "catalogIndexNoReadableLibrary",
        "The index of an account that may read no library.",
    ),
    (
        "catalog_index_library/movies.json",
        "catalogIndexLibraryMovies",
        "One library's index: library …a1's movies for the default query, with its normalized query and observation.",
    ),
    (
        "catalog_index_capabilities/current.json",
        "catalogIndexCapabilitiesCurrent",
        "The index capabilities this server sends: every sort and filter mode, both reads.",
    ),
    (
        "catalog_index_capabilities/all_libraries_only.json",
        "catalogIndexCapabilitiesAllLibrariesOnly",
        "Index capabilities of a server from before library-scoped indices: the all-libraries read only.",
    ),
    (
        "errors/catalog_index_preparing.json",
        "errorCatalogIndexPreparing",
        "The 409 `catalog_index_preparing` refusal, with `Retry-After: 1`.",
    ),
    (
        "errors/reason_token.json",
        "errorReasonToken",
        "A 409 whose reason is the token `index_changed`.",
    ),
    (
        "errors/reason_prose.json",
        "errorReasonProse",
        "A 404 whose reason is prose.",
    ),
    (
        "media_progress/in_progress.json",
        "mediaProgressInProgress",
        "Progress of an item a quarter watched.",
    ),
    (
        "media_progress/completed_without_progress.json",
        "mediaProgressCompletedWithoutProgress",
        "An item completed without stored progress (0/0, 100%).",
    ),
    (
        "media_progress/unknown_duration.json",
        "mediaProgressUnknownDuration",
        "Progress with no known duration: a null percentage.",
    ),
    (
        "media_progress/no_progress.json",
        "mediaProgressNone",
        "An item with neither progress nor a completion (`data: null`).",
    ),
    (
        "series_watch/started.json",
        "seriesWatchStarted",
        "A series partway through its first season, resuming S1E3.",
    ),
    (
        "series_watch/finished.json",
        "seriesWatchFinished",
        "A finished series with no next episode.",
    ),
    (
        "next_episode/resume.json",
        "nextEpisodeResume",
        "The next episode, S1E3, resuming.",
    ),
    (
        "next_episode/none.json",
        "nextEpisodeNone",
        "A series with no next episode (`data: null`).",
    ),
];

/// One fixture file as a root rendered it.
pub(super) struct Rendered {
    /// `<root>/<name>.json`.
    pub path: String,
    pub status: u16,
    pub retry_after: Option<&'static str>,
    /// The file's whole text.
    pub json: String,
}

/// Check (or write) the iOS copy against every rendered fixture.
pub(super) fn ios(rendered: &[Rendered], files: &mut Files) {
    let copy = Path::new(IOS);
    let mut failures = Vec::new();
    for answer in rendered {
        if !IOS_ANSWERS.iter().any(|(path, ..)| *path == answer.path) {
            failures.push(format!(
                "{}: no Swift constant names this fixture; add it to wire_contract::copies::IOS_ANSWERS",
                answer.path
            ));
        }
    }
    let mut blocks = Vec::new();
    for (path, name, what) in IOS_ANSWERS {
        let Some(answer) = rendered.iter().find(|answer| answer.path == *path)
        else {
            failures.push(format!(
                "{path}: wire_contract::copies::IOS_ANSWERS names no fixture of a root"
            ));
            continue;
        };
        match block(answer, name, what) {
            Ok(block) => blocks.push((*path, *name, block)),
            Err(why) => failures.push(format!("{path}: {why}")),
        }
    }
    if !failures.is_empty() {
        files.failures.extend(failures);
        return;
    }
    let expected = swift(&blocks);
    let present = fs::read_to_string(copy).ok();
    if present.as_deref() == Some(expected.as_str()) {
        return;
    }
    if files.write {
        files.write_file(copy, &expected);
        return;
    }
    let shown = super::relative(copy);
    let Some(present) = present else {
        files.failures.push(format!(
            "{shown}: missing (the iOS test bundle's copy of this corpus); regenerate it with the command below"
        ));
        return;
    };
    // Name the answers that differ, so a reviewer sees which fixture moved.
    let differ: Vec<&str> = blocks
        .iter()
        .filter(|(.., block)| !present.contains(block.as_str()))
        .map(|(path, ..)| *path)
        .collect();
    files.failures.push(format!(
        "{shown}: stale (the iOS test bundle's copy of this corpus differs from the fixtures{}); regenerate it with the command below",
        if differ.is_empty() {
            String::from(" outside the answers")
        } else {
            format!(" in {}", differ.join(", "))
        }
    ));
}

/// One constant: the file's text without its final newline, in a raw string
/// literal indented eight spaces, so `text + "\n"` is the file's bytes.
fn block(answer: &Rendered, name: &str, what: &str) -> Result<String, String> {
    let text = answer
        .json
        .strip_suffix('\n')
        .filter(|text| !text.ends_with('\n'))
        .ok_or("a fixture file ends with exactly one newline")?;
    if text.contains("\"\"\"") || text.contains('\r') {
        return Err(
            "cannot be embedded in a Swift raw string literal: it holds \"\"\" or a carriage return"
                .into(),
        );
    }
    let sha256 = Sha256::digest(answer.json.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let retry_after = answer
        .retry_after
        .map_or_else(|| "nil".to_owned(), |value| format!("\"{value}\""));
    let mut out = format!(
        "    /// `{path}`: {what} ({bytes} bytes)\n    static let {name} = Answer(path: \"{path}\", status: {status}, retryAfter: {retry_after},\n        sha256: \"{sha256}\", text: #\"\"\"\n",
        path = answer.path,
        bytes = answer.json.len(),
        status = answer.status,
    );
    for line in text.split('\n') {
        if !line.is_empty() {
            out.push_str("        ");
            // Spell out every non-ASCII scalar, preserving the exact bytes
            // and normalization of server titles regardless of editor settings.
            // Escape literal backslashes the same way to keep the Swift
            // raw-string escape introducer out of fixture content.
            for ch in line.chars() {
                if ch.is_ascii() && ch != '\\' {
                    out.push(ch);
                } else {
                    out.push_str(&format!("\\#u{{{:x}}}", ch as u32));
                }
            }
        }
        out.push('\n');
    }
    out.push_str("        \"\"\"#)\n");
    Ok(out)
}

fn swift(blocks: &[(&str, &str, String)]) -> String {
    let mut out = String::from(
        "// Generated from crates/ferrex-client-core/fixtures by its wire_contract test (see README.md beside this file); do not edit.

import Foundation

/// ferrex-client-core's fixture corpus, as the server's own types render it
/// (`wire_contract`). Each answer carries the status and `Retry-After` its
/// fixture root decodes it with. The bytes are the fixture files' exactly:
/// each literal plus the file's final newline, whose SHA-256 `sha256` records.
enum ClientCoreCorpus {
    struct Answer: Sendable {
        let path: String
        let status: Int
        let retryAfter: String?
        let sha256: String
        let text: String

        /// The fixture file's bytes.
        var body: Data { Data((text + \"\\n\").utf8) }
    }

",
    );
    for (.., block) in blocks {
        out.push_str(block);
        out.push('\n');
    }
    out.push_str(
        "    /// Every answer above, for the byte check.\n    static let all: [Answer] = [\n",
    );
    for (_, name, _) in blocks {
        out.push_str(&format!("        {name},\n"));
    }
    out.push_str("    ]\n}\n");
    out
}
