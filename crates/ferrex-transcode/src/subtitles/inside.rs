//! Subtitles inside a film, read without reading the film.
//!
//! An index tells where each line is. Where a film has none for its
//! subtitles, the parts of it around the time that is asked for are searched.

mod complete;

use super::markup::{Event, Line, Script, script_line, subrip_line, tidy};
use super::markup::{timed_text, webvtt_line};
use crate::{
    input::{Input, Reader},
    matroska::{IndexEntry, Matroska, MatroskaError, Packet, Track},
    mp4::{self, Mp4Error, Sample},
    read_at::{ReadAt, exact},
};
use std::{collections::HashMap, io, ops::Range};

/// The subtitle tracks of one film.
#[derive(Debug)]
pub(crate) struct Inside {
    file: Reader,
    form: Form,
    /// When the film's own clock starts.
    start_ms: u64,
}

#[derive(Debug)]
enum Form {
    Matroska {
        film: Matroska,
        /// What the index has for each track, in order of time.
        entries: HashMap<u64, Vec<IndexEntry>>,
        /// Known places in the film, with their times.
        places: Vec<(u64, u64)>,
    },
    Mp4(Vec<(u32, Vec<Sample>)>),
}

/// Data of a track, and when it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Timed {
    pub start_ms: u64,
    pub end_ms: u64,
    pub data: Vec<u8>,
    beside: Vec<u8>,
}

/// How the lines of a track are written.
enum Kind {
    SubRip,
    Script,
    WebVtt,
    /// As WebM files have it, with its settings above the words.
    WebmVtt,
    TimedText,
}

/// A line that does not say how long it lasts stays this long.
const USUAL_MS: u64 = 5_000;
/// How far back to look for a line that is still on the screen, where only
/// reading it would tell how long it lasts.
const LONG_MS: u64 = 10_000;
/// No words are this long.
const LARGEST: usize = 1 << 20;
/// Each read waits for the disk, which can prepare for several.
const READERS: usize = 4;

impl Inside {
    pub fn open(film: &Input, container: &str, start: f64) -> io::Result<Self> {
        Self::from_file(film.open()?, container, start, None)
    }

    fn from_file(
        file: Reader,
        container: &str,
        start: f64,
        private: Option<(u32, &complete::Budget<'_>)>,
    ) -> io::Result<Self> {
        let selected = private.map(|(index, _)| index);
        let limited = private.map(|(_, budget)| budget.index(&file));
        let reader: &dyn ReadAt = match limited.as_ref() {
            Some(limited) => limited,
            None => &file,
        };
        let form = match container {
            "matroska" | "webm" => {
                let film = Matroska::open(reader).map_err(matroska)?;
                let index = film.index(reader).map_err(matroska)?;
                if selected.is_some() && index.len() > 256_000 {
                    return Err(io::ErrorKind::FileTooLarge.into());
                }
                let places = index.iter().map(|one| (one.time_ns, one.cluster));
                let mut places = places.collect::<Vec<_>>();
                places.sort_unstable();
                places.dedup_by_key(|(_, cluster)| *cluster);
                let mut entries = HashMap::<u64, Vec<IndexEntry>>::new();
                let number = selected
                    .and_then(|id| film.stream(id))
                    .map(|one| one.number);
                for one in index {
                    if selected.is_some() && number != Some(one.track) {
                        continue;
                    }
                    entries.entry(one.track).or_default().push(one);
                }
                for own in entries.values_mut() {
                    own.sort_by_key(|one| one.time_ns);
                }
                Form::Matroska {
                    film,
                    entries,
                    places,
                }
            }
            "mp4" => {
                Form::Mp4(mp4::text_samples(reader, selected).map_err(mp4)?)
            }
            _ => Form::Mp4(Vec::new()),
        };
        Ok(Self {
            file,
            form,
            start_ms: (start * 1000.0).round().max(0.0) as u64,
        })
    }

    /// The lines of a track that are shown at some time in `span`.
    pub fn lines(&self, track: u32, span: Range<u64>) -> io::Result<Vec<Line>> {
        let kind = self.kind(track)?;
        Ok(Self::decode(kind, &self.packets(track, span)?, true))
    }

    fn decode(
        (kind, script): (Kind, String),
        packets: &[Timed],
        join_styles: bool,
    ) -> Vec<Line> {
        let script = Script::new(&script);
        let lines = packets.iter().filter_map(|one| {
            let (start, end) = (one.start_ms, one.end_ms);
            let text = String::from_utf8_lossy(&one.data);
            match kind {
                Kind::SubRip => subrip_line(start, end, &text),
                Kind::Script => {
                    let mut fields = text.splitn(9, ',').skip(2);
                    let style = fields.next()?;
                    let text = fields.nth(5)?;
                    script.line(start, end, Event { style, text })
                }
                Kind::WebVtt => {
                    let beside = String::from_utf8_lossy(&one.beside);
                    let settings = beside.lines().next().unwrap_or("");
                    webvtt_line(start, end, settings, &text)
                }
                Kind::WebmVtt => {
                    let mut parts = text.splitn(3, '\n').skip(1);
                    let settings = parts.next()?;
                    webvtt_line(start, end, settings, parts.next()?)
                }
                Kind::TimedText => timed_text(start, end, &one.data),
            }
        });
        let lines = lines.collect();
        match kind {
            Kind::Script if join_styles => tidy(lines),
            _ => lines,
        }
    }

    /// A whole track as the script it was made from, if it was one.
    pub fn script(&self, track: u32) -> io::Result<Option<String>> {
        let (Kind::Script, mut out) = self.kind(track)? else {
            return Ok(None);
        };
        let packets = self.packets(track, 0..u64::MAX)?;
        let lines = packets.iter().filter_map(|one| {
            let text = String::from_utf8_lossy(&one.data).into_owned();
            let (order, fields) = text.split_once(',')?;
            let order = order.trim().parse::<u64>().ok()?;
            let fields = fields.replace(['\r', '\n'], " ");
            Some((order, script_line(one.start_ms, one.end_ms, &fields)))
        });
        let mut lines = lines.collect::<Vec<_>>();
        // Lines that are shown together are stacked in this order.
        lines.sort_by_key(|(order, _)| *order);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.to_ascii_lowercase().contains("[events]") {
            out.push_str(
                "\n[Events]\nFormat: Layer, Start, End, Style, Name, \
                 MarginL, MarginR, MarginV, Effect, Text\n",
            );
        }
        out.extend(lines.into_iter().map(|(_, line)| line));
        Ok(Some(out))
    }

    /// What precedes the packets of a track.
    pub(super) fn settings(&self, track: u32) -> &[u8] {
        let Form::Matroska { film, .. } = &self.form else {
            return &[];
        };
        film.stream(track).map_or(&[], |one| &one.private)
    }

    /// What a track has for the last while up to `ms`.
    pub(super) fn before(&self, track: u32, ms: u64) -> io::Result<Vec<Timed>> {
        let span = ms.saturating_sub(LONG_MS)..ms + 1;
        let mut found = self.packets(track, span.clone())?;
        found.retain(|one| span.contains(&one.start_ms));
        Ok(found)
    }

    /// A few packets from all over a track, if an index tells where they are.
    pub(super) fn some(&self, track: u32) -> io::Result<Vec<Vec<u8>>> {
        const SOME: usize = 8;
        let Form::Matroska { film, entries, .. } = &self.form else {
            return Ok(Vec::new());
        };
        let Some(track) = film.stream(track) else {
            return Ok(Vec::new());
        };
        let own = entries.get(&track.number).map_or(&[][..], Vec::as_slice);
        // Every other packet may only clear the screen.
        let step = (own.len() / SOME) | 1;
        let own = own.iter().step_by(step).collect::<Vec<_>>();
        read_each(&own, |one| {
            let packet = film.indexed_packet(&self.file, track, one);
            let packet = whole(packet)?.flatten().into_iter();
            Ok(packet.map(|one| one.data).collect())
        })
    }

    /// How a track is written, and what precedes its lines.
    fn kind(&self, track: u32) -> io::Result<(Kind, String)> {
        let no_words = || io::Error::other("this track has no words");
        let Form::Matroska { film, .. } = &self.form else {
            return Ok((Kind::TimedText, String::new()));
        };
        let track = film.stream(track).ok_or_else(no_words)?;
        let kind = match track.codec.as_str() {
            "S_TEXT/UTF8" | "S_TEXT/ASCII" => Kind::SubRip,
            "S_TEXT/ASS" | "S_TEXT/SSA" | "S_ASS" | "S_SSA" => Kind::Script,
            "S_TEXT/WEBVTT" => Kind::WebVtt,
            name if name.starts_with("D_WEBVTT/") => Kind::WebmVtt,
            _ => return Err(no_words()),
        };
        let header = String::from_utf8_lossy(&track.private);
        Ok((kind, header.trim_end_matches('\0').to_owned()))
    }

    /// Everything of a track that is for some time in `span`.
    fn packets(&self, track: u32, span: Range<u64>) -> io::Result<Vec<Timed>> {
        let clock = span.start.saturating_add(self.start_ms)
            ..span.end.saturating_add(self.start_ms);
        let found = match &self.form {
            Form::Matroska {
                film,
                entries,
                places,
            } => {
                let track = film
                    .stream(track)
                    .ok_or_else(|| io::Error::other("no such track"))?;
                let packets = match entries.get(&track.number) {
                    Some(own) => {
                        self.indexed_packets(film, track, own, &clock)?
                    }
                    None => self.packets_around(film, track, places, &clock)?,
                };
                let ms = |ns: u64| ns / 1_000_000;
                let timed = packets.into_iter().map(|one| Timed {
                    start_ms: ms(one.time_ns),
                    end_ms: ms(one.time_ns)
                        + one.duration_ns.map_or(USUAL_MS, ms),
                    data: one.data,
                    beside: one.beside,
                });
                timed.collect::<Vec<_>>()
            }
            Form::Mp4(tracks) => {
                let own = tracks.iter().find(|(index, _)| *index == track);
                let own = own.map_or(&[][..], |(_, samples)| samples);
                let own = own.iter().filter(|one| {
                    one.start_ms < clock.end
                        && one.end_ms > clock.start
                        // Two bytes say that nothing is shown.
                        && (3..LARGEST).contains(&(one.size as usize))
                });
                read_each(&own.collect::<Vec<_>>(), |one| {
                    let size = one.size as usize;
                    let data = exact(&self.file, one.offset, size);
                    Ok(vec![Timed {
                        start_ms: one.start_ms,
                        end_ms: one.end_ms,
                        data: data?,
                        beside: Vec::new(),
                    }])
                })?
            }
        };
        let found = found.into_iter().filter(|one| {
            one.start_ms < clock.end
                && one.end_ms > clock.start
                && one.data.len() <= LARGEST
        });
        let back = |time: u64| time.saturating_sub(self.start_ms);
        let found = found.map(|one| Timed {
            start_ms: back(one.start_ms),
            end_ms: back(one.end_ms),
            ..one
        });
        let mut found = found.collect::<Vec<_>>();
        found.sort_by_key(|one| one.start_ms);
        Ok(found)
    }

    fn indexed_packets(
        &self,
        film: &Matroska,
        track: &Track,
        own: &[IndexEntry],
        clock: &Range<u64>,
    ) -> io::Result<Vec<Packet>> {
        let own = own.iter().filter(|one| {
            let start = one.time_ns / 1_000_000;
            let lasts = one.duration_ns.map_or(LONG_MS, |ns| ns / 1_000_000);
            start < clock.end && start.saturating_add(lasts) >= clock.start
        });
        read_each(&own.collect::<Vec<_>>(), |one| {
            let packet = film.indexed_packet(&self.file, track, one);
            Ok(whole(packet)?.flatten().into_iter().collect())
        })
    }

    /// Looks through the film for packets no index tells about.
    fn packets_around(
        &self,
        film: &Matroska,
        track: &Track,
        places: &[(u64, u64)],
        clock: &Range<u64>,
    ) -> io::Result<Vec<Packet>> {
        let from = clock.start.saturating_sub(LONG_MS);
        let ns = |ms: u64| ms.saturating_mul(1_000_000);
        let first = places.partition_point(|(time, _)| *time <= ns(from));
        let first = first.saturating_sub(1);
        let last = places.partition_point(|(time, _)| *time < ns(clock.end));
        let ends = places.iter().skip(1).map(|(_, place)| *place);
        let ends = ends.chain([u64::MAX]);
        let starts = places.iter().map(|(_, place)| *place);
        let gaps = starts.zip(ends).take(last).skip(first);
        read_each(&gaps.collect::<Vec<_>>(), |(from, to)| {
            let packets = film.packets(&self.file, track, *from..*to);
            Ok(whole(packets)?.unwrap_or_default())
        })
    }
}

/// Leaves out what is damaged. Only a file that cannot be read is an error.
fn whole<T>(read: Result<T, MatroskaError>) -> io::Result<Option<T>> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(MatroskaError::Read(error))
            if error.kind() != io::ErrorKind::UnexpectedEof =>
        {
            Err(error)
        }
        Err(_) => Ok(None),
    }
}

fn matroska(error: MatroskaError) -> io::Error {
    match error {
        MatroskaError::Read(error) => error,
        error => io::Error::new(io::ErrorKind::InvalidData, error.to_string()),
    }
}

fn mp4(error: Mp4Error) -> io::Error {
    match error {
        Mp4Error::Read(error) => error,
        error => io::Error::new(io::ErrorKind::InvalidData, error.to_string()),
    }
}

/// Reads several things at once and keeps their order.
fn read_each<T: Sync, R: Send>(
    items: &[T],
    read: impl Fn(&T) -> io::Result<Vec<R>> + Sync,
) -> io::Result<Vec<R>> {
    let some = |items: &[T]| {
        let mut all = Vec::with_capacity(items.len());
        for item in items {
            all.extend(read(item)?);
        }
        Ok(all)
    };
    if items.len() < READERS * 4 {
        return some(items);
    }
    std::thread::scope(|scope| {
        let parts = items.chunks(items.len().div_ceil(READERS));
        let parts = parts.map(|part| scope.spawn(|| some(part)));
        let parts = parts.collect::<Vec<_>>().into_iter().map(|part| {
            let failed = |_| Err(io::Error::other("a reader stopped"));
            part.join().unwrap_or_else(failed)
        });
        Ok(parts
            .collect::<io::Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf, process::Command};
    use tempfile::TempDir;

    const WORDS: &str = "1\n00:00:01,000 --> 00:00:03,000\nFirst & best\n\n\
        2\n00:00:04,500 --> 00:00:12,000\nA <i>long</i> one\n\n\
        3\n00:00:20,000 --> 00:00:21,000\nLast\n\n";

    /// Half a minute of film with these words in it.
    pub(super) fn film(codec: &str, name: &str) -> (TempDir, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let words = directory.path().join("words.srt");
        fs::write(&words, WORDS).unwrap();
        let path = directory.path().join(name);
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi"])
            .args(["-i", "testsrc2=s=320x180:r=25:d=30", "-i"])
            .arg(&words)
            .args(["-map", "0", "-map", "1", "-c:v", "libx264", "-g", "50"])
            .args(["-preset", "ultrafast", "-c:s", codec])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        (directory, path)
    }

    fn told(film: &Inside, span: Range<u64>) -> Vec<(u64, u64, String)> {
        let lines = film.lines(1, span).unwrap().into_iter();
        lines
            .map(|one| (one.start_ms, one.end_ms, one.text))
            .collect()
    }

    #[test]
    fn lines_are_found_with_and_without_an_index() {
        for (codec, name, container) in [
            ("srt", "film.mkv", "matroska"),
            ("ass", "film.mkv", "matroska"),
            ("webvtt", "film.mkv", "matroska"),
            ("mov_text", "film.mp4", "mp4"),
        ] {
            let (_directory, path) = film(codec, name);
            let mut film = Inside::open(&path.into(), container, 0.0).unwrap();
            if let Form::Matroska { entries, .. } = &film.form {
                assert_eq!(entries[&2].len(), 3, "{codec}");
            }
            for _ in 0..2 {
                let all = told(&film, 0..u64::MAX);
                assert_eq!(
                    all,
                    [
                        (1000, 3000, "First &amp; best".into()),
                        (4500, 12_000, "A <i>long</i> one".into()),
                        (20_000, 21_000, "Last".into()),
                    ],
                    "{codec}"
                );
                // What is still on the screen belongs to a part as well.
                assert_eq!(told(&film, 11_000..15_000), all[1..2]);
                assert_eq!(told(&film, 12_000..20_000), []);
                // A common MKV indexes the picture but not the words. The
                // private reader must qualify each block on its own clock.
                let spans = [1_000..8_000, 9_000..21_000];
                let mut budget = complete::Budget::new(&|| false);
                let complete =
                    film.contained(1, 0.0, &spans, &mut budget).unwrap();
                let times =
                    complete.iter().map(|one| (one.start_ms, one.end_ms));
                assert_eq!(
                    times.collect::<Vec<_>>(),
                    [(1_000, 3_000), (20_000, 21_000)],
                    "{codec}"
                );
                if let Form::Matroska { entries, .. } = &mut film.form {
                    entries.clear();
                }
            }
            // A film whose clock starts later.
            film.start_ms = 500;
            assert_eq!(told(&film, 0..1000)[0].0, 500);
        }
    }

    #[test]
    fn a_script_comes_out_as_it_went_in() {
        let (_directory, path) = film("ass", "film.mkv");
        let film = Inside::open(&path.into(), "matroska", 0.0).unwrap();
        let script = film.script(1).unwrap().unwrap();
        assert!(script.contains("\nStyle: Default,"), "{script}");
        assert_eq!(
            Script::lines(&script),
            film.lines(1, 0..u64::MAX).unwrap(),
            "{script}"
        );
        assert!(film.script(0).is_err());
    }
}
