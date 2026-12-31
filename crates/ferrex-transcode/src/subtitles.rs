//! Subtitles, inside films and beside them, for players that do not read them
//! there: as text to send, or as pictures to draw.

mod beside;
mod inside;
mod markup;
mod pictures;

pub use beside::{Beside, find};
#[cfg(test)]
pub(crate) use pictures::tests as made;
pub(crate) use pictures::{Pictures, screen};

use crate::input::Input;
use ferrex_model::playback::{
    device::SubtitleFormat,
    facts::{MediaFacts, SubtitleForm},
    plan::SubtitleChoice,
};
pub(crate) use inside::Inside;
use markup::{Line, Script, subrip, to_subrip, to_webvtt, webvtt};
use std::{io, ops::Range, path::Path};

/// Whether the words of a track can be read in this kind of file.
pub(crate) fn readable(container: &str, codec: &str) -> bool {
    match container {
        "matroska" | "webm" => {
            matches!(codec, "subrip" | "ass" | "ssa" | "webvtt")
        }
        "mp4" => codec == "mov_text",
        _ => false,
    }
}

/// The form in which a player gets subtitles beside the picture. It names the
/// ones it takes with the best first, but styles have to be there already.
pub(crate) fn format(
    codec: &str,
    takes: &[SubtitleFormat],
) -> Option<SubtitleFormat> {
    let styled = matches!(codec, "ass" | "ssa");
    let mut takes = takes.iter().copied();
    takes.find(|format| match format {
        SubtitleFormat::Ass => styled,
        SubtitleFormat::Srt | SubtitleFormat::WebVtt => true,
        SubtitleFormat::Unknown => false,
    })
}

/// The words of one subtitle track.
#[derive(Debug)]
pub(crate) enum Words {
    /// Read from the film where they are needed.
    Inside(Inside, u32),
    Beside(Vec<Line>),
}

impl Words {
    /// `files` are those that [`find`] found.
    pub fn open(
        film: &Input,
        facts: &MediaFacts,
        files: &[Beside],
        choice: &SubtitleChoice,
    ) -> io::Result<Self> {
        match choice {
            SubtitleChoice::Track(track) => {
                let film = Inside::open(film, &facts.container, facts.start)?;
                Ok(Self::Inside(film, *track))
            }
            SubtitleChoice::File(name) => {
                let file = files.iter().find(|one| one.name == *name);
                let file = file.ok_or(io::ErrorKind::NotFound)?;
                Ok(Self::Beside(read(file)?.lines))
            }
            SubtitleChoice::Off => Err(io::ErrorKind::NotFound.into()),
        }
    }

    /// A part of a track for a stream, whose own clock starts at `zero_ms`.
    ///
    /// A line that goes on into the next part is cut there: some players
    /// would show it twice if both parts had all of it.
    pub fn piece(&self, span: Range<u64>, zero_ms: u64) -> io::Result<String> {
        const BLINK_MS: u64 = 40;
        let lines = match self {
            Self::Inside(film, track) => film.lines(*track, span.clone())?,
            Self::Beside(lines) => lines.clone(),
        };
        let lines = lines.into_iter().filter_map(|line| {
            let start_ms = line.start_ms.max(span.start);
            let end_ms = line.end_ms.min(span.end);
            let cut = (start_ms, end_ms) != (line.start_ms, line.end_ms);
            let least = if cut { BLINK_MS } else { 1 };
            (start_ms + least <= end_ms).then_some(Line {
                start_ms,
                end_ms,
                ..line
            })
        });
        let map = format!(
            "X-TIMESTAMP-MAP=MPEGTS:{},LOCAL:00:00:00.000\n",
            zero_ms * 90
        );
        Ok(to_webvtt(&lines.collect::<Vec<_>>(), &map))
    }
}

/// All the words of one subtitle track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    lines: Vec<Line>,
    /// As it was written, where that says more than the lines do.
    script: Option<String>,
}

impl Document {
    /// Reads a track inside or beside `film`. That can take the disk as long
    /// as a read for each line.
    pub fn read(
        film: &Path,
        facts: &MediaFacts,
        choice: &SubtitleChoice,
    ) -> io::Result<Self> {
        match choice {
            SubtitleChoice::Track(track) => {
                let film = film.into();
                let film = Inside::open(&film, &facts.container, facts.start)?;
                Ok(Self {
                    lines: film.lines(*track, 0..u64::MAX)?,
                    script: film.script(*track)?,
                })
            }
            SubtitleChoice::File(name) => {
                let mut files = find(film).into_iter();
                let file = files.find(|one| one.name == *name);
                read(&file.ok_or(io::ErrorKind::NotFound)?)
            }
            SubtitleChoice::Off => Err(io::ErrorKind::NotFound.into()),
        }
    }

    /// It in a form that players take. `None` for one it never had.
    pub fn write(&self, format: SubtitleFormat) -> Option<String> {
        match format {
            SubtitleFormat::Ass => self.script.clone(),
            SubtitleFormat::Srt => Some(to_subrip(&self.lines)),
            SubtitleFormat::WebVtt => Some(to_webvtt(&self.lines, "")),
            SubtitleFormat::Unknown => None,
        }
    }
}

fn read(file: &Beside) -> io::Result<Document> {
    if file.form != SubtitleForm::Text {
        return Err(io::Error::other("these subtitles are pictures"));
    }
    let text = beside::read(&file.path, file.label.language.as_deref())?;
    let (lines, script) = match file.codec.as_str() {
        "ass" | "ssa" => (Script::lines(&text), Some(text)),
        "webvtt" => (webvtt(&text), None),
        _ => (subrip(&text), None),
    };
    Ok(Document { lines, script })
}

/// Same label rules as the video player, given only the part between the
/// video's exact stem and the subtitle extension.
pub fn text_label(qualifiers: &str) -> ferrex_model::playback::facts::Label {
    beside::label(qualifiers, true)
}

/// Bounded subtitle text from an already authorized file. Keep ASS styles,
/// collision rules and drawing commands intact. Reconstruct timed text to
/// ensure that a demuxer cannot interpret a disguised playlist as a source.
pub struct Sidecar {
    text: String,
    format: &'static str,
}

impl Sidecar {
    pub fn parse(
        bytes: Vec<u8>,
        format: &str,
        language: Option<&str>,
    ) -> Option<Self> {
        const LIMIT: usize = 4 << 20;
        if bytes.is_empty() || bytes.len() > LIMIT {
            return None;
        }
        let text = beside::decode(bytes, language);
        if text.contains('\0') || text.len() > LIMIT {
            return None;
        }
        let (text, format) = match format {
            "ass" | "ssa" => {
                // FFmpeg renders these through libass's script reader. Do not
                // send arbitrary inputs to the multimedia format detector.
                let first = text
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty() && !line.starts_with(';'))?;
                if !first.eq_ignore_ascii_case("[Script Info]")
                    || !text.lines().any(|line| {
                        line.trim().eq_ignore_ascii_case("[Events]")
                    })
                    || !text
                        .lines()
                        .any(|line| line.trim_start().starts_with("Dialogue:"))
                {
                    return None;
                }
                (text, if format == "ass" { "ass" } else { "ssa" })
            }
            "vtt" => {
                let lines = webvtt(&text);
                if lines.is_empty() {
                    return None;
                }
                (to_webvtt(&lines, ""), "vtt")
            }
            "srt" => {
                let lines = subrip(&text);
                if lines.is_empty() {
                    return None;
                }
                (to_subrip(&lines), "srt")
            }
            _ => return None,
        };
        if text.len() > LIMIT {
            return None;
        }
        Some(Self { text, format })
    }

    pub fn into_text(self) -> String {
        self.text
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn stage(self) -> io::Result<(tempfile::TempDir, bool)> {
        // Use a private directory and constant names in the worker. The
        // directory stays alive across restarts and seeks.
        let dir = tempfile::Builder::new()
            .prefix("ferrex-words-")
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()?;
        let script = matches!(self.format, "ass" | "ssa");
        let text = if self.format == "vtt" {
            to_subrip(&webvtt(&self.text))
        } else {
            self.text
        };
        std::fs::write(
            dir.path()
                .join(if script { "words.ass" } else { "words.srt" }),
            text,
        )?;
        Ok((dir, script))
    }
}

#[cfg(test)]
mod checked_text {
    use super::*;

    #[test]
    fn catalog_sidecar_preserves_ass_and_rejects_disguised_playlists() {
        let body = "[Script Info]\nPlayResY: 480\n[Events]\nDialogue: 0,0:00:00.00,0:00:02.00,Default,,0,0,0,,{\\pos(20,40)}Sign\n";
        assert_eq!(
            Sidecar::parse(body.as_bytes().to_vec(), "ass", None)
                .unwrap()
                .into_text(),
            body
        );
        for ext in ["ass", "ssa", "srt", "vtt"] {
            assert!(
                Sidecar::parse(
                    b"#EXTM3U\n#EXTINF:1,\nfile:///other\n".to_vec(),
                    ext,
                    None
                )
                .is_none()
            );
        }
        let mixed=b"#EXTM3U\nfile:///other\n\n1\n00:00:01,000 --> 00:00:02,000\nTest\n\n";
        let safe = Sidecar::parse(mixed.to_vec(), "srt", None)
            .unwrap()
            .into_text();
        assert!(safe.contains("Test") && !safe.contains("other"));
        let label = text_label("eng.forced.signs");
        assert!(label.forced);
        assert_eq!(label.language.as_deref(), Some("eng"));
    }
}

impl std::fmt::Debug for Sidecar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sidecar")
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}
