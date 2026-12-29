//! Source-clock decisions shared by the embedded and phone players.
//! The host supplies a confirmed decoder time. A wall-clock tick does not
//! advance a cue when paused, seeking or buffering.

use super::{CatalogNotes, Marker, MarkerKind};

/// Current lyric and safe skip affordance for one playback sample.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogCue {
    /// Index of the current CD track in the same continuous file.
    pub track: Option<u32>,
    /// Zero-based active line. Untimed text is still readable.
    pub line: Option<u32>,
    /// Text before the active word, in the original script.
    pub prior: String,
    /// Highlighted word. Kept separate to avoid UTF-16 indexing on phones.
    pub word: String,
    /// Text following that word.
    pub rest: String,
    /// A bounded, manually invoked skip. Preview and post-credit scenes
    /// never create a skip or shorten the episode.
    pub skip: Option<Marker>,
}

impl CatalogNotes {
    /// Read the supplied lyrics and chapter markers at the decoder position.
    pub fn cue(&self, source_ms: u64, adjustment_ms: i32) -> CatalogCue {
        let skip = self
            .markers
            .iter()
            .find(|marker| {
                matches!(
                    marker.kind,
                    MarkerKind::Opening
                        | MarkerKind::Ending
                        | MarkerKind::Recap
                ) && marker.start_ms <= source_ms
                    && source_ms < marker.end_ms
            })
            .cloned();
        let track = self
            .cue_tracks
            .partition_point(|track| track.start_ms <= source_ms)
            .checked_sub(1)
            .and_then(|i| u32::try_from(i).ok());
        let mut cue = CatalogCue {
            skip,
            track,
            ..Default::default()
        };
        let Some(sheet) = &self.lyrics else {
            return cue;
        };
        let Some(index) = sheet.line_at(source_ms, adjustment_ms) else {
            return cue;
        };
        cue.line = u32::try_from(index).ok();
        let line = &sheet.lines[index];
        let at = i128::from(source_ms)
            + i128::from(adjustment_ms)
            + i128::from(sheet.offset_ms);
        let cut = line.words.partition_point(|w| i128::from(w.at_ms) <= at);
        if let Some(word) = line.words[..cut].last() {
            let range = word.start as usize..word.end as usize;
            if let Some(text) = line.text.get(range.clone()) {
                cue.prior = line.text[..range.start].to_owned();
                cue.word = text.to_owned();
                cue.rest = line.text[range.end..].to_owned();
            }
        }
        cue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{LyricLine, LyricWord, Lyrics};

    #[test]
    fn word_boundaries_and_skips_use_the_source_clock() {
        let notes = CatalogNotes {
            lyrics: Some(Lyrics {
                offset_ms: 100,
                lines: vec![LyricLine {
                    at_ms: Some(600),
                    text: "A 例 B".into(),
                    words: vec![LyricWord {
                        at_ms: 700,
                        start: 2,
                        end: 5,
                    }],
                }],
            }),
            markers: vec![
                Marker {
                    kind: MarkerKind::Opening,
                    start_ms: 200,
                    end_ms: 800,
                },
                Marker {
                    kind: MarkerKind::PostCredits,
                    start_ms: 800,
                    end_ms: 1200,
                },
            ],
            ..Default::default()
        };
        assert_eq!(notes.cue(500, -100).line, None);
        assert_eq!(notes.cue(600, -100).line, Some(0));
        let cue = notes.cue(700, -100);
        assert_eq!(
            (cue.prior.as_str(), cue.word.as_str(), cue.rest.as_str()),
            ("A ", "例", " B")
        );
        assert_eq!(cue.skip.unwrap().end_ms, 800);
        assert!(notes.cue(800, 0).skip.is_none());
    }
}
