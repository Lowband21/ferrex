//! Subtitles that are pictures, for the server to draw into a film. No stream
//! carries them, and few players show them.

use super::{Beside, inside::Inside};
use crate::input::Input;
use ferrex_model::playback::{
    facts::{MediaFacts, Transfer},
    plan::SubtitleChoice,
};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

/// FFmpeg's names for the subtitles of Blu-rays and DVDs.
pub(super) const BLU_RAY: &str = "hdmv_pgs_subtitle";
pub(super) const DVD: &str = "dvd_subtitle";

/// One subtitle track made of pictures.
#[derive(Debug)]
pub(crate) struct Pictures {
    place: Place,
    /// Their number in the film or file, as FFmpeg counts.
    pub stream: u32,
    codec: String,
    /// The screen they were made for. That of the film when nothing says.
    pub screen: Option<(u32, u32)>,
    /// How bright their words are, from black to the brightest a signal can
    /// say.
    white: Option<f64>,
}

#[derive(Debug)]
enum Place {
    Film(Inside),
    File(PathBuf),
}

/// The screen on which subtitles of this kind have their place, around a
/// picture of this size. Words are often put on the black beside a picture.
pub(crate) fn screen(codec: &str, (width, height): (u32, u32)) -> (u32, u32) {
    let shape = match codec {
        BLU_RAY => 16.0 / 9.0,
        DVD if width * 10 < height * 15 => 4.0 / 3.0,
        DVD => 16.0 / 9.0,
        _ => return (width, height),
    };
    let own = f64::from(width) / f64::from(height.max(1));
    let even = |side: f64| (side / 2.0).round() as u32 * 2;
    if (own / shape - 1.0).abs() < 0.01 {
        (width, height)
    } else if own > shape {
        (width, even(f64::from(width) / shape))
    } else {
        (even(f64::from(height) * shape), height)
    }
}

/// How bright white words are in a signal of this kind. Discs have them like
/// this, well below the brightest it can say.
fn usual_white(transfer: Transfer) -> f64 {
    match transfer {
        Transfer::Sdr => 0.8,
        Transfer::Pq => 0.6,
        Transfer::Hlg => 0.75,
    }
}

impl Pictures {
    /// `files` are those that [`super::find`] found.
    pub fn open(
        film: &Input,
        facts: &MediaFacts,
        files: &[Beside],
        choice: &SubtitleChoice,
    ) -> io::Result<Self> {
        let missing = || io::Error::from(io::ErrorKind::NotFound);
        let (codec, stream, place) = match choice {
            SubtitleChoice::Track(index) => {
                let mut tracks = facts.subtitles.iter();
                let track = tracks.find(|one| one.index == *index);
                let codec = &track.ok_or_else(missing)?.codec;
                let film = Inside::open(film, &facts.container, facts.start)?;
                (codec, *index, Place::Film(film))
            }
            SubtitleChoice::File(name) => {
                let file = files.iter().find(|one| one.name == *name);
                let file = file.ok_or_else(missing)?;
                (&file.codec, file.stream, Place::File(file.path.clone()))
            }
            SubtitleChoice::Off => return Err(missing()),
        };
        let about = match codec.as_str() {
            BLU_RAY => About::blu_ray(&match &place {
                Place::Film(film) => {
                    let some = film.some(stream)?.into_iter();
                    some.flat_map(|one| compositions(&one, 0)).collect()
                }
                Place::File(path) => compositions(&start_of(path)?, 10),
            }),
            DVD => match &place {
                Place::Film(film) => About::dvd(film.settings(stream)),
                Place::File(path) => About::dvd(&start_of(path)?),
            },
            _ => About::default(),
        };
        let usual = match codec.as_str() {
            BLU_RAY => Some((1920, 1080)),
            DVD => {
                let rate = facts.main_video().and_then(|one| one.frame_rate);
                let pal = rate.is_some_and(|rate| rate.value() == 25.0);
                Some((720, if pal { 576 } else { 480 }))
            }
            _ => None,
        };
        Ok(Self {
            place,
            stream,
            codec: codec.clone(),
            screen: about.screen.or(usual),
            white: about.white,
        })
    }

    /// The file they are in, unless it is the film itself.
    pub fn file(&self) -> Option<&Path> {
        match &self.place {
            Place::Film(_) => None,
            Place::File(path) => Some(path),
        }
    }

    /// Since when there have been words on the screen that are there at `ms`.
    /// `None` when there are none, or when they come from a file that is read
    /// from well before anyway.
    pub fn since(&self, ms: u64) -> io::Result<Option<u64>> {
        let Place::Film(film) = &self.place else {
            return Ok(None);
        };
        let packets = film.before(self.stream, ms)?;
        let Some(last) = packets.last() else {
            return Ok(None);
        };
        if self.codec != BLU_RAY {
            return Ok((last.end_ms > ms).then_some(last.start_ms));
        }
        // Each packet stays until the next one, which may only add to it.
        let says = |data: &[u8]| compositions(data, 0).pop();
        if !says(&last.data).is_some_and(|one| one.shows) {
            return Ok(None);
        }
        let mut packets = packets.iter().rev();
        let whole = packets
            .find(|one| says(&one.data).is_some_and(|one| one.is_complete));
        Ok(whole.map(|one| one.start_ms))
    }

    /// How much brighter the words have to be made to be as bright in
    /// `target` as disc makers have them. In `source`, whose signal they are
    /// for, they are as they should be.
    pub fn gain(&self, source: Transfer, target: Transfer) -> f64 {
        if source == Transfer::Sdr {
            return 1.0;
        }
        // Those made for SDR are far too bright in HDR, and films have both.
        let own = match self.codec.as_str() {
            BLU_RAY => self.white.unwrap_or(usual_white(source)),
            _ => 1.0,
        };
        usual_white(target) / own.max(0.2)
    }
}

/// Enough of a file for many pictures, or for all that precedes them.
fn start_of(path: &Path) -> io::Result<Vec<u8>> {
    let mut start = Vec::new();
    File::open(path)?.take(1 << 20).read_to_end(&mut start)?;
    Ok(start)
}

/// What subtitles say about themselves.
#[derive(Debug, Default, PartialEq)]
struct About {
    screen: Option<(u32, u32)>,
    white: Option<f64>,
}

impl About {
    fn blu_ray(some: &[Composition]) -> Self {
        let mut whites =
            some.iter().filter_map(|one| one.white).collect::<Vec<_>>();
        whites.sort_unstable();
        // A single sign may have any colour.
        let white = whites.get(whites.len() / 2);
        let white = white.map(|one| (f64::from(*one) - 16.0) / 219.0);
        let mut screens = some.iter().map(|one| one.screen);
        Self {
            screen: screens.find(|(width, height)| width * height > 0),
            white: white.map(|one| one.clamp(0.0, 1.0)),
        }
    }

    fn dvd(settings: &[u8]) -> Self {
        let text = String::from_utf8_lossy(settings);
        let mut lines = text.lines();
        let size = lines.find_map(|line| line.trim().strip_prefix("size:"));
        let screen = size.and_then(|size| {
            let (width, height) = size.split_once('x')?;
            let side = |text: &str| text.trim().parse::<u32>().ok();
            Some((side(width)?, side(height)?))
        });
        let possible = |(width, height): &(u32, u32)| {
            (1..=8192).contains(width) && (1..=8192).contains(height)
        };
        Self {
            screen: screen.filter(possible),
            white: None,
        }
    }
}

/// One change of what a Blu-ray's subtitles show.
#[derive(Debug, PartialEq)]
struct Composition {
    screen: (u32, u32),
    shows: bool,
    /// Whether it needs nothing that came before it.
    is_complete: bool,
    /// The brightest colour that comes with it.
    white: Option<u8>,
}

/// Reads as many as `data` has. In files of their own, as many bytes as
/// `before` precede each part of one.
fn compositions(mut data: &[u8], before: usize) -> Vec<Composition> {
    let two = |high: u8, low: u8| u16::from_be_bytes([high, low]);
    let mut found = Vec::<Composition>::new();
    while let Some([kind, high, low]) = data.get(before..before + 3) {
        let start = before + 3;
        let end = start + usize::from(two(*high, *low));
        let Some(part) = data.get(start..end) else {
            break;
        };
        match (kind, part) {
            (0x16, [w1, w2, h1, h2, _, _, _, state, _, _, objects, ..]) => {
                found.push(Composition {
                    screen: (two(*w1, *w2).into(), two(*h1, *h2).into()),
                    shows: *objects > 0,
                    is_complete: *state != 0,
                    white: None,
                });
            }
            (0x14, [_, _, colours @ ..]) => {
                let colours = colours.as_chunks::<5>().0.iter();
                let opaque = colours.filter(|one| one[4] > 127);
                let white = opaque.map(|one| one[1]).max();
                if let Some(last) = found.last_mut() {
                    last.white = last.white.max(white);
                }
            }
            _ => {}
        }
        data = &data[end..];
    }
    found
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{fs, process::Command};

    /// A file from a Blu-ray. During each of `lines`, in milliseconds, it has
    /// a box low on the screen, as bright as `white`.
    pub(crate) fn blu_ray(white: u8, lines: &[(u64, u64)]) -> Vec<u8> {
        let mut file = change(0, 0, None);
        for ((start, end), n) in lines.iter().zip(0..) {
            file.extend(change(*start, 2 * n + 1, Some(white)));
            file.extend(change(*end, 2 * n + 2, None));
        }
        file
    }

    fn change(ms: u64, number: u16, white: Option<u8>) -> Vec<u8> {
        let part = |kind: u8, body: &[u8]| {
            let time = (ms as u32 * 90).to_be_bytes();
            let length = (body.len() as u16).to_be_bytes();
            [b"PG", &time[..], &[0; 4], &[kind], &length, body].concat()
        };
        let two = |values: &[u16]| {
            let bytes = values.iter().flat_map(|one| one.to_be_bytes());
            bytes.collect::<Vec<_>>()
        };
        const PLACE: [u16; 2] = [560, 940];
        const SIZE: [u16; 2] = [800, 100];
        let mut shown = [two(&[1920, 1080]), vec![16], two(&[number])].concat();
        match white {
            Some(_) => {
                shown.extend([0x80, 0, 0, 1, 0, 0, 0, 0]);
                shown.extend(two(&PLACE));
            }
            None => shown.extend([0; 4]),
        }
        let area = [vec![1, 0], two(&PLACE), two(&SIZE)].concat();
        let mut parts = vec![part(0x16, &shown), part(0x17, &area)];
        if let Some(white) = white {
            // Each line of the box is one run of colour 1.
            let line = [0, 0xC0 | 3, 0x20, 1, 0, 0].repeat(SIZE[1].into());
            let length = (line.len() as u32 + 4).to_be_bytes();
            let head = [&[0, 0, 0, 0xC0], &length[1..], &two(&SIZE)].concat();
            parts.push(part(0x14, &[0, 0, 1, white, 128, 128, 255]));
            parts.push(part(0x15, &[head, line].concat()));
        }
        parts.push(part(0x80, &[]));
        parts.concat()
    }

    /// The two files of a DVD's subtitles, with a box in the same place in a
    /// first language. A second one has nothing, and a third only the last.
    pub(crate) fn dvd(lines: &[(u64, u64)]) -> (String, Vec<u8>) {
        let mut index = String::from(
            "# VobSub index file, v7 (do not modify this line!)\n\
             size: 720x480\norg: 0, 0\npalette: 000000, ffffff, 808080, \
             404040, 000000, 000000, 000000, 000000, 000000, 000000, \
             000000, 000000, 000000, 000000, 000000, 000000\n",
        );
        let mut pictures = Vec::new();
        let last = &lines[lines.len() - 1..];
        let languages = [("en", lines), ("fr", &[]), ("de", last)];
        for ((language, lines), n) in languages.into_iter().zip(0..) {
            index += &format!("\nid: {language}, index: {n}\n");
            for (start, end) in lines {
                index += &format!(
                    "timestamp: 00:00:{:02}:{:03}, filepos: {:09x}\n",
                    start / 1000,
                    start % 1000,
                    pictures.len()
                );
                pictures.extend(dvd_picture(*start, end - start, n));
            }
        }
        (index, pictures)
    }

    /// One picture in the program stream of a DVD.
    fn dvd_picture(start_ms: u64, lasts_ms: u64, language: u8) -> Vec<u8> {
        let two = |value: usize| (value as u16).to_be_bytes();
        let [left, top, right, bottom] = [210, 418, 509, 461_usize];
        // Both fields share their lines, each of which is one colour.
        let lines = [0, 1].repeat((bottom - top).div_ceil(2));
        let controls = 4 + lines.len();
        let begin = [
            &[3, 0, 0x10, 4, 0, 0xF0, 5][..],
            &[(left >> 4) as u8],
            &[((left & 15) << 4 | right >> 8) as u8, right as u8],
            &[(top >> 4) as u8],
            &[((top & 15) << 4 | bottom >> 8) as u8, bottom as u8],
            &[6, 0, 4, 0, 4, 1, 0xFF],
        ]
        .concat();
        let end = controls + 4 + begin.len();
        let lasts = two((lasts_ms * 90 / 1024) as usize);
        let body = [
            &two(controls)[..],
            &lines,
            &two(0),
            &two(end),
            &begin,
            &lasts,
            &two(end),
            &[2, 0xFF],
        ]
        .concat();
        let body = [&two(body.len() + 2)[..], &body].concat();

        let time = start_ms * 90;
        let packet = [
            &[0x81, 0x80, 5][..],
            &[0x21 | (time >> 29) as u8 & 14, (time >> 22) as u8],
            &[1 | (time >> 14) as u8 & 254, (time >> 7) as u8],
            &[1 | (time << 1) as u8 & 254, 0x20 + language],
            &body,
        ]
        .concat();
        let mut sector = [
            &[0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 0, 3, 0xE3, 0xF8][..],
            &[0, 0, 1, 0xBD],
            &two(packet.len()),
            &packet,
        ]
        .concat();
        let rest = 2048 - sector.len() - 6;
        sector.extend([0, 0, 1, 0xBE]);
        sector.extend(two(rest));
        sector.resize(2048, 0xFF);
        sector
    }

    #[test]
    fn a_screen_has_the_shape_of_its_disc() {
        for (codec, picture, expected) in [
            (BLU_RAY, (1920, 800), (1920, 1080)),
            (BLU_RAY, (1920, 1080), (1920, 1080)),
            (BLU_RAY, (1916, 1072), (1916, 1072)),
            (BLU_RAY, (1440, 1080), (1920, 1080)),
            (BLU_RAY, (3840, 1600), (3840, 2160)),
            (DVD, (640, 480), (640, 480)),
            (DVD, (854, 480), (854, 480)),
            (DVD, (640, 272), (640, 360)),
            ("dvb_subtitle", (1920, 800), (1920, 800)),
        ] {
            assert_eq!(screen(codec, picture), expected, "{codec} {picture:?}");
        }
    }

    fn facts() -> MediaFacts {
        serde_json::from_value(serde_json::json!({
            "container": "matroska", "duration": 20.0, "video": [],
            "audio": [], "subtitles": [
                {"index": 1, "codec": BLU_RAY, "form": "image"}],
        }))
        .unwrap()
    }

    #[test]
    fn words_in_a_film_are_found_again_after_a_seek() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name: &str| folder.path().join(name);
        let lines = [(2000, 4000), (6000, 13_000), (13_000, 13_500)];
        // As bright as on a 4K disc.
        fs::write(place("words.sup"), blu_ray(147, &lines)).unwrap();
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi"])
            .args(["-i", "testsrc2=s=64x36:r=25:d=20", "-copyts", "-i"])
            .arg(place("words.sup"))
            .args(["-map", "0", "-map", "1", "-c:v", "libx264", "-c:s"])
            .args(["copy", "-g", "50"])
            .arg(place("film.mkv"))
            .status();
        assert!(made.unwrap().success());
        let choice = SubtitleChoice::Track(1);
        let film = place("film.mkv");
        let film = film.into();
        let words = Pictures::open(&film, &facts(), &[], &choice).unwrap();
        assert_eq!((words.file(), words.stream), (None, 1));
        assert_eq!(words.screen, Some((1920, 1080)));
        for (ms, since) in [
            (1000, None),
            (2000, Some(2000)),
            (3999, Some(2000)),
            (4000, None),
            (12_000, Some(6000)),
            (13_200, Some(13_000)),
            (19_000, None),
        ] {
            assert_eq!(words.since(ms).unwrap(), since, "{ms}");
        }
    }

    #[test]
    fn words_are_as_bright_as_the_picture_needs() {
        let folder = tempfile::tempdir().unwrap();
        let film = folder.path().join("film.mkv");
        for (white, own) in [(147, 0.6), (191, 0.8)] {
            let path = folder.path().join("film.sup");
            fs::write(&path, blu_ray(white, &[(1000, 2000)])).unwrap();
            fs::write(&film, "").unwrap();
            let files = super::super::find(&film);
            let choice = SubtitleChoice::File("film.sup".into());
            let film = film.as_path().into();
            let words = Pictures::open(&film, &facts(), &files, &choice);
            let words = words.unwrap();
            assert_eq!(words.file(), Some(path.as_path()));
            for (source, target, level) in [
                (Transfer::Pq, Transfer::Pq, 0.6),
                (Transfer::Pq, Transfer::Sdr, 0.8),
                (Transfer::Sdr, Transfer::Sdr, own),
            ] {
                let made = own * words.gain(source, target);
                assert!((made - level).abs() < 0.01, "{own} {made} {level}");
            }
        }
    }

    #[test]
    fn a_dvd_says_which_screen_it_is_for() {
        let (index, _) = dvd(&[(1000, 2000)]);
        assert_eq!(About::dvd(index.as_bytes()).screen, Some((720, 480)));
        assert_eq!(About::dvd(b"size: 0x480\n"), About::default());
        assert_eq!(About::dvd(b"\x01\xFFsize"), About::default());
        // Cut off in the middle of a part.
        let file = blu_ray(200, &[(0, 1000)]);
        assert_eq!(compositions(&file[..file.len() - 5], 10).len(), 3);
        assert_eq!(compositions(b"PG", 10), []);
    }
}
