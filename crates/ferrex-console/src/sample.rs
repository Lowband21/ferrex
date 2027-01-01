//! A household to try a console with: a server on which people watch, work
//! fails and backups are made.

use crate::{
    access::Access,
    activity,
    ask::{Answer, Ask, Method, Request},
    backup::{self, Backup, Backups, Holds, Why},
    browser::{self, Person},
    clock::Clock,
    connections::{
        self, By, Connected, Connections, Heard, Key, May, NewKey, Program,
        Sight, Target, Used, Wish,
    },
    day::{self, Work as Done},
    desk::{self, Desk, Message},
    health::{self, Health, Need, Remedy, Weight},
    jobs::{self, Failure, Jobs, Regular, Which, Work},
    libraries::{
        self, Disk, Ended, Folder, How, Kind, Libraries, Place, Scan, State,
    },
    log::{self, Level, Line, Page as LogPage},
    machine::{self, Lane, Measurements, Unit},
    origins::{
        self, Offer, Origin, Preview, Refresh, Rule, Section, Titles, Trouble,
    },
    people::{self, Account, Device, Library, People, Role},
    review::{
        self, Candidate, Case, Compared, Effect, Evidence, Fits, Group, Item,
        Review, Verdict,
    },
    rights::{self, Exception},
    shares::{
        self, Asking, Collection, Content, Invited, Limits, Play, Share, Use,
    },
    sharing, sources,
    viewing::{self, Counted, Day, History, Hour, Statistics, Viewing},
};
use chrono::DateTime;
use ferrex_api_types::api::{
    routes::v1::{
        admin::{self, playback},
        images,
    },
    types::{
        playback::{
            ConversionLimits, ConverterStatus, CoverageReason,
            PlaybackActivity, PlaybackCoverage, PlaybackDevice, UnplayableFile,
            Watching, WatchingKey,
        },
        server_changes::{
            ChangeActor, ChangeTarget, ServerChange, ServerChangesPage,
        },
    },
};
use ferrex_model::playback::plan::ReasonKind;
use ferrex_settings::{
    Declared, Layer, Settings, Value, catalog,
    wire::{self, HistoryEntry, SettingsView},
};
use serde::Serialize;
use std::{f32::consts::TAU, sync::LazyLock};
use uuid::Uuid;

/// Friday, 25 December 2026, 19:58 in a place one hour ahead of UTC.
pub const NOW: i64 = 1_798_225_080_000;

/// What somebody may do who looks at a server and changes nothing.
pub fn only_reads() -> Access {
    let rights = ["server:read_settings", "server:read_logs", "users:read"];
    Access::new(false, rights)
}

/// What somebody may do who only looks after accounts.
pub fn only_people() -> Access {
    let all = rights::all();
    let names = all.iter().map(|right| right.name.as_str());
    Access::new(false, names.filter(|name| name.starts_with("users:")))
}

/// The settings of a server whose machine declares some of them, with
/// others set in the console.
pub fn settings(set: &[(&str, Value)]) -> SettingsView {
    let mut declared = Declared {
        by: "NixOS".into(),
        ..Declared::default()
    };
    let known = |key: &str| catalog::find(key).expect("a setting");
    for (key, value) in [
        ("scanning.watch.mode", Value::from("timer")),
        ("scanning.watch.every", Value::from("2m")),
        ("folders.media", Value::from("/mnt/media")),
    ] {
        declared.layer.set(known(key), Some(value));
    }
    declared.locked.insert("folders.media");
    let mut layer = Layer::default();
    layer.set(
        known("metadata.tmdb_key"),
        Some(Value::from("0123456789abcdef0123456789abcdef")),
    );
    for (key, value) in set {
        layer.set(known(key), Some(value.clone()));
    }
    let settings = Settings::new(declared, layer);
    let home = "/var/lib/ferrex".to_owned();
    let mut view = SettingsView::new(&settings, &settings, 7, vec![], home);
    let all = view.sections.iter_mut().flat_map(|one| &mut one.settings);
    for one in all {
        let unfilled = match &*one.key {
            "folders.cache" => "/var/cache/ferrex",
            "folders.images" => "/var/cache/ferrex/images",
            "folders.conversion" => "/var/cache/ferrex/transcode",
            "backup.folder" => "/var/lib/ferrex/backups",
            "discovery.model" => "inception/mercury-3",
            "discovery.provider" => "inception",
            _ => continue,
        };
        one.default_says = Some(unfilled.into());
    }
    view
}

/// The stream with this number.
pub fn key(number: u128) -> WatchingKey {
    WatchingKey {
        user: Uuid::from_u128(number),
        device: Some(Uuid::from_u128(number)),
        file: Uuid::from_u128(number),
    }
}

/// Three people watch.
pub fn activity() -> PlaybackActivity {
    let one = |number: u128, user: &str, device: &str, title: &str| Watching {
        key: Some(key(number)),
        media: Some(Uuid::from_u128(number)),
        backdrop: Some(Uuid::from_u128(number)),
        user: user.into(),
        device: Some(device.into()),
        platform: Some("android-tv".into()),
        title: title.into(),
        position: Some(4_350.0),
        duration: Some(7_020.0),
        plays: "Original".into(),
        converted: false,
        why: None,
        speed: None,
        bit_rate: Some(38_000_000),
    };
    PlaybackActivity {
        watching: vec![
            one(1, "Anna", "Living room", "Arrival"),
            Watching {
                platform: Some("android".into()),
                position: Some(2_900.0),
                plays: "1080p, HDR kept".into(),
                converted: true,
                why: Some("The connection carries 18 Mb/s".into()),
                speed: Some(2.4),
                bit_rate: Some(12_000_000),
                ..one(2, "Ben", "Pixel 9", "Spirited Away")
            },
            Watching {
                platform: Some("linux".into()),
                position: Some(380.0),
                plays: "Sound converted".into(),
                why: Some("TrueHD cannot be played there".into()),
                bit_rate: Some(24_000_000),
                ..one(3, "Clara", "Study", "The Truman Show")
            },
        ],
        conversions: 1,
        room: 4,
        converters: vec![
            ConverterStatus {
                name: "Intel UHD 630".into(),
                about: String::new(),
                works: true,
                state: "in use".into(),
                films: 1,
            },
            ConverterStatus {
                name: "NVIDIA GeForce GTX 1050".into(),
                about: "NVIDIA's video libraries are missing or too old. A \
                        container needs the NVIDIA Container Toolkit with \
                        the driver capability \"video\"."
                    .into(),
                works: false,
                state: "off".into(),
                films: 0,
            },
        ],
        testing: false,
        limits: ConversionLimits::default(),
    }
}

/// Two things need somebody.
pub fn health() -> Health {
    Health {
        version: "0.208.0".into(),
        started_at: "2026-12-21T09:00:00Z".into(),
        address: None,
        needs: vec![
            Need {
                key: "folder:/mnt/media/series-2".into(),
                weight: Weight::Attention,
                since: "2026-12-25T18:42:00Z".into(),
                title: "A folder of Series does not answer".into(),
                detail: "/mnt/media/series-2 cannot be scanned. Its titles \
                         stay in the library for now, but they do not play."
                    .into(),
                remedy: Some(Remedy::LookAgain),
            },
            Need {
                key: "backup:failed".into(),
                weight: Weight::Attention,
                since: "2026-12-25T03:00:00Z".into(),
                title: "The last backup could not be made".into(),
                detail: "The disk is full. The server tries again in an hour."
                    .into(),
                remedy: Some(Remedy::OpenSetting {
                    key: "backup.folder".into(),
                }),
            },
        ],
    }
}

/// Fifteen minutes of a machine that has work to do.
pub fn machine() -> Measurements {
    let wave = |at: usize, turns: f32, low: f32, high: f32| {
        let x = at as f32 / 450.0;
        let slow = (x * turns * TAU).sin() * 0.5 + 0.5;
        let quick = (x * turns * 7.3 * TAU).sin() * 0.12;
        low + (high - low) * (slow + quick).clamp(0.0, 1.0)
    };
    let lane = |id: &str, title: &str, unit, most, turns, low, high| Lane {
        id: id.into(),
        title: title.into(),
        unit,
        most,
        values: (0..450).map(|at| wave(at, turns, low, high)).collect(),
        own: None,
    };
    let gigabytes = |count: f32| count * (1_u64 << 30) as f32;
    let all = f64::from(gigabytes(10.0));
    let (low, high) = (gigabytes(4.8), gigabytes(5.4));
    Measurements {
        last: 450,
        started_at: "2026-12-21T09:00:00Z".into(),
        every_ms: 2_000,
        lanes: vec![
            lane(
                "processor",
                "Processor",
                Unit::Percent,
                None,
                3.0,
                9.0,
                41.0,
            ),
            lane("memory", "Memory", Unit::Bytes, Some(all), 1.0, low, high),
            lane(
                "graphics:0",
                "Graphics",
                Unit::Percent,
                None,
                4.0,
                12.0,
                52.0,
            ),
            lane("disk", "Disk", Unit::BytesPerSecond, None, 6.0, 2e6, 91e6),
            lane(
                "sending",
                "Sending",
                Unit::BitsPerSecond,
                None,
                2.0,
                30e6,
                96e6,
            ),
        ],
    }
}

/// A few minutes of the log.
pub fn log() -> LogPage {
    let said = [
        (
            Level::Info,
            "scan",
            "Films: 12 folders changed, 3 new titles found",
        ),
        (Level::Info, "playback", "playback opened"),
        (Level::Warn, "scan", "The folder does not answer"),
        (Level::Info, "metadata", "3 titles have new artwork"),
        (
            Level::Error,
            "server",
            "a backup could not be written: disk full",
        ),
        (
            Level::Info,
            "sign in",
            "Anna signed in on the living room TV",
        ),
    ];
    let lines = (1..=240_u64).map(|id| {
        let (level, part, text) = said[(id % 6) as usize];
        Line {
            id,
            at: format!("2026-12-25T18:{:02}:{:02}.120Z", id / 60, id % 60),
            level,
            part: part.into(),
            text: text.into(),
            about: vec![("library".into(), "Films".into())],
        }
    });
    LogPage {
        lines: lines.collect(),
        last: 240,
        more: true,
        parts: ["metadata", "playback", "scan", "server", "sign in"]
            .map(String::from)
            .to_vec(),
    }
}

/// A week of backups.
pub fn backups() -> Backups {
    let one = |day: u32, why, watched| Backup {
        name: format!("ferrex-202612{day:02}-030000-schedule.tar"),
        made_at: format!("2026-12-{day:02}T03:00:12Z"),
        why,
        bytes: 48_000_000 + u64::from(day) * 90_000,
        version: "0.208.0".into(),
        holds: Holds {
            people: 6,
            libraries: 4,
            films: 3_412,
            series: 214,
            watched,
            collections: 18,
            channels: 5,
        },
        problem: None,
    };
    Backups {
        folder: "/var/lib/ferrex/backups".into(),
        closed: None,
        next_at: Some("2026-12-26T03:00:00Z".into()),
        busy: None,
        failed: Some("The disk is full".into()),
        restored: None,
        list: vec![
            one(24, Why::Schedule, 8_112),
            Backup {
                made_at: "2026-12-23T20:14:05Z".into(),
                ..one(23, Why::Update, 8_110)
            },
            one(23, Why::Schedule, 8_104),
            one(22, Why::Schedule, 8_097),
            one(12, Why::Asked, 7_990),
        ],
    }
}

/// Two kinds of work go on, and one has failed.
pub fn jobs() -> Jobs {
    let work = |title: &str, running, waiting, now: &str| Work {
        kind: title.into(),
        title: title.into(),
        running,
        waiting,
        later: 0,
        failed: 0,
        done: 1_204,
        now: vec![now.into()],
    };
    Jobs {
        work: vec![
            work("Reading folders", 3, 41, "/mnt/media/films/Arrival (2016)"),
            work(
                "Getting details",
                6,
                212,
                "/mnt/media/series/Dark/S01E04.mkv",
            ),
        ],
        failed: vec![Failure {
            which: Which {
                kind: "metadata".into(),
                library: "1".into(),
                reason: "media_match_ambiguous".into(),
            },
            title: "Getting details".into(),
            library: "Films".into(),
            count: 14,
            at: "2026-12-25T17:12:00Z".into(),
            about: vec!["/mnt/media/films/The Fall/The.Fall.1080p.mkv".into()],
            why: "Several titles fit the name equally well".into(),
        }],
        regular: vec![Regular {
            task: "backup".into(),
            title: "Backup".into(),
            help: "Copies the database.".into(),
            running: false,
            last_at: Some("2026-12-25T03:00:12Z".into()),
            result: Some("Made a backup".into()),
            failed: false,
            next_at: Some("2026-12-26T03:00:00Z".into()),
        }],
    }
}

/// What was watched lately.
pub fn history() -> History {
    let titles = [
        ("Arrival", None, "Original", None),
        ("Dark", Some("S01E04"), "Original", None),
        (
            "Spirited Away",
            None,
            "1080p, HDR kept",
            Some("The connection"),
        ),
        ("The Truman Show", None, "Sound converted", Some("TrueHD")),
    ];
    let viewings = (0..60_usize).map(|at| {
        let (title, episode, plays, why) = titles[at % 4];
        let day = 25 - at / 5;
        Viewing {
            id: at.to_string(),
            person: ["Anna", "Ben", "Clara"][at % 3].into(),
            device: Some(["Living room", "Pixel 9", "Study"][at % 3].into()),
            platform: None,
            title: title.into(),
            episode: episode.map(String::from),
            started_at: format!("2026-12-{day:02}T{:02}:12:00Z", 21 - at % 5),
            ended_at: format!("2026-12-{day:02}T{:02}:50:00Z", 21 - at % 5),
            seconds: 1_400.0 + 700.0 * (at % 9) as f64,
            done: Some(0.4),
            plays: plays.into(),
            converted: at % 4 == 2,
            why: why.map(String::from),
        }
    });
    History {
        viewings: viewings.collect(),
        more: true,
    }
}

/// A month of it, added up.
pub fn statistics() -> Statistics {
    let counted = |some: &[(&str, f64)]| {
        let some = some.iter().map(|(name, hours)| Counted {
            name: (*name).into(),
            seconds: hours * 3_600.0,
            times: (hours * 0.8) as u64 + 1,
        });
        some.collect()
    };
    let by_day = (0..30_u32).filter(|at| at % 11 != 4).map(|at| {
        let day = day_after(at);
        let much = f64::from((at * 7) % 13) + 1.0;
        Day {
            day,
            original: much * 1_900.0,
            converted: if at % 3 == 0 { much * 800.0 } else { 0.0 },
        }
    });
    let by_hour = (1..=7_u8).flat_map(|weekday| {
        (0..24_u8).filter_map(move |hour| {
            let evening = f64::from(hour).mul_add(-1.0, 21.0).abs();
            let much = (6.0 - evening).max(0.0) * f64::from(weekday + 2);
            (much > 0.0).then_some(Hour {
                weekday,
                hour,
                seconds: much * 300.0,
            })
        })
    });
    Statistics {
        days: 30,
        by_day: by_day.collect(),
        by_hour: by_hour.collect(),
        people: counted(&[("Anna", 41.0), ("Ben", 22.5), ("Clara", 9.0)]),
        titles: counted(&[
            ("Dark", 18.0),
            ("Spirited Away", 6.3),
            ("Arrival", 5.8),
            ("The Truman Show", 3.4),
        ]),
        devices: counted(&[("Living room", 52.0), ("Pixel 9", 14.0)]),
        reasons: counted(&[("As it is", 60.0), ("The connection", 9.5)]),
    }
}

/// The day that is so many days after 26 November.
fn day_after(after: u32) -> String {
    match 26 + after {
        day if day <= 30 => format!("2026-11-{day:02}"),
        day => format!("2026-12-{:02}", day - 30),
    }
}

/// Four people, one of whom may not sign in any more.
pub fn people() -> People {
    let role = |id: u128, name: &str, rights: &[&str]| Role {
        id: Uuid::from_u128(id),
        name: name.into(),
        help: None,
        rights: rights.iter().map(|right| (*right).into()).collect(),
    };
    let watching = ["media:stream", "sync:create", "sync:join"];
    let library = |id: u128, name: &str| Library {
        id: Uuid::from_u128(id),
        name: name.into(),
    };
    let device = |id: u128, name: &str, platform: &str, day: u32| Device {
        id: Uuid::from_u128(id),
        name: name.into(),
        platform: Some(platform.into()),
        version: Some("0.209.0".into()),
        seen_at: format!("2026-12-{day:02}T17:40:00Z"),
        address: Some(format!("192.168.1.{}", 20 + id)),
        here: false,
    };
    let decided = |right: &str, allowed, reason: &str| Exception {
        right: right.into(),
        allowed,
        reason: Some(reason.into()),
        by: Some("Anna".into()),
    };
    let account = |id: u128, name: &str, role: u128, day: u32| Account {
        id: Uuid::from_u128(id),
        username: name.to_lowercase(),
        name: name.into(),
        active: true,
        you: false,
        created_at: "2026-03-01T10:00:00Z".into(),
        seen_at: Some(format!("2026-12-{day:02}T18:20:00Z")),
        roles: vec![Uuid::from_u128(role)],
        libraries: None,
        devices: Vec::new(),
        unlisted: 0,
        exceptions: Vec::new(),
    };
    People {
        accounts: vec![
            Account {
                you: true,
                devices: vec![
                    Device {
                        here: true,
                        ..device(2, "Desk", "linux", 25)
                    },
                    device(1, "Living room", "android-tv", 25),
                    Device {
                        version: None,
                        ..device(5, "Safari on iPhone", "ios", 24)
                    },
                ],
                ..account(1, "Anna", 10, 25)
            },
            Account {
                devices: vec![device(3, "Pixel 9", "android", 25)],
                ..account(2, "Ben", 11, 25)
            },
            Account {
                libraries: Some(vec![Uuid::from_u128(21)]),
                devices: vec![device(4, "Tablet", "android", 22)],
                exceptions: vec![
                    decided("users:share_with", true, "Shares with Ben"),
                    decided("sync:create", false, "Not on school days"),
                ],
                ..account(3, "Clara", 11, 22)
            },
            Account {
                active: false,
                ..account(4, "Guest", 11, 3)
            },
        ],
        roles: vec![
            role(10, "admin", &[]),
            role(12, "guest", &watching[..1]),
            role(11, "user", &watching),
        ],
        libraries: vec![
            library(20, "Films"),
            library(21, "Children"),
            library(22, "Series"),
        ],
        rights: rights::all(),
    }
}

/// Three libraries on two disks. One is being scanned, and one has a folder
/// that does not answer.
pub fn libraries() -> Libraries {
    let terabytes = |count: f64| (count * (1_u64 << 40) as f64) as u64;
    let folder = |path: &str, size: f64, disk| Folder {
        path: path.into(),
        wrong: None,
        bytes: terabytes(size),
        disk: Some(disk),
    };
    let ended = |began: &str, at: &str| Ended {
        how: How::Done,
        asked: false,
        began: format!("2026-12-25T{began}Z"),
        at: format!("2026-12-25T{at}Z"),
        folders: 412,
        unchanged: Some(412),
        problems: 0,
        why: None,
        times: 1,
    };
    let library = |id: u128, name: &str, kind| libraries::Library {
        recordings: false,
        id: Uuid::from_u128(id),
        name: name.into(),
        kind,
        on: true,
        watches: true,
        anime: None,
        lookup: None,
        music_lookup: None,
        regular: true,
        every_minutes: 60,
        folders: Vec::new(),
        titles: 0,
        episodes: 0,
        bytes: 0,
        problems: 0,
        doubtful: 0,
        scan: None,
        ended: Vec::new(),
        people: [(1, "Anna"), (2, "Ben")]
            .map(|(id, name)| libraries::Person {
                id: Uuid::from_u128(id),
                name: name.into(),
            })
            .into(),
    };
    let disk = |place: &str, size: f64, free: f64| Disk {
        place: place.into(),
        size: terabytes(size),
        free: terabytes(free),
    };
    let all = vec![
        libraries::Library {
            folders: vec![folder("/mnt/archive/children", 3.4, 1)],
            titles: 318,
            bytes: terabytes(3.4),
            ended: vec![
                Ended {
                    times: 14,
                    ..ended("04:00:00", "18:00:09")
                },
                Ended {
                    how: How::Stopped,
                    asked: true,
                    folders: 120,
                    unchanged: Some(118),
                    ..ended("03:51:00", "03:52:30")
                },
            ],
            ..library(21, "Children", Kind::Films)
        },
        libraries::Library {
            folders: vec![folder("/mnt/media/films", 5.1, 0)],
            titles: 1_204,
            bytes: terabytes(5.1),
            problems: 14,
            scan: Some(Scan {
                state: State::Running,
                since: "2026-12-25T18:56:00Z".into(),
                done: 312,
                total: 1_204,
                now: Some("/mnt/media/films/Paddington 2 (2017)".into()),
                problems: 2,
            }),
            ended: vec![Ended {
                folders: 1_201,
                unchanged: Some(1_189),
                problems: 12,
                asked: true,
                ..ended("16:10:00", "16:14:20")
            }],
            ..library(20, "Films", Kind::Films)
        },
        libraries::Library {
            folders: vec![
                folder("/mnt/media/series", 4.6, 0),
                Folder {
                    wrong: Some("does not answer".into()),
                    disk: None,
                    ..folder("/mnt/media/series-2", 1.9, 0)
                },
            ],
            titles: 87,
            episodes: 3_411,
            bytes: terabytes(6.5),
            ended: vec![Ended {
                how: How::Failed,
                why: Some("a folder does not answer".into()),
                unchanged: None,
                ..ended("18:41:00", "18:42:00")
            }],
            ..library(22, "Series", Kind::Series)
        },
    ];
    let disks = vec![
        disk("/mnt/media", 14.0, 2.4),
        disk("/mnt/archive", 4.0, 0.07),
    ];
    Libraries {
        all,
        disks,
        presets: Vec::new(),
        anime_lookup: false,
        from_sources: true,
        music_lookup: false,
        music_progress: Vec::new(),
    }
}

/// A day on which one backup failed.
pub fn day() -> day::Day {
    let work = |kind, about: &str, began: &str, ended: &str| Done {
        kind,
        about: about.into(),
        began: began.into(),
        ended: Some(ended.into()),
        failed: false,
        times: 1,
    };
    let scan = |about: &str, began: &str, ended: &str, times| Done {
        times,
        ..work(day::Kind::Scan, about, began, ended)
    };
    let film = |about: &str, began: &str, ended: &str| {
        work(day::Kind::Conversion, about, began, ended)
    };
    let night = "2026-12-25T03:00:00Z";
    day::Day {
        done: vec![
            scan("Series", "2026-12-24T19:12:00Z", "2026-12-25T17:12:00Z", 23),
            Done {
                ended: None,
                ..scan("Films", "2026-12-25T18:30:00Z", "", 1)
            },
            film(
                "Arrival for Ben",
                "2026-12-24T20:50:00Z",
                "2026-12-24T22:02:00Z",
            ),
            film(
                "Dark for Clara",
                "2026-12-25T11:50:00Z",
                "2026-12-25T13:20:00Z",
            ),
            Done {
                ended: None,
                ..film("Spirited Away for Ben", "2026-12-25T18:12:00Z", "")
            },
            work(day::Kind::Upkeep, "Upkeep", night, night),
            Done {
                failed: true,
                ..work(day::Kind::Backup, "Backup", night, night)
            },
        ],
    }
}

/// Where somebody chooses a folder for a new library.
pub fn place() -> Place {
    Place {
        path: "/mnt/media".into(),
        above: None,
        folders: ["Concerts", "Films", "Series", "Series-2"]
            .map(String::from)
            .into(),
        more: 0,
        files: 0,
    }
}

/// Where a poster of this household is.
pub fn poster(number: u128) -> String {
    let id = Uuid::from_u128(number);
    images::IID_ITEM.replace("{iid}", &id.to_string())
}

/// Files that need somebody.
pub fn review() -> Review {
    let (films, series) = (20, 22);
    let item = |id: &str, name: &str, why: &str, library| Item {
        id: id.into(),
        group: Group::Unmatched,
        name: name.into(),
        why: why.into(),
        library: Uuid::from_u128(library),
        poster: None,
        best: None,
        is_short: false,
        local_version: None,
        local_episode_of: None,
    };
    let counted = |(group, count)| review::Counted { group, count };
    let groups = [
        (Group::Unmatched, 6),
        (Group::Doubtful, 8),
        (Group::Unreadable, 2),
        (Group::Details, 3),
        (Group::Decided, 12),
    ];
    let office = "The Office 1\u{d7}04";
    let items = vec![
        Item {
            poster: Some(poster(4)),
            best: Some("The Fall (2006)".into()),
            ..item("the-fall", "The Fall", "Two films have this title", films)
        },
        item(
            "s02e14",
            "S02E14E15 part 2",
            "Episode number is unclear",
            series,
        ),
        item("export", "holiday_export_final", "Nothing found", films),
        item("himmel", "Der Himmel ueber", "Name was cut short", films),
        item("extras", "Extras disc 3", "Not a film or episode", series),
        item("office", office, "Two series have this title", series),
    ];
    Review {
        releases: Vec::new(),
        groups: groups.map(counted).into(),
        libraries: 2,
        items,
        next: None,
    }
}

/// Everything about two of them: one with two titles that fit, and one
/// without any.
pub fn cases() -> Vec<Case> {
    let compared = |fits: [Fits; 5]| {
        let evidence = [
            Evidence::Title,
            Evidence::Year,
            Evidence::Length,
            Evidence::Spoken,
            Evidence::Notes,
        ];
        let compared = evidence.into_iter().zip(fits);
        let compared =
            compared.map(|(evidence, fits)| Compared { evidence, fits });
        compared.collect::<Vec<_>>()
    };
    let title = Candidate {
        tmdb: 14_784,
        title: "The Fall".into(),
        year: Some(2006),
        note: None,
        by: Some("Tarsem Singh".into()),
        minutes: Some(117),
        spoken: vec!["English".into()],
        poster: Some(poster(4)),
        backdrop: Some(activity::picture(Uuid::from_u128(5))),
        story: None,
        here: None,
        fits: compared([
            Fits::Same,
            Fits::Unknown,
            Fits::Same,
            Fits::Same,
            Fits::Unknown,
        ]),
    };
    let other = Candidate {
        tmdb: 652_004,
        year: Some(2019),
        note: Some("Short film".into()),
        by: Some("Jonathan Glazer".into()),
        minutes: Some(7),
        spoken: Vec::new(),
        poster: None,
        backdrop: None,
        fits: compared([
            Fits::Same,
            Fits::Unknown,
            Fits::Different,
            Fits::Unknown,
            Fits::Unknown,
        ]),
        ..title.clone()
    };
    let items = review().items;
    let can = vec![Verdict::LookAgain, Verdict::Ignore];
    vec![
        Case {
            shoko: None,
            local_title: None,
            item: items[0].clone(),
            hint: Some("The length points to 2006".into()),
            story: "Both films fit the name equally well, so Ferrex asked \
                    instead of guessing."
                .into(),
            file: review::File {
                name: "The.Fall.1080p.BluRay.mkv".into(),
                place: "Films / The Fall".into(),
                path: "/mnt/media/films/The Fall/The.Fall.1080p.BluRay.mkv"
                    .into(),
                title: Some("The Fall".into()),
                minutes: Some(117),
                spoken: vec!["English".into()],
                ..review::File::default()
            },
            candidates: vec![title, other],
            now: None,
            can: can.clone(),
        },
        Case {
            shoko: None,
            local_title: None,
            item: items[2].clone(),
            hint: None,
            story: "No film at TMDB has a name like this. If it is a video of \
                    your own, it can stay as it is named."
                .into(),
            file: review::File {
                name: "holiday_export_final.mp4".into(),
                place: "Films".into(),
                path: "/mnt/media/films/holiday_export_final.mp4".into(),
                title: Some("holiday export final".into()),
                minutes: Some(14),
                ..review::File::default()
            },
            candidates: Vec::new(),
            now: None,
            can,
        },
    ]
}

/// What it changes that the first one is the older film.
pub fn effect() -> Effect {
    Effect {
        files: 1,
        folder: Some("The Fall (2006)".into()),
        program: Some("Film finder".into()),
        ..Effect::default()
    }
}

/// What Anna and the server changed.
pub fn changes() -> ServerChangesPage {
    let change = |id: u128, day: u32, action: &str, summary: &str| {
        let at = format!("2026-12-{day:02}T18:10:00Z");
        ServerChange {
            id: Uuid::from_u128(id),
            changed_at: at.parse().unwrap_or_default(),
            actor: Some(ChangeActor {
                id: Some(Uuid::from_u128(1)),
                name: "anna".into(),
            }),
            address: Some("192.168.1.20".into()),
            device: Some("Desk".into()),
            action: action.into(),
            target: ChangeTarget {
                kind: action.split('.').next().unwrap_or_default().into(),
                id: None,
                name: None,
            },
            summary: summary.into(),
            before: None,
            after: None,
            withheld: false,
        }
    };
    let folders =
        |folders: &[&str]| Some(serde_json::json!({ "folders": folders }));
    let films = "Changed the library Films";
    let backup = "Made a backup before an update";
    ServerChangesPage {
        changes: vec![
            ServerChange {
                before: folders(&["/mnt/media/films"]),
                after: folders(&["/mnt/media/films", "/mnt/archive/films"]),
                ..change(1, 25, "library.update", films)
            },
            change(2, 24, "user.create", "Created the account clara"),
            change(3, 24, "playback.stop", "Stopped Arrival for Ben"),
            ServerChange {
                actor: None,
                address: None,
                device: None,
                ..change(4, 22, "backup.create", backup)
            },
        ],
        next_cursor: Some("older".into()),
    }
}

/// One program works, another has a folder that nobody knows here, a third
/// one was set up by hand, messages to a channel do not arrive, and one key
/// has lost whoever made it.
pub fn connections() -> Connections {
    let folder = |there: &str, here: Option<&str>, library: Option<&str>| {
        connections::Folder {
            there: there.into(),
            here: here.map(str::to_owned),
            library: library.map(str::to_owned),
        }
    };
    let films = Program {
        id: "film-finder-5ij2".into(),
        name: "Film finder".into(),
        brings: vec![Kind::Films],
        version: Some("3.14.2".into()),
        address: "http://nas:8080".into(),
        reach: "http://192.168.1.5:3000".into(),
        folders: vec![
            folder("/movies", Some("/mnt/media/films"), Some("Films")),
            folder(
                "/children",
                Some("/mnt/archive/children"),
                Some("Children"),
            ),
        ],
        hidden: 0,
        heard_at: Some("2026-12-25T18:45:00Z".into()),
        heard_of: Some(Heard {
            title: "Heat (1995)".into(),
            found: true,
        }),
        problem: None,
    };
    let series = Program {
        id: "series-finder-b7xq".into(),
        name: "Series finder".into(),
        brings: vec![Kind::Series],
        version: Some("2.0.11".into()),
        address: "http://nas:8081".into(),
        folders: vec![
            folder("/tv", Some("/mnt/media/series"), Some("Series")),
            folder("/anime", Some("/mnt/media/anime"), None),
            folder("/lessons", None, None),
        ],
        heard_at: None,
        heard_of: None,
        ..films.clone()
    };
    let recorder = Program {
        id: "tv-recorder-k2fe".into(),
        name: "TV recorder".into(),
        brings: vec![Kind::Films, Kind::Series],
        version: None,
        address: String::new(),
        folders: vec![folder(
            "D:\\Recordings",
            Some("/mnt/archive/films"),
            Some("Films"),
        )],
        heard_at: Some("2026-12-23T17:20:00Z".into()),
        heard_of: Some(Heard {
            title: "Stalker (1979)".into(),
            found: true,
        }),
        ..films.clone()
    };
    let phone = Target {
        id: "phone-7abc".into(),
        name: "Phone".into(),
        by: By::Ntfy,
        address: "https://ntfy.sh/attic-8Fq2v".into(),
        user: String::new(),
        has_password: true,
        from: String::new(),
        to: Vec::new(),
        wants: vec![Wish::Needs, Wish::Well, Wish::Device],
        arrived_at: Some("2026-12-25T18:42:40Z".into()),
        waiting: 0,
        problem: None,
    };
    let family = Target {
        id: "family-q2mn".into(),
        name: "Family".into(),
        by: By::Discord,
        address: "https://discord.com/api/webhooks/2237/...".into(),
        has_password: false,
        wants: vec![Wish::Titles],
        arrived_at: Some("2026-12-22T20:10:00Z".into()),
        waiting: 3,
        problem: Some(
            "Discord does not know this webhook any more. Make a new one"
                .into(),
        ),
        ..phone.clone()
    };
    let key = |id: &str, name: &str, may| Key {
        id: id.into(),
        name: name.into(),
        may,
        made_at: Some("2026-11-03T10:00:00Z".into()),
        made_by: Some("Anna".into()),
        used: None,
        problem: None,
    };
    let homepage = Key {
        used: Some(Used {
            at: "2026-12-25T18:57:40Z".into(),
            from: Some("192.168.1.20".into()),
            by: Some("Homepage/1.0".into()),
        }),
        ..key("homepage-k3f9", "Homepage", May::Look)
    };
    let script = Key {
        made_by: Some("Guest".into()),
        problem: Some("Guest, who made it, is no administrator now".into()),
        ..key("nightly-script-t4ze", "Nightly script", May::Scan)
    };
    Connections {
        file: "/var/lib/ferrex/connections.toml".into(),
        keys: vec![homepage, script],
        music_sources: vec![],
        targets: vec![phone, family],
        programs: vec![films, series, recorder],
    }
}

/// What becomes of the program that somebody sets up by hand.
pub fn connected() -> Connected {
    let key = "ferrex_v3tn8dy4rw6kp2mhx7qcz5bgj9fsa3eu";
    let events = connections::EVENTS.replace("{id}", "tv-recorder-k2fe");
    Connected {
        connections: connections(),
        enter: Some(format!("http://192.168.1.5:3000{events}?apikey={key}")),
    }
}

/// What a look at the first program finds, before it is connected.
pub fn sight() -> Sight {
    let films = connections().programs.remove(0);
    let mut folders = films.folders;
    folders[1] = connections::Folder {
        there: "/movies-4k".into(),
        here: None,
        library: None,
    };
    Sight {
        brings: films.brings,
        name: films.name,
        version: films.version.unwrap_or_default(),
        address: films.address,
        reach: films.reach,
        folders,
        hidden: films.hidden,
    }
}

/// A key that was just made.
pub fn new_key() -> NewKey {
    NewKey {
        id: "homepage-k3f9".into(),
        key: "ferrex_q7m2xk5vtd4hn3wza6bcpf2jre5ysg7u".into(),
    }
}

/// Four sources: one that works, one whose catalogue somebody goes through
/// for the first time, one that has changed its password and that only two
/// people may watch from, and the server of a friend who has not agreed yet.
pub fn origins() -> Vec<Origin> {
    let last = Refresh {
        began_at: "2026-12-25T15:40:00Z".into(),
        ended_at: Some("2026-12-25T15:42:10Z".into()),
        why: None,
        is_complete: true,
        listed: 13_460,
        added: 120,
        withdrawn: 14,
        held_back: 0,
        unreadable: 3,
        came_in: Some(4),
        expected: None,
    };
    let provider = Origin {
        id: Uuid::from_u128(300),
        kind: origins::Kind::Xtream,
        name: "North TV".into(),
        address: "http://tv.example.org:8080/".into(),
        enabled: true,
        live: false,
        allowed_streams: Some(2),
        stream_limit: None,
        streams_in_use: 1,
        viewers: None,
        access_ends: Some("2027-03-14T00:00:00Z".into()),
        answered_at: Some("2026-12-25T18:46:00Z".into()),
        trouble: None,
        titles: Titles {
            films: 12_340,
            series: 1_120,
            films_taken: 612,
            episodes_taken: 3_411,
            series_taken: 48,
            films_unclear: 20,
            series_unclear: 3,
        },
        refresh: Some(last.clone()),
        code: None,
        rules: 2,
        next_look: Some("2026-12-26T03:40:00Z".into()),
        now: vec![origins::Watching {
            user: Uuid::from_u128(2),
            name: "Marta".into(),
            title: "The Bridge".into(),
            episode: Some("S01E03".into()),
            height: Some(1_080),
        }],
    };
    let new = Origin {
        id: Uuid::from_u128(301),
        name: "Film shelf".into(),
        address: "https://films.example.org/".into(),
        allowed_streams: None,
        streams_in_use: 0,
        access_ends: None,
        titles: Titles {
            films: 4_120,
            ..Titles::default()
        },
        refresh: Some(Refresh {
            began_at: "2026-12-25T18:57:20Z".into(),
            ended_at: None,
            is_complete: false,
            listed: 4_120,
            added: 4_120,
            withdrawn: 0,
            unreadable: 0,
            came_in: None,
            expected: Some(9_300),
            ..last.clone()
        }),
        rules: 0,
        next_look: None,
        now: Vec::new(),
        ..provider.clone()
    };
    let refused = "It does not accept the user name and password. Enter them \
                   again.";
    let old = Origin {
        id: Uuid::from_u128(302),
        name: "Old account".into(),
        address: "http://old.example.org/".into(),
        streams_in_use: 0,
        viewers: Some(vec![Uuid::from_u128(1), Uuid::from_u128(2)]),
        titles: Titles {
            films: 3_020,
            films_taken: 41,
            ..Titles::default()
        },
        trouble: Some(Trouble {
            code: "source-sign-in".into(),
            why: refused.into(),
            since: "2026-12-24T15:40:05Z".into(),
        }),
        refresh: Some(Refresh {
            why: Some(refused.into()),
            is_complete: false,
            listed: 0,
            added: 0,
            withdrawn: 0,
            unreadable: 0,
            came_in: None,
            ..last
        }),
        rules: 1,
        now: Vec::new(),
        ..provider.clone()
    };
    let friend = Origin {
        id: Uuid::from_u128(303),
        kind: origins::Kind::Peer,
        name: "Cinema Berg".into(),
        address: "ferrex://connect/v1/eyJzZXJ2ZXIiOiJiZXJnIn0".into(),
        allowed_streams: None,
        streams_in_use: 0,
        access_ends: None,
        answered_at: None,
        titles: Titles::default(),
        trouble: Some(Trouble {
            code: "source-waiting".into(),
            why: "Its owner has not agreed yet. Compare the digits with them."
                .into(),
            since: "2026-12-25T18:50:00Z".into(),
        }),
        refresh: None,
        code: Some("314 159".into()),
        rules: 0,
        next_look: None,
        now: Vec::new(),
        ..provider.clone()
    };
    vec![provider, new, old, friend]
}

/// What three friends may use here: one watches, one asks to get in and one
/// has enough.
pub fn shares() -> Vec<Share> {
    let share = Share {
        id: Uuid::from_u128(500),
        name: "Ben and his family".into(),
        own_name: "Attic".into(),
        stage: shares::Stage::Active,
        caller_name: Some("Cinema Berg".into()),
        code: None,
        invitation_ends: None,
        asked_at: Some("2026-11-28T17:00:00Z".into()),
        agreed_at: Some("2026-11-28T17:20:00Z".into()),
        ended_at: None,
        ended_by_them: false,
        limits: Limits {
            streams: 2,
            viewers: Some(5),
            max_height: Some(1_080),
            ends_at: Some("2027-01-31T23:00:00Z".into()),
        },
        streams_in_use: 1,
    };
    let asks = Share {
        id: Uuid::from_u128(501),
        name: "Clara".into(),
        stage: shares::Stage::Asked,
        caller_name: Some("Clara's flat".into()),
        code: Some("271 828".into()),
        asked_at: Some("2026-12-25T18:40:00Z".into()),
        agreed_at: None,
        limits: Limits {
            viewers: None,
            max_height: None,
            ends_at: None,
            ..share.limits.clone()
        },
        streams_in_use: 0,
        ..share.clone()
    };
    let ended = Share {
        id: Uuid::from_u128(502),
        name: "Old neighbours".into(),
        stage: shares::Stage::Ended,
        caller_name: Some("Number 12".into()),
        ended_at: Some("2026-12-23T18:00:00Z".into()),
        ended_by_them: true,
        ..asks.clone()
    };
    let ended = Share {
        code: None,
        ..ended
    };
    vec![share, asks, ended]
}

/// What is in the first one, and what was watched.
pub fn used() -> Use {
    let films = Uuid::from_u128(20);
    let title = |id: u128, title: &str, series, library| shares::Title {
        id: Uuid::from_u128(id),
        series,
        title: title.into(),
        year: Some(2017),
        library,
        poster: None,
    };
    let titles = vec![
        title(510, "Paddington 2", false, films),
        title(511, "Dark", true, Uuid::from_u128(22)),
    ];
    let play = |alias: &str, title: &str, began: &str, bytes| Play {
        alias: alias.into(),
        title: title.into(),
        began_at: format!("2026-12-{began}:00Z"),
        last_at: format!("2026-12-{began}:59Z"),
        bytes,
    };
    Use {
        content: Content {
            libraries: vec![films],
            collections: vec![collections()[0].id],
            films: vec![(titles[0].id, false)],
            series: vec![(titles[1].id, true)],
        },
        titles,
        plays: vec![
            play("Blue Fox", "Heat (1995)", "25T18:10", 4_509_715_661),
            play("Quiet Owl", "Dark, S01E02", "24T19:30", 1_610_612_736),
            play("Blue Fox", "Thief (1981)", "20T20:05", 7_516_192_768),
        ],
        ..Use::default()
    }
}

/// The collections that can be shared.
pub fn collections() -> Vec<Collection> {
    let all = [(520, "Long evenings", 14), (521, "For the children", 32)];
    let all = all.map(|(id, title, titles)| Collection {
        id: Uuid::from_u128(id),
        title: title.into(),
        titles,
        libraries: Vec::new(),
    });
    all.into()
}

/// Titles of this server that somebody finds to share.
pub fn shared_titles() -> Vec<shares::Title> {
    let title =
        |id: u128, title: &str, series, year, library: u128| shares::Title {
            id: Uuid::from_u128(id),
            series,
            title: title.into(),
            year: Some(year),
            library: Uuid::from_u128(library),
            poster: None,
        };
    vec![
        title(512, "Heat", false, 1995, 20),
        title(513, "Heated", true, 2020, 22),
    ]
}

/// A new share with the only copy of its invitation.
pub fn invited() -> Invited {
    let share = Share {
        id: Uuid::from_u128(503),
        name: "Dana".into(),
        stage: shares::Stage::Invited,
        caller_name: None,
        code: None,
        invitation_ends: Some("2027-01-01T18:58:00Z".into()),
        ..shares().remove(1)
    };
    let link = "ferrex://share/v1/eyJzZXJ2ZXIiOnsic2VydmVyX2lkIjoiNmYxYjZkNmMt\
                MzU0Yi00YzhkLTlkNzEtNWM0Yjc4ZTBhMWQyIn0sIm5hbWUiOiJBdHRpYyIsIn\
                NlY3JldCI6InE3bTJ4azV2dGQ0aG4zd3phNmJjcGYyanJlNXlzZzd1In0";
    Invited {
        share,
        link: link.into(),
    }
}

/// What comes of an invitation that somebody uses.
pub fn asking() -> Asking {
    Asking {
        origin: Uuid::from_u128(303),
        code: "314 159".into(),
    }
}

/// What the login of the first one may do.
pub fn account() -> origins::Account {
    let one = origins().remove(0);
    origins::Account {
        allowed_streams: one.allowed_streams,
        access_ends: one.access_ends,
        films: Some(one.titles.films),
        series: Some(one.titles.series),
    }
}

/// The parts of its catalogue.
pub fn sections() -> Vec<Section> {
    let section = |key: &str, series, name: &str, titles| Section {
        key: key.into(),
        series,
        name: name.into(),
        titles,
        taken: Some(titles / 6),
        unclear: titles / 900,
    };
    vec![
        section("1", false, "Crime", 1_812),
        section("2", false, "Drama", 4_066),
        section("3", false, "Children", 940),
        section("4", false, "4K", 730),
        section("5", false, "Classics", 1_205),
        section("1", true, "Drama", 610),
        section("2", true, "Documentaries", 188),
    ]
}

/// Some films in it: one that a rule has taken, one that somebody left out,
/// one that somebody picked, one that nobody can name and one that no rule
/// wants.
pub fn offers() -> Vec<Offer> {
    let offer =
        |id: u128, name: &str, title: &str, year, section: &str| Offer {
            id: Uuid::from_u128(id),
            name: name.into(),
            title: title.into(),
            year: Some(year),
            language: Some("en".into()),
            height: Some(1_080),
            hdr: false,
            adult: false,
            sections: vec![section.into()],
            tmdb_id: None,
            is_doubtful: false,
            take: None,
            is_taken: false,
            origin: Some(Uuid::from_u128(300)),
            series: false,
            cover: None,
            standing: None,
            rule: None,
            doubt: None,
        };
    vec![
        Offer {
            height: Some(2_160),
            hdr: true,
            sections: vec!["1".into(), "4".into()],
            tmdb_id: Some(949),
            is_taken: true,
            ..offer(400, "EN - Heat (1995) [4K HDR]", "Heat", 1995, "1")
        },
        Offer {
            language: Some("de".into()),
            take: Some(false),
            ..offer(401, "DE - Metropolis (1927)", "Metropolis", 1927, "5")
        },
        Offer {
            take: Some(true),
            ..offer(402, "EN - Paddington (2014)", "Paddington", 2014, "3")
        },
        Offer {
            language: None,
            height: None,
            is_doubtful: true,
            ..offer(403, "The Fall (2008)", "The Fall", 2008, "2")
        },
        offer(404, "EN - Thief (1981)", "Thief", 1981, "1"),
    ]
}

/// Titles that the one could be which nobody can name.
pub fn titles() -> Vec<Candidate> {
    cases().remove(0).candidates
}

/// What is taken from it: films of two sections, and only the series that
/// somebody picks.
pub fn rules() -> Vec<Rule> {
    let films = Rule {
        series: false,
        library: Uuid::from_u128(20),
        sections: Some(vec!["1".into(), "4".into()]),
        languages: Some(vec!["en".into()]),
        min_height: Some(1_080),
        adult: false,
        unsure: false,
    };
    let series = Rule {
        series: true,
        library: Uuid::from_u128(22),
        sections: Some(Vec::new()),
        languages: None,
        min_height: None,
        ..films.clone()
    };
    vec![films, series]
}

/// What such rules would take.
pub fn preview() -> Preview {
    Preview {
        taken: 1_204,
        here: 311,
        doubtful: 12,
        untold: 87,
        ..Preview::default()
    }
}

/// Devices that have played something.
pub fn devices() -> Vec<PlaybackDevice> {
    let names = [
        ("Living room", "android-tv", 1),
        ("Pixel 9", "android", 3),
        ("Study", "linux", 60 * 26),
    ];
    let devices = names.into_iter().enumerate();
    let devices = devices.map(|(at, (name, platform, minutes))| {
        let seen = NOW - minutes * 60_000;
        PlaybackDevice {
            id: Uuid::from_u128(at as u128 + 1),
            name: name.into(),
            platform: Some(platform.into()),
            seen_at: DateTime::from_timestamp_millis(seen).unwrap_or_default(),
        }
    });
    devices.collect()
}

/// How the library plays on a phone.
pub fn coverage() -> PlaybackCoverage {
    let reason = |kind, detail: Option<&str>, files| CoverageReason {
        kind,
        detail: detail.map(String::from),
        files,
    };
    PlaybackCoverage {
        original: 3_104,
        repackaged: 212,
        audio_converted: 418,
        video_converted: 1_160,
        unplayable: 2,
        waiting: 41,
        unreadable: 3,
        reasons: vec![
            reason(ReasonKind::VideoSize, Some("2160p"), 812),
            reason(ReasonKind::AudioCodec, Some("TrueHD"), 418),
            reason(ReasonKind::Hdr, Some("Dolby Vision"), 348),
        ],
        unplayable_files: vec![UnplayableFile {
            media_file_id: Uuid::from_u128(9),
            filename: "home-video-1999.rm".into(),
            reasons: Vec::new(),
        }],
    }
}

/// An independently reviewed cut and one possible late scene.
pub fn marker_file() -> review::markers::MarkerReview {
    use ferrex_model::playback::cues::{CUES_VERSION, PlaybackCues};
    use review::markers::{MarkerReview, Segment, SegmentKind, Suggestion};
    let file_id = Uuid::from_u128(250);
    let revision = Uuid::from_u128(251);
    MarkerReview {
        file_id,
        revision,
        reports: vec![],
        duration_ms: 7_200_000,
        chapters: vec![Segment {
            kind: SegmentKind::Credits,
            start_ms: 6_600_000,
            end_ms: 7_200_000,
        }],
        suggestions: vec![Suggestion {
            segment: Segment {
                kind: SegmentKind::ExtraScene,
                start_ms: 7_165_000,
                end_ms: 7_185_000,
            },
            evidence: review::markers::Evidence::Interruption,
            safe: None,
            theme_id: None,
            video: 0,
            audio: Some(1),
        }],
        saved: None,
        can_undo: false,
        changed_cut: false,
        playback: PlaybackCues {
            version: CUES_VERSION,
            file_id,
            revision,
            session: None,
            duration_ms: 7_200_000,
            first_credits_ms: Some(6_600_000),
            finish_at_ms: None,
            last_position_ms: None,
            scene_hint: true,
            offers: vec![],
            scenes: vec![],
        },
    }
}

/// A generated jump is on hold while an operator checks a possible scene.
pub fn reported_marker_file() -> review::markers::MarkerReview {
    use review::markers::{CueKind, ReportedTiming, TimingIssue};
    let mut file = marker_file();
    file.file_id = Uuid::from_u128(252);
    file.revision = Uuid::from_u128(253);
    file.playback.file_id = file.file_id;
    file.playback.revision = file.revision;
    file.reports = vec![ReportedTiming {
        kind: CueKind::Credits,
        from_ms: 6_600_800,
        to_ms: 7_184_200,
        issue: TimingIssue::MissedScene,
        generated: true,
    }];
    file
}

/// A small marker coverage report for the first library.
pub fn marker_library() -> review::markers::MarkerLibrary {
    use review::markers::{MarkerFile, MarkerLibrary};
    let file = marker_file();
    let reported = reported_marker_file();
    MarkerLibrary {
        library_id: libraries().all[0].id,
        policy: Default::default(),
        files: vec![
            MarkerFile {
                file_id: reported.file_id,
                season: None,
                revision: Some(reported.revision),
                duration_ms: Some(reported.duration_ms),
                name: "After the Rain".into(),
                chapters: 1,
                recognized: 1,
                suggestions: 1,
                edited: false,
                queued: false,
                failed: false,
                reported: true,
            },
            MarkerFile {
                file_id: file.file_id,
                season: None,
                reported: false,
                revision: Some(file.revision),
                duration_ms: Some(file.duration_ms),
                name: "The Last Reel".into(),
                chapters: 4,
                recognized: 1,
                suggestions: 1,
                edited: false,
                queued: false,
                failed: false,
            },
        ],
        next: None,
        total: 318,
        reported: 1,
        with_chapters: 114,
        recognized: 57,
        with_suggestions: 18,
        queued: 4,
        failed: 1,
        cache_bytes: 24 << 20,
        estimated_read_bytes: 96 << 30,
    }
}

/// One episode awaiting inspection, with the scope of its whole season.
pub fn marker_series() -> review::markers::MarkerLibrary {
    use review::markers::{MarkerFile, MarkerLibrary, MarkerSeason};
    MarkerLibrary {
        library_id: libraries().all[2].id,
        policy: Default::default(),
        files: vec![MarkerFile {
            file_id: Uuid::from_u128(260),
            name: "North Station · S02E03".into(),
            season: Some(MarkerSeason {
                series_id: Uuid::from_u128(261),
                number: 2,
                files: 12,
                estimated_read_bytes: 4 << 30,
            }),
            revision: None,
            duration_ms: None,
            chapters: 0,
            recognized: 0,
            suggestions: 0,
            edited: false,
            queued: false,
            failed: false,
            reported: false,
        }],
        next: None,
        total: 3_411,
        reported: 0,
        with_chapters: 680,
        recognized: 217,
        with_suggestions: 158,
        queued: 0,
        failed: 0,
        cache_bytes: 85 << 20,
        estimated_read_bytes: 984 << 30,
    }
}

/// A server's answer with something in it.
pub fn answer(data: &impl Serialize) -> String {
    let data = serde_json::to_value(data).unwrap_or_default();
    serde_json::json!({ "status": "success", "data": data }).to_string()
}

/// What a server with this household answers when it is asked something.
pub fn reply(request: &Request) -> Option<Answer> {
    if matches!(request.ask, Ask::Review(_, review::About::MarkerEdge)) {
        use ferrex_api_types::api::types::playback::markers::{
            EdgeRequest, MarkerEdge,
        };
        let query: EdgeRequest =
            serde_json::from_str(request.body.as_deref()?).ok()?;
        let current = if query.revision == reported_marker_file().revision {
            reported_marker_file()
        } else {
            marker_file()
        };
        let at_ms = query.at_ms;
        let from_ms = at_ms.saturating_sub(2_000);
        let to_ms = current.duration_ms.min(at_ms.saturating_add(2_000));
        let image = neutral_still();
        let frames = [at_ms.saturating_sub(40), at_ms.saturating_add(40)]
            .into_iter()
            .filter(|at| (from_ms..to_ms).contains(at))
            .map(|at| (at, image.clone()))
            .collect();
        return Some(Ok((
            200,
            answer(&MarkerEdge {
                file_id: current.file_id,
                revision: current.revision,
                at_ms,
                from_ms,
                to_ms,
                frames,
                audio: None,
            }),
        )));
    }
    if request.method == Method::Post
        && matches!(request.ask, Ask::Review(_, review::About::MarkerFile))
    {
        let edit: review::markers::EditMarkers =
            serde_json::from_str(request.body.as_deref()?).ok()?;
        let mut file = if edit.revision == reported_marker_file().revision {
            reported_marker_file()
        } else {
            marker_file()
        };
        match edit.change {
            review::markers::MarkerChange::Preview { .. } => {
                return Some(Ok((200, answer(&file))));
            }
            review::markers::MarkerChange::DismissReports
                if !file.reports.is_empty() =>
            {
                file.reports.clear();
                file.revision = Uuid::from_u128(254);
                file.playback.revision = file.revision;
                return Some(Ok((200, answer(&file))));
            }
            _ => {}
        }
    }
    static ANSWERS: LazyLock<Vec<(String, String)>> = LazyLock::new(answers);
    let address = request.path.split('?').next()?;
    let mut all = ANSWERS.iter();
    let (_, known) = all.find(|(known, _)| known == address)?;
    let by_hand = || {
        let body = request.body.as_deref().unwrap_or_default();
        body.contains(r#""address":"""#)
    };
    let answer = match (request.method, address) {
        (Method::Get, _) => known.clone(),
        (Method::Post, _)
            if matches!(
                request.ask,
                Ask::Review(_, review::About::MarkerLibrary)
            ) =>
        {
            use review::markers::{MarkerMaintenance, ScanMarkers};
            let MarkerMaintenance::Season {
                file_id,
                series_id,
                number,
                mode,
            } = serde_json::from_str(request.body.as_deref()?).ok()?
            else {
                return None;
            };
            let mut page = marker_series();
            let file = &mut page.files[0];
            let scope = file.season?;
            if (file_id, series_id, number)
                != (file.file_id, scope.series_id, scope.number)
            {
                return None;
            }
            file.queued = mode == ScanMarkers::Analyze;
            page.queued = if file.queued { scope.files } else { 0 };
            answer(&page)
        }
        // These have an answer that is worth seeing, although they are sent.
        (
            _,
            connections::VISIT
            | connections::KEYS
            | origins::TRY
            | shares::ACCEPT,
        ) => known.clone(),
        (Method::Post, shares::SHARES) => answer(&invited()),
        (Method::Put, _)
            if matches!(request.ask, Ask::Share(_, sharing::About::Form)) =>
        {
            known.clone()
        }
        (Method::Post, _)
            if matches!(
                request.ask,
                Ask::Source(_, sources::About::Preview | sources::About::Form)
            ) =>
        {
            known.clone()
        }
        (_, connections::PROGRAMS) if by_hand() => known.clone(),
        (_, connections::PROGRAMS) => answer(&Connected {
            enter: None,
            ..connected()
        }),
        _ => return None,
    };
    Some(Ok((200, answer)))
}

// A uniform gray 192×108 JPEG for the sample server. The single-entry
// Huffman tables encode just zero difference and end of block.
fn neutral_still() -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut jpeg = vec![255, 216, 255, 219, 0, 67, 0];
    jpeg.extend([1; 64]);
    jpeg.extend([
        255, 192, 0, 17, 8, 0, 108, 0, 192, 3, 1, 17, 0, 2, 17, 0, 3, 17, 0,
    ]);
    for kind in [0, 16] {
        jpeg.extend([255, 196, 0, 20, kind, 1]);
        jpeg.extend([0; 16]);
    }
    jpeg.extend([255, 218, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);
    jpeg.extend([0; 252]); // 24×14 blocks × three channels × two bits
    jpeg.extend([255, 217]);
    STANDARD.encode(jpeg)
}

/// Has that server answer what a desk asks, and what it asks because of that.
/// It never asks for what the account may not do.
pub fn settle(desk: &mut Desk, mut effects: Vec<desk::Effect>) {
    while let Some(effect) = effects.pop() {
        let desk::Effect::Ask(request) = effect else {
            continue;
        };
        let (method, path) = (request.method, &request.path);
        assert!(desk.console.access.allows(method, path), "{path}");
        if let Some(answer) = reply(&request) {
            effects.extend(desk.update(Message::Answered(request.ask, answer)));
        }
    }
}

/// Everything that a console hears in its first moments.
pub fn news() -> Vec<Message> {
    let heard = [
        (Ask::Health, answer(&health())),
        (Ask::Machine, answer(&machine())),
        (Ask::Activity, answer(&activity())),
        (Ask::Settings, answer(&settings(&[]))),
        (Ask::LogNews, answer(&log())),
        (Ask::Backups, answer(&backups())),
        (Ask::Jobs, answer(&jobs())),
        (Ask::Devices, answer(&devices())),
        (Ask::People, answer(&people())),
        (Ask::Libraries, answer(&libraries())),
        (Ask::Connections, answer(&connections())),
        (Ask::Sources, answer(&origins())),
        (Ask::Shares, answer(&shares())),
        (Ask::Day, answer(&day())),
        (Ask::Statistics, answer(&statistics())),
    ];
    let heard = heard.into_iter();
    let heard =
        heard.map(|(ask, body)| Message::Answered(ask, Ok((200, body))));
    let now = Message::Tick(Clock::new(NOW, 60));
    std::iter::once(now).chain(heard).collect()
}

/// What a server with this household answers, by the address that is asked.
pub fn answers() -> Vec<(String, String)> {
    let anna = Person {
        name: "Anna".into(),
        access: Access::all(),
    };
    let pages = [
        (browser::SESSION, answer(&anna)),
        (health::HEALTH, answer(&health())),
        (machine::MACHINE, answer(&machine())),
        (playback::ACTIVITY, answer(&activity())),
        (playback::DEVICES, answer(&devices())),
        (playback::COVERAGE, answer(&coverage())),
        (wire::SETTINGS, answer(&settings(&[]))),
        (wire::HISTORY, answer(&Vec::<HistoryEntry>::new())),
        (log::LOG, answer(&log())),
        (people::PEOPLE, answer(&people())),
        (libraries::LIBRARIES, answer(&libraries())),
        (libraries::FOLDERS, answer(&place())),
        (connections::CONNECTIONS, answer(&connections())),
        (connections::VISIT, answer(&sight())),
        (connections::KEYS, answer(&new_key())),
        (connections::PROGRAMS, answer(&connected())),
        (origins::ORIGINS, answer(&origins())),
        (origins::TRY, answer(&account())),
        (shares::SHARES, answer(&shares())),
        (shares::TITLES, answer(&shared_titles())),
        (shares::COLLECTIONS, answer(&collections())),
        (shares::ACCEPT, answer(&asking())),
        (day::DAY, answer(&day())),
        (backup::BACKUPS, answer(&backups())),
        (jobs::JOBS, answer(&jobs())),
        (admin::CHANGES, answer(&changes())),
        (viewing::HISTORY, answer(&history())),
        (viewing::STATISTICS, answer(&statistics())),
        (review::REVIEW, answer(&review())),
    ];
    let pages = pages.map(|(address, answer)| (address.to_owned(), answer));
    let cases = cases().into_iter().flat_map(|case| {
        let at = |address: &str| address.replace("{id}", &case.item.id);
        [
            (at(review::CASE), answer(&case)),
            (at(review::SEARCH), answer(&case.candidates)),
            (at(review::EFFECT), answer(&effect())),
        ]
    });
    let markers = [
        (
            admin::playback_markers::LIBRARY.replace(
                "{library_id}",
                &marker_library().library_id.to_string(),
            ),
            answer(&marker_library()),
        ),
        (
            admin::playback_markers::LIBRARY.replace(
                "{library_id}",
                &marker_series().library_id.to_string(),
            ),
            answer(&marker_series()),
        ),
        (
            admin::playback_markers::FILE
                .replace("{file_id}", &marker_file().file_id.to_string()),
            answer(&marker_file()),
        ),
        (
            admin::playback_markers::FILE.replace(
                "{file_id}",
                &reported_marker_file().file_id.to_string(),
            ),
            answer(&reported_marker_file()),
        ),
    ];
    let sources = origins().into_iter().flat_map(|one| {
        let at = |address: &str| address.replace("{id}", &one.id.to_string());
        let which = at(origins::TITLES);
        let which = offers().into_iter().map(move |offer| {
            let address = which.replace("{offer}", &offer.id.to_string());
            (address, answer(&titles()))
        });
        let all = [
            (at(origins::SECTIONS), answer(&sections())),
            (at(origins::OFFERS), answer(&offers())),
            (at(origins::RULES), answer(&rules())),
            (at(origins::PREVIEW), answer(&preview())),
        ];
        all.into_iter().chain(which)
    });
    let shares = shares().into_iter().flat_map(|one| {
        let at = |address: &str| address.replace("{id}", &one.id.to_string());
        [
            (at(shares::SHARE), answer(&shares())),
            (at(shares::USE), answer(&used())),
        ]
    });
    let pages = pages.into_iter().chain(cases).chain(markers);
    pages.chain(sources).chain(shares).collect()
}
