//! HLS playlists. Every piece is listed from the start, so a player can seek
//! anywhere at once.

use super::{grid::Grid, session::video_range};
use ferrex_model::playback::facts::{Label, Transfer};
use std::fmt::Write;

/// A picture as the main playlist describes it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Rendition {
    pub width: u32,
    pub height: u32,
    pub frame_rate: Option<f64>,
    pub codec: String,
    /// What the same stream is to a player with Dolby Vision.
    pub supplemental: Option<String>,
    pub transfer: Transfer,
    /// Bits per second, sound included.
    pub average: u64,
    pub peak: u64,
}

pub(super) struct SoundEntry<'a> {
    pub label: &'a Label,
    pub channels: u16,
    pub address: String,
}

pub(super) fn main<'a>(
    sounds: impl Iterator<Item = SoundEntry<'a>>,
    pictures: impl Iterator<Item = (&'a Rendition, String)>,
    sound_codecs: &[&str],
) -> String {
    let mut out = String::from(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n",
    );
    let mut names = Vec::new();
    for (n, sound) in sounds.enumerate() {
        // The first one plays unless the viewer picks another. A player that
        // may choose by itself goes by the language of the device.
        let first = if n == 0 { "YES" } else { "NO" };
        let _ = write!(
            out,
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"sound\",NAME=\"{}\",\
             DEFAULT={first},AUTOSELECT={first},CHANNELS=\"{}\"",
            unique(name(sound.label, n), &mut names),
            sound.channels,
        );
        language(&mut out, sound.label);
        let _ = writeln!(out, ",URI=\"{}\"", sound.address);
    }
    for (picture, address) in pictures {
        let _ = write!(
            out,
            "#EXT-X-STREAM-INF:BANDWIDTH={},AVERAGE-BANDWIDTH={},\
             RESOLUTION={}x{}",
            picture.peak.max(1),
            picture.average.max(1),
            picture.width,
            picture.height,
        );
        // One name missing would be worse than none at all.
        if !picture.codec.is_empty() {
            let codecs = [&[picture.codec.as_str()], sound_codecs].concat();
            let _ = write!(out, ",CODECS=\"{}\"", codecs.join(","));
        }
        if let Some(rate) = picture.frame_rate {
            let _ = write!(out, ",FRAME-RATE={rate:.3}");
        }
        if let Some(codec) = &picture.supplemental {
            let _ = write!(out, ",SUPPLEMENTAL-CODECS=\"{codec}\"");
        }
        let _ = write!(out, ",VIDEO-RANGE={}", video_range(picture.transfer));
        if !sound_codecs.is_empty() {
            out.push_str(",AUDIO=\"sound\"");
        }
        let _ = writeln!(out, "\n{address}");
    }
    out
}

/// The pieces of one track.
pub(super) fn track(
    grid: &Grid,
    head: String,
    piece: impl Fn(usize) -> String,
) -> String {
    let mut out = String::with_capacity(grid.len() * 100 + 200);
    let _ = write!(
        out,
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{}\n\
         #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n\
         #EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-MAP:URI=\"{head}\"\n",
        grid.longest_ms().div_ceil(1000).max(1),
    );
    for n in 0..grid.len() {
        let seconds = grid.duration_ms(n) as f64 / 1000.0;
        let _ = write!(out, "#EXTINF:{seconds:.3},\n{}\n", piece(n));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

/// What a player's menu calls a track.
fn name(label: &Label, n: usize) -> String {
    let name = label.title.as_deref().or(label.language.as_deref());
    let name = name.map(|name| {
        // A quoted value has no way to write these.
        name.replace(['"', '\n', '\r'], " ").trim().to_owned()
    });
    name.filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Track {}", n + 1))
}

/// Players drop a track that shares its name with another.
fn unique(mut name: String, taken: &mut Vec<String>) -> String {
    let plain = name.clone();
    let mut n = 2;
    while taken.contains(&name) {
        name = format!("{plain} {n}");
        n += 1;
    }
    taken.push(name.clone());
    name
}

fn language(out: &mut String, label: &Label) {
    let valid = |tag: &&str| {
        !tag.is_empty()
            && tag
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    if let Some(tag) = label.language.as_deref().filter(valid) {
        let _ = write!(out, ",LANGUAGE=\"{tag}\"");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_unique_and_cannot_break_out() {
        let label = |title: &str| Label {
            title: Some(title.into()),
            language: Some("en\",URI=\"x".into()),
            ..Label::default()
        };
        let labels =
            [label("Main \"mix\""), label("Main \"mix\""), label("\"")];
        let sounds = labels.iter().map(|label| SoundEntry {
            label,
            channels: 2,
            address: "?a".into(),
        });
        let text = main(sounds, std::iter::empty(), &[]);
        for name in ["Main  mix", "Main  mix 2", "Track 3"] {
            assert!(text.contains(&format!("NAME=\"{name}\"")), "{text}");
        }
        assert!(!text.contains("LANGUAGE"));
    }

    #[test]
    fn a_track_lists_every_piece_and_its_exact_length() {
        let grid = Grid::new(10_500, None, false);
        let text = track(&grid, "?i".into(), |n| format!("?p{n}"));
        assert!(text.contains("#EXT-X-TARGETDURATION:7\n"));
        assert!(text.ends_with(
            "#EXTINF:4.000,\n?p0\n#EXTINF:6.500,\n?p1\n#EXT-X-ENDLIST\n"
        ));
    }
}
