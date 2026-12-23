//! HLS playlists. Every piece is listed from the start, so a player can seek
//! anywhere at once.

use super::{grid::Grid, session::video_range};
use crate::language;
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
    pub codec: &'a str,
    pub channels: u16,
    pub address: String,
}

pub(super) struct TextEntry<'a> {
    pub label: &'a Label,
    /// Shown without anybody asking for it.
    pub on: bool,
    pub address: String,
}

pub(super) fn main<'a>(
    sounds: &[SoundEntry<'a>],
    texts: &[TextEntry<'a>],
    pictures: impl Iterator<Item = (&'a Rendition, String)>,
    one_variant: bool,
) -> String {
    let mut out = String::new();
    let yes = |answer| if answer { "YES" } else { "NO" };
    // One group for each codec. A player takes the codec of a soundtrack from
    // the variants that name its group. With more than one there it has to
    // open every soundtrack to find out, and all of them would be made. One
    // that takes no other variant opens them anyway.
    let mut groups = Vec::<Vec<&str>>::new();
    for codec in sounds.iter().map(|sound| sound.codec) {
        if groups.iter().any(|group| group.contains(&codec)) {
            continue;
        }
        match groups.last_mut() {
            Some(only) if one_variant => only.push(codec),
            _ => groups.push(vec![codec]),
        }
    }
    let named = names(sounds.iter().map(|sound| sound.label));
    for (n, (sound, name)) in sounds.iter().zip(named).enumerate() {
        // The first one plays unless the viewer picks another. A player that
        // may choose by itself goes by the language of the device.
        let first = yes(n == 0);
        let group = groups.iter().position(|one| one.contains(&sound.codec));
        let _ = write!(
            out,
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"sound{}\",NAME=\"{name}\",\
             DEFAULT={first},AUTOSELECT={first},CHANNELS=\"{}\"",
            group.unwrap_or_default(),
            sound.channels,
        );
        language(&mut out, sound.label);
        if sound.label.visual_impaired {
            out.push_str(
                ",CHARACTERISTICS=\"public.accessibility.describes-video\"",
            );
        }
        let _ = writeln!(out, ",URI=\"{}\"", sound.address);
    }
    let named = names(texts.iter().map(|text| text.label));
    for (text, name) in texts.iter().zip(named) {
        let on = yes(text.on);
        let _ = write!(
            out,
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"text\",NAME=\"{name}\",\
             DEFAULT={on},AUTOSELECT={on},FORCED={}",
            yes(text.label.forced),
        );
        language(&mut out, text.label);
        if text.label.hearing_impaired {
            out.push_str(
                ",CHARACTERISTICS=\"public.accessibility.\
                 transcribes-spoken-dialog,\
                 public.accessibility.describes-music-and-sound\"",
            );
        }
        let _ = writeln!(out, ",URI=\"{}\"", text.address);
    }
    let mut variants = String::new();
    for (picture, address) in pictures {
        let sounds = groups.iter().map(Vec::as_slice).enumerate().map(Some);
        let silent = groups.is_empty().then_some(None);
        for sound in sounds.chain(silent) {
            variant(&mut variants, picture, sound, !texts.is_empty());
            let _ = writeln!(variants, "\n{address}");
        }
    }
    // FFmpeg takes the time from what is listed first.
    let (first, second) = if one_variant {
        (variants, out)
    } else {
        (out, variants)
    };
    format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n\
         {first}{second}"
    )
}

/// A picture together with a group of soundtracks and their codecs.
fn variant(
    out: &mut String,
    picture: &Rendition,
    sound: Option<(usize, &[&str])>,
    texts: bool,
) {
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
        let _ = write!(out, ",CODECS=\"{}", picture.codec);
        for codec in sound.iter().flat_map(|(_, codecs)| *codecs) {
            let _ = write!(out, ",{codec}");
        }
        out.push('"');
    }
    if let Some(rate) = picture.frame_rate {
        let _ = write!(out, ",FRAME-RATE={rate:.3}");
    }
    if let Some(codec) = &picture.supplemental {
        let _ = write!(out, ",SUPPLEMENTAL-CODECS=\"{codec}\"");
    }
    let _ = write!(out, ",VIDEO-RANGE={}", video_range(picture.transfer));
    // Apple's player lists captions that do not exist unless it is told so.
    out.push_str(",CLOSED-CAPTIONS=NONE");
    if let Some((group, _)) = sound {
        let _ = write!(out, ",AUDIO=\"sound{group}\"");
    }
    if texts {
        out.push_str(",SUBTITLES=\"text\"");
    }
}

/// The pieces of one track, and what precedes them if anything does.
pub(super) fn track(
    grid: &Grid,
    head: Option<String>,
    piece: impl Fn(usize) -> String,
) -> String {
    let mut out = String::with_capacity(grid.len() * 100 + 200);
    let _ = write!(
        out,
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{}\n\
         #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n\
         #EXT-X-INDEPENDENT-SEGMENTS\n",
        grid.longest_ms().div_ceil(1000).max(1),
    );
    if let Some(head) = head {
        let _ = writeln!(out, "#EXT-X-MAP:URI=\"{head}\"");
    }
    for n in 0..grid.len() {
        let seconds = grid.duration_ms(n) as f64 / 1000.0;
        let _ = write!(out, "#EXTINF:{seconds:.3},\n{}\n", piece(n));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

/// What a player's menu calls these tracks. Each name is there once, since
/// players drop a track that shares its name with another.
pub(crate) fn names<'a>(
    labels: impl Iterator<Item = &'a Label>,
) -> Vec<String> {
    let mut taken = Vec::<String>::new();
    for (n, label) in labels.enumerate() {
        let plain = name(label, n);
        let mut name = plain.clone();
        let mut more = 2;
        while taken.contains(&name) {
            name = format!("{plain} {more}");
            more += 1;
        }
        taken.push(name);
    }
    taken
}

fn name(label: &Label, n: usize) -> String {
    let commentary = label.commentary.then_some("Commentary");
    let name = label.title.as_deref().or(commentary).map(str::to_owned);
    // The same as in LANGUAGE tells an app that the track has no title.
    let name = name.or_else(|| spoken(label));
    let name = name.map(|name| {
        // A quoted value has no way to write these.
        name.replace(['"', '\n', '\r'], " ").trim().to_owned()
    });
    name.filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Track {}", n + 1))
}

fn language(out: &mut String, label: &Label) {
    if let Some(tag) = spoken(label) {
        let _ = write!(out, ",LANGUAGE=\"{tag}\"");
    }
}

fn spoken(label: &Label) -> Option<String> {
    label.language.as_deref().and_then(language::tag)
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
        let sounds = labels.each_ref().map(|label| SoundEntry {
            label,
            codec: "ac-3",
            channels: 2,
            address: "?a".into(),
        });
        let text = main(&sounds, &[], std::iter::empty(), false);
        for name in ["Main  mix", "Main  mix 2", "Track 3"] {
            assert!(text.contains(&format!("NAME=\"{name}\"")), "{text}");
        }
        assert!(!text.contains("LANGUAGE"));
    }

    #[test]
    fn soundtracks_share_a_variant_only_where_the_player_takes_no_other() {
        let label = Label::default();
        let sounds = ["mp4a.40.2", "ac-3", "mp4a.40.2"];
        let sounds = sounds.map(|codec| SoundEntry {
            label: &label,
            codec,
            channels: 2,
            address: "?a".into(),
        });
        let picture = Rendition {
            width: 1920,
            height: 1080,
            frame_rate: None,
            codec: "avc1.640028".into(),
            supplemental: None,
            transfer: Transfer::Sdr,
            average: 1,
            peak: 2,
        };
        let text = |one_variant| {
            let pictures = [(&picture, "?v".to_owned())].into_iter();
            main(&sounds, &[], pictures, one_variant)
        };
        let groups = |text: &str| {
            let after = |part: &str| part.as_bytes()[0] - b'0';
            let named = text.split("GROUP-ID=\"sound").skip(1).map(after);
            named.collect::<Vec<_>>()
        };
        let (each, one) = (text(false), text(true));
        assert_eq!(groups(&each), [0, 1, 0]);
        assert_eq!(each.matches("#EXT-X-STREAM-INF").count(), 2);
        assert!(each.contains("CODECS=\"avc1.640028,mp4a.40.2\""));
        assert!(each.contains("CODECS=\"avc1.640028,ac-3\""));
        assert_eq!(groups(&one), [0, 0, 0]);
        let picture_first = |text: &str| text.find("?v") < text.find("?a");
        assert!(picture_first(&one) && !picture_first(&each));
        assert_eq!(one.matches("#EXT-X-STREAM-INF").count(), 1);
        assert!(one.contains("CODECS=\"avc1.640028,mp4a.40.2,ac-3\""));
    }

    #[test]
    fn a_track_lists_every_piece_and_its_exact_length() {
        let grid = Grid::new(10_500, None, false);
        let text = track(&grid, Some("?i".into()), |n| format!("?p{n}"));
        assert!(text.contains("#EXT-X-TARGETDURATION:7\n"));
        assert!(text.ends_with(
            "#EXTINF:4.000,\n?p0\n#EXTINF:6.500,\n?p1\n#EXT-X-ENDLIST\n"
        ));
    }
}
