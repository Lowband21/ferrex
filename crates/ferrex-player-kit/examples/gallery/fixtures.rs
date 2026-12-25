//! Made-up content for the gallery.

use ferrex_player_kit::Ink;
use ferrex_player_kit::instrument::{Block, Outcome, Part};
use iced::widget::image::Handle;
use std::path::Path;

/// How a library notices new files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Automatic,
    Watch,
    Timer,
}

/// The largest picture a film is converted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    Uhd,
    Full,
    Small,
}

/// Posters and stills from the repository's own fixture.
pub struct Art {
    pub arrival: [Handle; 2],
    pub spirited: [Handle; 2],
    pub truman: [Handle; 2],
    pub fall: [Handle; 2],
}

impl Art {
    pub fn load() -> Self {
        let film = |name: &str, poster: &str| {
            [
                picture(name, poster, 320),
                picture(name, "backdrop.jpg", 1280),
            ]
        };
        Self {
            arrival: film("arrival", "poster.jpg"),
            spirited: film("spirited-away", "poster.jpg"),
            truman: film("truman-show", "poster.jpg"),
            fall: film("the-fall", "poster.png"),
        }
    }

    pub fn all(&self) -> impl Iterator<Item = &Handle> {
        [&self.arrival, &self.spirited, &self.truman, &self.fall]
            .into_iter()
            .flatten()
    }
}

/// Loads a picture at the width it is shown with, as the server sends it.
fn picture(film: &str, file: &str, width: u32) -> Handle {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/assets/curated-cinema-001")
        .join(film)
        .join(file);
    let picture = image::open(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let height = picture.height() * width / picture.width();
    let filter = image::imageops::FilterType::Triangle;
    let picture = picture.resize_exact(width, height, filter).to_rgba8();
    Handle::from_rgba(width, height, picture.into_raw())
}

/// A steady stream of numbers that look measured. Always the same ones, so
/// that two pictures of the gallery can be compared.
struct Dice(u32);

impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 % 10_000) as f32 / 10_000.0
    }
}

/// One line for processor, memory, graphics, disk, sending and a connection.
pub fn samples() -> Vec<Vec<f32>> {
    [
        (3, 0.24, 0.34),
        (5, 0.51, 0.05),
        (8, 0.32, 0.34),
        (11, 0.4, 0.34),
        (21, 0.58, 0.34),
        (31, 0.5, 0.3),
    ]
    .into_iter()
    .map(|(seed, base, spread): (u32, f32, f32)| {
        let mut dice = Dice(seed * 7919);
        let mut value = base;
        (0..90)
            .map(|_| {
                value += (base - value) * 0.18;
                value += (dice.roll() * 2.0 - 1.0) * spread * 0.32;
                if dice.roll() < 0.08 {
                    value += dice.roll() * spread;
                }
                value = value.clamp(0.03, 0.97);
                value
            })
            .collect()
    })
    .collect()
}

/// The jobs of a day.
pub fn day() -> Vec<(&'static str, Vec<Block<'static>>)> {
    let job = |start: f32, length: f32, outcome, words: String| Block {
        start: start / 100.0,
        length: length / 100.0,
        outcome,
        words: words.into(),
    };
    let done = Outcome::Done;
    let mut dice = Dice(40_961);
    let mut scans: Vec<_> = (0..24)
        .map(|hour: u8| {
            let start = f32::from(hour) * 4.1 + dice.roll() * 0.8;
            let clock = (20 + hour) % 24;
            let words = format!("All libraries at {clock:02}:00");
            job(start, 0.4 + dice.roll(), done, words)
        })
        .collect();
    scans.push(job(98.2, 1.8, Outcome::Running, "Films, 41%".into()));
    let film =
        |start, length, words: &str| job(start, length, done, words.into());
    vec![
        ("Scans", scans),
        (
            "Conversion",
            vec![
                film(8.0, 5.0, "Heat for Clara, 21:55 to 23:07"),
                film(34.0, 9.0, "Solaris for Ben, 04:10 to 06:20"),
                film(71.0, 6.0, "Paprika for Clara, 13:02 to 14:29"),
                job(
                    88.0,
                    12.0,
                    Outcome::Running,
                    "Spirited Away for Ben, since 19:10".into(),
                ),
            ],
        ),
        (
            "Upkeep",
            vec![
                film(16.5, 2.4, "Pictures were tidied up"),
                film(50.0, 1.2, "The database was tidied up"),
                film(83.4, 2.2, "Pictures were tidied up"),
            ],
        ),
        (
            "Backup",
            vec![job(
                29.0,
                0.9,
                Outcome::Failed,
                "Failed at 02:58: /backup is full".into(),
            )],
        ),
    ]
}

/// What fills the disks.
pub fn storage() -> Vec<Part<'static>> {
    vec![
        Part::used("Series", "5.1 TB", 5.1),
        Part::used("Films", "3.6 TB", 3.6),
        Part::used("Anime", "0.7 TB", 0.7),
        Part::used("Home videos", "0.4 TB", 0.4),
        Part::free("Free", "4.2 TB", 4.2),
    ]
}

/// What the graphics chip is doing.
pub fn converter() -> Vec<Part<'static>> {
    let room = || Part::free("", "Room for one more film", 23.0);
    vec![Part::used("Ben", "1080p HDR", 29.0), room(), room(), room()]
}

/// A library as the lists show it.
pub struct Library {
    pub name: &'static str,
    pub count: &'static str,
    pub unit: &'static str,
    pub state: &'static str,
    pub ink: Ink,
    pub progress: Option<f32>,
    pub problem: &'static str,
}

const fn library(
    name: &'static str,
    count: &'static str,
    unit: &'static str,
    state: &'static str,
    ink: Ink,
) -> Library {
    Library {
        name,
        count,
        unit,
        state,
        ink,
        progress: None,
        problem: "",
    }
}

pub const LIBRARIES: [Library; 4] = [
    Library {
        progress: Some(0.41),
        problem: "4 unmatched",
        ..library("Films", "3,412", "titles", "Scanning, 41%", Ink::Live)
    },
    Library {
        problem: "1 folder",
        ..library("Series", "214", "shows", "Folder missing", Ink::Attention)
    },
    library("Anime", "86", "shows", "Checked 19:45", Ink::Dim),
    library("Home videos", "412", "clips", "Checked 19:45", Ink::Dim),
];

pub const LOG: [(&str, Ink, &str); 9] = [
    ("19:41:58", Ink::Soft, "Series: looking at 3 folders"),
    (
        "19:42:03",
        Ink::Attention,
        "Series: /mnt/media/series-2 does not answer",
    ),
    ("19:45:00", Ink::Soft, "Anime: nothing new"),
    ("19:45:02", Ink::Soft, "Home videos: nothing new"),
    ("19:50:00", Ink::Soft, "Films: looking at 1 folder"),
    ("19:52:41", Ink::Soft, "Films: 12 folders changed"),
    ("19:57:20", Ink::Soft, "Films: found The Fall (2006)"),
    ("19:57:58", Ink::Soft, "Films: found Paprika (2006)"),
    (
        "19:58:02",
        Ink::Soft,
        "Films: 12 folders changed, 3 new titles found",
    ),
];

/// A title in the long table.
pub struct Title {
    pub name: String,
    pub year: u16,
    pub minutes: u16,
    pub gigabytes: f32,
    pub folder: String,
    pub sure: u8,
}

/// Enough titles to scroll through.
pub fn titles(count: usize) -> Vec<Title> {
    const FIRST: [&str; 12] = [
        "The", "A", "Last", "Silent", "Red", "Winter", "Old", "Third", "Long",
        "Broken", "Northern", "Seven",
    ];
    const SECOND: [&str; 14] = [
        "Harbour",
        "Machine",
        "Garden",
        "Letter",
        "Summer",
        "Bridge",
        "Island",
        "Signal",
        "Orchard",
        "Passenger",
        "Mirror",
        "Lighthouse",
        "Archive",
        "Procession of the Forgotten Lamplighters",
    ];
    let mut dice = Dice(123_457);
    let mut titles: Vec<_> = (0..count)
        .map(|index| {
            let first = FIRST[(dice.roll() * 12.0) as usize];
            let second = SECOND[(dice.roll() * 14.0) as usize];
            let year = 1932 + (dice.roll() * 93.0) as u16;
            let name = format!("{first} {second} {}", index + 1);
            Title {
                folder: format!("/mnt/media/Films/{name} ({year})/{name}.mkv"),
                name,
                year,
                minutes: 74 + (dice.roll() * 110.0) as u16,
                gigabytes: 1.2 + dice.roll() * 62.0,
                sure: 34 + (dice.roll() * 66.0) as u8,
            }
        })
        .collect();
    sort(&mut titles, "title", true);
    titles
}

pub fn sort(titles: &mut [Title], key: &str, rising: bool) {
    titles.sort_by(|a, b| {
        let order = match key {
            "year" => a.year.cmp(&b.year),
            "length" => a.minutes.cmp(&b.minutes),
            "size" => a.gigabytes.total_cmp(&b.gigabytes),
            "sure" => a.sure.cmp(&b.sure),
            _ => a.name.cmp(&b.name),
        };
        if rising { order } else { order.reverse() }
    });
}
