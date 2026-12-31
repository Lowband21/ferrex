//! Clear WebVTT renditions of a transport-stream presentation.
//!
//! An HLS subtitle playlist has its own boundaries, media sequence and
//! refresh rate. Join cues to the actual video clock (RFC 8216 §3.5), never
//! to filenames or sequence numbers. Keep optional text off the video path.
use super::{
    Problem, Result,
    disk::Part,
    feed::{Feed, Rendition},
    network::Network,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, path::Path, sync::Arc, time::Duration};
use tokio::{
    fs,
    io::{AsyncWrite, AsyncWriteExt},
    task::JoinHandle,
};

/// MPEG presentation time wraps after about 26.5 hours.
const WRAP: i64 = 1 << 33;
const BLOCK: usize = 64 * 1024;
const MAX_CUES: usize = 1024;

/// Read the first video presentation time from a TS packet carrying a PES
/// header. No probing or additional connections to the receiver are needed.
pub(super) fn pts(data: &[u8]) -> Option<i64> {
    for packet in data.chunks_exact(188).take(1024) {
        if packet[0] != 0x47
            || packet[1] & 0xc0 != 0x40
            || packet[3] & 0xd0 != 0x10
        {
            continue;
        }
        let offset = if packet[3] & 0x20 != 0 {
            5 + usize::from(packet[4])
        } else {
            4
        };
        let Some(header) = packet.get(offset..offset + 14) else {
            continue;
        };
        if !header.starts_with(&[0, 0, 1])
            || header[3] & 0xf0 != 0xe0
            || header[7] & 0x80 == 0
            || header[8] < 5
        {
            continue;
        }
        let p = &header[9..];
        if p[0] & p[2] & p[4] & 1 == 0 {
            continue;
        }
        return Some(
            (i64::from(p[0] & 14) << 29)
                | (i64::from(p[1]) << 22)
                | (i64::from(p[2] & 254) << 14)
                | (i64::from(p[3]) << 7)
                | i64::from(p[4] >> 1),
        );
    }
    None
}

fn millis(s: &str) -> Option<i64> {
    let (time, ms) = s.split_once('.')?;
    let parse = |n: &str| {
        n.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| n.parse::<i64>().ok())
            .flatten()
    };
    let mut parts = time.rsplit(':');
    let sec = parse(parts.next()?)?;
    let min = parse(parts.next()?)?;
    let hours = parse(parts.next().unwrap_or("0"))?;
    if parts.next().is_some()
        || sec >= 60
        || min >= 60
        || hours > 999
        || ms.len() != 3
    {
        return None;
    }
    Some(((hours * 60 + min) * 60 + sec) * 1000 + parse(ms)?)
}

fn timestamp_map(header: &str) -> Option<i64> {
    let Some(line) = header
        .lines()
        .find_map(|l| l.trim().strip_prefix("X-TIMESTAMP-MAP="))
    else {
        return Some(0);
    };
    let mut local = None;
    let mut mpeg = None;
    for field in line.split(',').map(str::trim) {
        if let Some(time) = field.strip_prefix("LOCAL:") {
            local = millis(time);
        }
        if let Some(stamp) = field.strip_prefix("MPEGTS:") {
            mpeg = stamp.parse::<i64>().ok();
        }
    }
    Some(mpeg.filter(|v| (0..WRAP).contains(v))? - local? * 90)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Cue {
    start: i64,
    end: i64,
    text: String,
}

// Re-emit plain text only. Never forward CSS, voice tags, remote URIs from
// the master playlist, timing directives or untrusted cue formatting.
fn plain(lines: impl Iterator<Item = impl AsRef<str>>) -> String {
    let mut text = String::new();
    for line in lines {
        let mut tag = false;
        if !text.is_empty() {
            text.push('\n')
        }
        for c in line.as_ref().chars() {
            match c {
                '<' => tag = true,
                '>' => tag = false,
                _ if !tag && !c.is_control() && c != '{' && c != '}' => {
                    text.push(c)
                }
                _ => (),
            }
            if text.len() >= 1024 {
                return text;
            }
        }
    }
    text.trim().to_owned()
}

fn decode(data: &[u8]) -> Option<Vec<Cue>> {
    let s = std::str::from_utf8(data)
        .ok()?
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut blocks = s.split("\n\n");
    let header = blocks.next()?;
    if header.split_whitespace().next()? != "WEBVTT" {
        return None;
    }
    let base = timestamp_map(header)?;
    let mut out = Vec::new();
    for block in blocks.take(MAX_CUES) {
        let mut lines = block.trim().lines();
        let Some(first) = lines.next() else { continue };
        if first.starts_with("NOTE") || first == "STYLE" || first == "REGION" {
            continue;
        }
        let timing = if first.contains("-->") {
            first
        } else {
            lines.next().unwrap_or_default()
        };
        let Some((a, b)) = timing.split_once("-->") else {
            continue;
        };
        let Some(start) = millis(a.trim()) else {
            continue;
        };
        let Some(end) = b.split_whitespace().next().and_then(millis) else {
            continue;
        };
        if !(1..=120_000).contains(&(end - start)) {
            continue;
        }
        let text = plain(lines);
        if !text.is_empty() {
            out.push(Cue {
                start: base + start * 90,
                end: base + end * 90,
                text,
            });
        }
    }
    Some(out)
}

fn time(at: i64) -> String {
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        at / 3_600_000,
        at / 60_000 % 60,
        at / 1000 % 60,
        at % 1000
    )
}

#[derive(Default)]
struct Recent {
    valid: bool,
    cues: VecDeque<Cue>,
}
impl Recent {
    fn extend(&mut self, batch: Vec<Cue>) {
        self.valid = true;
        for cue in batch {
            if self.cues.iter().rev().take(64).any(|c| *c == cue) {
                continue;
            }
            self.cues.push_back(cue);
            if self.cues.len() > MAX_CUES {
                self.cues.pop_front();
            }
        }
    }

    fn during(&self, from: i64, len: i64) -> Vec<Cue> {
        let mut result = Vec::new();
        for cue in &self.cues {
            let start = ((cue.start - from + WRAP / 2).rem_euclid(WRAP)
                - WRAP / 2)
                .div_euclid(90);
            let end = start + (cue.end - cue.start) / 90;
            if end > 0 && start < len {
                result.push(Cue {
                    start: start.max(0),
                    end: end.min(len),
                    text: cue.text.clone(),
                });
            }
            if result.len() == 128 {
                break;
            }
        }
        result.sort_by_key(|c| c.start);
        result.dedup();
        result
    }
}

struct Reader {
    lang: String,
    data: Arc<Mutex<Recent>>,
    task: JoinHandle<()>,
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.task.abort()
    }
}

pub(super) struct Tracks(Vec<Reader>);
impl Tracks {
    pub async fn start(net: &Network, descriptions: &[Rendition]) -> Self {
        let mut tracks = Vec::<Reader>::new();
        for track in descriptions.iter().take(2) {
            if tracks.iter().any(|r| r.lang == track.language) {
                continue;
            }
            let data = Arc::new(Mutex::new(Recent::default()));
            let cache = data.clone();
            let net = net.clone();
            let url = track.url.clone();
            let task = tokio::spawn(async move {
                loop {
                    let result = Feed::read_text(&net, &url, |bytes| {
                        if let Some(batch) = decode(bytes) {
                            cache.lock().extend(batch)
                        }
                    })
                    .await;
                    if result.is_ok() {
                        return;
                    }
                    // The video must keep playing if this optional track
                    // disappears or a child origin has not been allowed.
                    tokio::time::sleep(Duration::from_secs(12)).await;
                }
            });
            tracks.push(Reader {
                lang: track.language.clone(),
                data,
                task,
            });
        }
        // Bound startup even for a provider with a broken subtitle service.
        if !tracks.is_empty() {
            let _ = tokio::time::timeout(Duration::from_millis(600), async {
                while tracks
                    .iter()
                    .any(|t| !t.data.lock().valid && !t.task.is_finished())
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
        }
        Self(tracks)
    }

    pub fn empty(&self) -> bool {
        self.0.is_empty()
    }

    pub async fn store(
        &self,
        path: &Path,
        input: i64,
        output: i64,
        duration: u64,
    ) -> Option<Summary> {
        let packet = Section {
            pts: output,
            tracks: self
                .0
                .iter()
                .filter_map(|r| {
                    let data = r.data.lock();
                    data.valid.then(|| Text {
                        lang: r.lang.clone(),
                        cues: data.during(input, duration as i64),
                    })
                })
                .collect(),
        };
        if packet.tracks.is_empty() {
            return None;
        }
        let block = serde_json::to_vec(&packet).ok()?;
        if block.len() > BLOCK {
            return None;
        }
        let file = path.with_extension("captions");
        let mut output = fs::File::create_new(&file).await.ok()?;
        if output.write_all(&block).await.is_err()
            || output.flush().await.is_err()
        {
            drop(output);
            let _ = fs::remove_file(file).await;
            return None;
        }
        Some(packet.summary(block.len()))
    }
}

#[derive(Serialize, Deserialize)]
struct Text {
    lang: String,
    cues: Vec<Cue>,
}
#[derive(Serialize, Deserialize)]
struct Section {
    pts: i64,
    tracks: Vec<Text>,
}

/// The timeline retains just the languages, occupancy and size. The cue
/// payload shares the segment's lifetime on the recording volume.
#[derive(Debug, Clone)]
pub(super) struct Summary {
    pub languages: Vec<(String, bool)>,
    pub bytes: u64,
}
impl Section {
    fn summary(&self, len: usize) -> Summary {
        Summary {
            languages: self
                .tracks
                .iter()
                .map(|t| (t.lang.clone(), !t.cues.is_empty()))
                .collect(),
            bytes: len as u64,
        }
    }
    async fn read(path: &Path) -> Option<(Self, usize)> {
        let file = path.with_extension("captions");
        let meta = fs::symlink_metadata(&file).await.ok()?;
        if !meta.is_file() || meta.len() > BLOCK as u64 {
            return None;
        }
        let data = fs::read(file).await.ok()?;
        let value: Self = serde_json::from_slice(&data).ok()?;
        if !(0..WRAP).contains(&value.pts)
            || value.tracks.len() > 2
            || value.tracks.iter().any(|t| {
                t.lang.len() != 3
                    || !t.lang.bytes().all(|v| v.is_ascii_lowercase())
                    || t.cues.iter().any(|c| {
                        c.start < 0 || c.end <= c.start || c.end > 120_000
                    })
            })
        {
            return None;
        }
        Some((value, data.len()))
    }
}

pub(super) async fn recover(path: &Path) -> Option<Summary> {
    let (section, n) = Section::read(path).await?;
    Some(section.summary(n))
}

fn render(section: &Section, lang: &str, base: i64) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    if let Some(track) = section.tracks.iter().find(|t| t.lang == lang) {
        for cue in &track.cues {
            let _ = writeln!(
                text,
                "{} --> {}\n{}\n",
                time(base + cue.start),
                time(base + cue.end),
                cue.text
            );
        }
    }
    text
}

pub(super) async fn webvtt(p: &Part, lang: &str) -> String {
    if p.captions.is_some()
        && let Some((section, _)) = Section::read(&p.path).await
    {
        return format!(
            "WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:{}\n\n{}",
            section.pts,
            render(&section, lang, 0)
        );
    }
    "WEBVTT\n\n".to_owned()
}

pub(super) fn recorded(parts: &[Part]) -> Vec<String> {
    let mut langs = Vec::new();
    for p in parts {
        if let Some(summary) = &p.captions {
            for (lang, cues) in &summary.languages {
                if *cues && !langs.contains(lang) {
                    langs.push(lang.clone());
                }
                if langs.len() == 2 {
                    return langs;
                }
            }
        }
    }
    langs
}

pub(super) async fn write_track(
    parts: &[Part],
    lang: &str,
    mut writer: impl AsyncWrite + Unpin,
) -> Result<()> {
    writer
        .write_all(b"WEBVTT\n\n")
        .await
        .map_err(|_| Problem::Converter)?;
    let mut at = 0;
    for p in parts {
        if p.captions.is_some()
            && let Some((section, _)) = Section::read(&p.path).await
        {
            writer
                .write_all(render(&section, lang, at).as_bytes())
                .await
                .map_err(|_| Problem::Converter)?;
        }
        at += p.millis as i64;
    }
    writer.shutdown().await.map_err(|_| Problem::Converter)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_timing_crosses_clock_wrap_and_segment_boundaries() {
        let mut cached = Recent::default();
        let data = format!(
            "WEBVTT\r\nX-TIMESTAMP-MAP=LOCAL:00:00:01.000,MPEGTS:{}\r\n\r\nNOTE\nNever render this\n\n1\n00:01.000 --> 00:04.000 align:start\n<v Test>Coast</v>\n\n00:02.000 --> 00:01.000\nInvalid",
            WRAP - 90_000
        );
        for _ in 0..2 {
            cached.extend(decode(data.as_bytes()).unwrap());
        }
        let before = cached.during(WRAP - 180_000, 2000);
        let after = cached.during(0, 4000);
        assert_eq!(before.len(), 1);
        assert_eq!((before[0].start, before[0].end), (1000, 2000));
        assert_eq!(after.len(), 1);
        assert_eq!((after[0].start, after[0].end), (0, 2000));
        assert_eq!(after[0].text, "Coast");
        assert!(
            decode(b"WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00.000,MPEGTS:-123")
                .is_none()
        );
        assert!(decode(b"WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00.000,MPEGTS:18446744073709551615").is_none());
        assert!(pts(&[0x47; 188]).is_none());
    }
}
