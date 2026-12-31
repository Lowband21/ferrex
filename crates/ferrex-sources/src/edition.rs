//! Whether two files hold the same cut of a title.
//!
//! A position, an opening to skip or a chapter only means something on the
//! timeline it was taken from. So a file joins an edition because its running
//! time and its name agree, never because an origin gave it the same number.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// A cut that calls itself by a name. A file without one has the usual cut.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Cut {
    /// Says that it is the one from the cinema.
    Theatrical,
    /// The director's own.
    Directors,
    /// Longer than the usual one.
    Extended,
    /// As it was before a rating board saw it.
    Unrated,
    /// Called the final cut.
    Final,
    /// Called a special edition.
    Special,
    /// With the taller picture of an IMAX release.
    Imax,
    /// Changed by somebody who did not make the film.
    FanEdit,
}

static CUTS: LazyLock<Vec<(Cut, Regex)>> = LazyLock::new(|| {
    [
        (Cut::FanEdit, r"fan[\W_]?edit"),
        (
            Cut::Directors,
            r"director'?s?[\W_]+(?:cut|edition|version)|\bdc\b",
        ),
        (Cut::Final, r"final[\W_]+cut"),
        (Cut::Extended, r"extended(?:[\W_]+(?:cut|edition|version))?"),
        (Cut::Unrated, r"unrated|uncensored|uncut"),
        (Cut::Special, r"special[\W_]+edition"),
        (Cut::Imax, r"imax"),
        (
            Cut::Theatrical,
            r"theatrical(?:[\W_]+(?:cut|edition|version))?",
        ),
    ]
    .into_iter()
    .filter_map(|(cut, words)| {
        let words = format!(r"(?i)(?:^|[\W_])(?:{words})(?:$|[\W_])");
        Some((cut, Regex::new(&words).ok()?))
    })
    .collect()
});

impl Cut {
    /// The cut that a file name or an origin's title names. `tags` is what
    /// follows the title, so that a film called *The Final Cut* is not one.
    pub fn named_in(tags: &str) -> Option<Self> {
        // A typographic apostrophe is as good as a plain one.
        let tags = tags.replace('\u{2019}', "'");
        CUTS.iter()
            .find(|(_, words)| words.is_match(&tags))
            .map(|(cut, _)| *cut)
    }

    /// Whether files with these names can share a timeline. The one from the
    /// cinema is the usual one, whether it says so or not.
    fn agrees(one: Option<Self>, other: Option<Self>) -> bool {
        let usual =
            |cut: Option<Self>| cut.filter(|cut| *cut != Self::Theatrical);
        usual(one) == usual(other)
    }

    /// For people.
    pub fn label(self) -> &'static str {
        match self {
            Self::Theatrical => "Theatrical cut",
            Self::Directors => "Director's cut",
            Self::Extended => "Extended cut",
            Self::Unrated => "Unrated cut",
            Self::Final => "Final cut",
            Self::Special => "Special edition",
            Self::Imax => "IMAX",
            Self::FanEdit => "Fan edit",
        }
    }
}

/// What decides which edition a file belongs to.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Timeline {
    /// Named by the file or its origin.
    pub cut: Option<Cut>,
    /// Measured, or said by the origin.
    pub duration_ms: Option<u64>,
    /// This server has read the running time from the file itself.
    pub measured: bool,
}

/// How a file relates to an edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// The same picture at the same time. Positions, openings and credits
    /// carry over.
    Same,
    /// The same cut with a different start or end, such as another studio
    /// logo. A position carries over, an opening to skip does not.
    Close,
    /// Nobody has measured enough to say. It must not take the place of
    /// another file by itself.
    Unverified,
    /// Another cut or another speed. It has positions of its own.
    Other,
}

/// Rounding, and the black frames that some releases keep at the end.
const SAME_MS: u64 = 2_000;
/// Logos and the cards after the credits.
const CLOSE_MS: u64 = 90_000;
/// The same, for what is too short to lose a minute and a half.
const CLOSE_SHARE: f64 = 0.015;

impl Timeline {
    /// How a file with the timeline `other` relates to an edition with this
    /// one.
    ///
    /// Television in 25 pictures a second shows a film four percent faster.
    /// That is another timeline although every picture is there.
    pub fn fit(&self, other: &Self) -> Fit {
        if !Cut::agrees(self.cut, other.cut) {
            return Fit::Other;
        }
        let (Some(one), Some(two)) = (self.duration_ms, other.duration_ms)
        else {
            return Fit::Unverified;
        };
        let apart = one.abs_diff(two);
        let share = apart as f64 / one.max(two).max(1) as f64;
        if apart > CLOSE_MS || share > CLOSE_SHARE {
            return Fit::Other;
        }
        // What an origin says about its file is rounded, copied or wrong.
        if !(self.measured && other.measured) {
            return Fit::Unverified;
        }
        if apart <= SAME_MS {
            Fit::Same
        } else {
            Fit::Close
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(cut: Option<Cut>, minutes: f64) -> Timeline {
        Timeline {
            cut,
            duration_ms: Some((minutes * 60_000.0) as u64),
            measured: true,
        }
    }

    #[test]
    fn a_cut_is_read_from_what_follows_the_title() {
        let cases = [
            ("(1982) Director's Cut 2160p", Some(Cut::Directors)),
            ("(1982) Director\u{2019}s Cut", Some(Cut::Directors)),
            ("1982.The.Final.Cut.1080p", Some(Cut::Final)),
            ("(2003) [Extended Edition]", Some(Cut::Extended)),
            ("2009 EXTENDED 1080p", Some(Cut::Extended)),
            ("(2017) UNRATED", Some(Cut::Unrated)),
            ("(1977) Special Edition", Some(Cut::Special)),
            ("(2023) Theatrical", Some(Cut::Theatrical)),
            // Restored pictures and other packaging leave the timeline alone.
            ("(1979) Remastered 4K", None),
            ("(2008) 1080p AC3", None),
            // Only whole words count.
            ("(2010) Climax 720p", None),
        ];
        for (tags, cut) in cases {
            assert_eq!(Cut::named_in(tags), cut, "{tags}");
        }
    }

    #[test]
    fn only_a_measured_equal_length_is_the_same_edition() {
        let film = measured(None, 117.0);
        assert_eq!(film.fit(&measured(None, 117.02)), Fit::Same);
        assert_eq!(
            film.fit(&measured(Some(Cut::Theatrical), 117.0)),
            Fit::Same
        );
        assert_eq!(film.fit(&measured(None, 118.0)), Fit::Close);
        // The origin's word is not a measurement, however well it fits.
        let said = Timeline {
            measured: false,
            ..film
        };
        assert_eq!(film.fit(&said), Fit::Unverified);
        let unknown = Timeline::default();
        assert_eq!(film.fit(&unknown), Fit::Unverified);
    }

    #[test]
    fn another_cut_or_speed_is_another_edition() {
        let film = measured(None, 117.0);
        assert_eq!(
            film.fit(&measured(Some(Cut::Directors), 117.0)),
            Fit::Other
        );
        assert_eq!(film.fit(&measured(None, 129.0)), Fit::Other);
        // The same film in 25 instead of 24 pictures a second.
        assert_eq!(film.fit(&measured(None, 117.0 * 0.96)), Fit::Other);
        // A wrong length counts even when only the origin gave it.
        let said = Timeline {
            measured: false,
            ..measured(None, 90.0)
        };
        assert_eq!(film.fit(&said), Fit::Other);
        // Half a minute is much of a short film.
        assert_eq!(measured(None, 7.0).fit(&measured(None, 7.5)), Fit::Other);
    }
}
