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

/// Per-playback guard for explicitly enabled opening and ending skips.
/// A manual seek through a theme or a rewind to watch it must work.
#[derive(Default, Debug)]
pub struct ThemeSkips {
    previous: Option<u64>,
    seen: Vec<u64>,
}

impl ThemeSkips {
    /// Call on confirmed, playing samples. Recreate the guard for each cut.
    /// A marker at the very beginning may precede the first clock sample.
    pub fn observe(
        &mut self,
        notes: &CatalogNotes,
        at: u64,
        duration: u64,
    ) -> Option<u64> {
        let previous = self.previous.replace(at);
        let theme = notes.markers.iter().find(|m| {
            matches!(m.kind, MarkerKind::Opening | MarkerKind::Ending)
                && m.start_ms <= at
                && at < m.end_ms
        })?;
        if self.seen.contains(&theme.start_ms) {
            return None;
        }
        // Also consume skipped-over starts. Resuming in the middle of a
        // theme is not permission to jump forward on this or a later tick.
        self.seen.push(theme.start_ms);
        let entered = previous.map_or(at <= 1_500, |before| {
            before < theme.start_ms && at.saturating_sub(before) <= 2_500
        });
        let length = theme.end_ms.saturating_sub(theme.start_ms);
        let overlaps = notes.markers.iter().any(|other| {
            !std::ptr::eq(other, theme)
                && other.start_ms < theme.end_ms
                && theme.start_ms < other.end_ms
        });
        // Missing clocks, an ending that runs into EOF, or a questionable
        // interval leave the viewer in control. Preserve playback after it.
        (entered
            && (10_000..=180_000).contains(&length)
            && duration.saturating_sub(theme.end_ms) >= 2_000
            && !overlaps)
            .then_some(theme.end_ms)
    }
}

impl CatalogNotes {
    /// Read the supplied lyrics and chapter markers at the decoder position.
    pub fn cue(&self, source_ms: u64, adjustment_ms: i32) -> CatalogCue {
        self.cue_for(source_ms, adjustment_ms, 0)
    }

    /// Sheet zero is the default. Additional languages have independent clocks.
    pub fn lyric_sheet(&self, index: u32) -> Option<&super::Lyrics> {
        if index == 0 {
            self.lyrics.as_ref()
        } else {
            self.lyric_tracks
                .get(index as usize - 1)
                .map(|track| &track.sheet)
        }
    }

    /// Display name of this selection, including the unlabeled original.
    pub fn lyric_label(&self, index: u32) -> &str {
        index
            .checked_sub(1)
            .and_then(|i| self.lyric_tracks.get(i as usize))
            .map(|track| track.language.as_str())
            .or(self.lyric_language.as_deref())
            .unwrap_or("Original")
    }

    /// Use the selected sheet at the decoder position. A language change
    /// never moves the player or changes marker timing.
    pub fn cue_for(
        &self,
        source_ms: u64,
        adjustment_ms: i32,
        index: u32,
    ) -> CatalogCue {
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
        let Some(sheet) = self.lyric_sheet(index) else {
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
    fn catalog_lyric_languages_have_independent_offsets_and_do_not_seek() {
        let sheet = |at, offset_ms| Lyrics {
            offset_ms,
            lines: vec![LyricLine {
                at_ms: Some(at),
                text: "test".into(),
                words: vec![],
            }],
        };
        let notes = CatalogNotes {
            lyrics: Some(sheet(500, 100)),
            lyric_tracks: vec![crate::catalog::LyricTrack {
                language: "fr".into(),
                sheet: sheet(800, -100),
            }],
            ..Default::default()
        };
        assert_eq!(notes.lyric_label(0), "Original");
        assert_eq!(notes.lyric_label(1), "fr");
        assert_eq!(notes.cue_for(450, 0, 0).line, Some(0));
        assert_eq!(notes.cue_for(450, 0, 1).line, None);
        assert_eq!(notes.cue_for(900, 0, 1).line, Some(0));
        assert_eq!(notes.lyric_sheet(1).unwrap().seek_to(0, 0), Some(900));
        assert!(notes.lyric_sheet(2).is_none());
        assert_eq!(notes.cue_for(450, 0, 0), notes.cue(450, 0));
    }

    #[test]
    fn catalog_theme_skip_requires_natural_entry_and_respects_credits() {
        let mut notes = CatalogNotes {
            markers: vec![
                Marker {
                    kind: MarkerKind::Recap,
                    start_ms: 0,
                    end_ms: 30_000,
                },
                Marker {
                    kind: MarkerKind::Opening,
                    start_ms: 60_000,
                    end_ms: 150_000,
                },
                Marker {
                    kind: MarkerKind::Ending,
                    start_ms: 900_000,
                    end_ms: 990_000,
                },
                Marker {
                    kind: MarkerKind::PostCredits,
                    start_ms: 990_000,
                    end_ms: 998_000,
                },
            ],
            ..Default::default()
        };
        let mut guard = ThemeSkips::default();
        let end = 1_000_000;
        assert_eq!(guard.observe(&notes, 0, end), None);
        assert_eq!(guard.observe(&notes, 59_800, end), None);
        assert_eq!(guard.observe(&notes, 60_500, end), Some(150_000));
        assert_eq!(guard.observe(&notes, 59_900, end), None);
        assert_eq!(guard.observe(&notes, 60_000, end), None);
        assert_eq!(guard.observe(&notes, 899_900, end), None);
        assert_eq!(guard.observe(&notes, 900_000, end), Some(990_000));
        assert_eq!(guard.observe(&notes, 990_000, end), None);
        assert_eq!(ThemeSkips::default().observe(&notes, 61_000, end), None);
        for duration in [990_000, 990_999, 0] {
            let mut cut = ThemeSkips::default();
            cut.observe(&notes, 899_900, duration);
            assert_eq!(cut.observe(&notes, 900_300, duration), None);
        }
        notes.markers[3].start_ms = 985_000;
        let mut cut = ThemeSkips::default();
        cut.observe(&notes, 899_900, end);
        assert_eq!(cut.observe(&notes, 900_100, end), None);
        notes.markers.truncate(1);
        notes.markers[0].kind = MarkerKind::Opening;
        assert_eq!(
            ThemeSkips::default().observe(&notes, 401, end),
            Some(30_000)
        );
        let mut jump = ThemeSkips::default();
        jump.observe(&notes, 151_000, end);
        assert_eq!(jump.observe(&notes, 50, end), None);
    }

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
