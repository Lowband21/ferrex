//! Why a file has the title it has, and how far to trust that.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    choice::{Choice, How, MOST_CANDIDATES, Refusal},
    evidence::{
        About, Fit, Household, Said, Subject, length_fit, spoken, spoken_fit,
        title_fit, year_fit,
    },
};
use crate::{error::Result, types::LibraryId};

/// A title that a file could have.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub tmdb_id: u64,
    pub title: String,
    /// Only if it is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    /// The language it was made in, as `en`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_path: Option<String>,
    pub votes: u64,
    /// This and the rest is unknown until somebody has asked for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spoken: Vec<String>,
    /// Who directed the film or created the series.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by: Vec<String>,
    pub fits: Fits,
}

/// How a title fits what a file says.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize,
)]
pub struct Fits {
    pub title: Fit,
    pub year: Fit,
    pub length: Fit,
    pub spoken: Fit,
}

impl Candidate {
    /// What the catalog says about a title, beside what a file says.
    pub fn new(about: &About, said: &Said, household: &Household) -> Self {
        let title = &about.title;
        let original = Some(title.original_name.clone());
        let mut candidate = Self {
            tmdb_id: title.tmdb_id,
            title: title.name.clone(),
            original_title: original
                .filter(|name| !name.is_empty() && *name != title.name),
            year: title.year,
            language: title.language.clone(),
            poster_path: title.poster_path.clone(),
            backdrop_path: title.backdrop_path.clone(),
            votes: title.votes,
            ..Self::default()
        };
        candidate.learn(about, said, household);
        candidate
    }

    /// Takes in what a search did not say. What was found out about its title
    /// before stays true.
    pub fn learn(&mut self, about: &About, said: &Said, household: &Household) {
        self.minutes = about.minutes.filter(|minutes| *minutes > 0);
        self.spoken =
            about.spoken.iter().filter_map(|one| spoken(one)).collect();
        self.by = about.by.clone();
        let name = title_fit(said.title(), about);
        self.fits.title = self.fits.title.or(name);
        self.fits.year = year_fit(said.year(), about.title.year);
        self.measure(said, household);
    }

    /// Compares what only a look into the file can tell.
    fn measure(&mut self, said: &Said, household: &Household) {
        let spoken = self.spoken.iter().chain(&self.language);
        self.fits.length = length_fit(said.minutes, self.minutes);
        self.fits.spoken = spoken_fit(&said.spoken, spoken, household);
    }
}

/// How far a title can be trusted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    Sure,
    Likely,
    Doubtful,
    /// There is none.
    Unmatched,
}

/// What makes a grade less than sure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Likely: nothing says the year, but the length is right.
    TitleAndLength,
    NearYear,
    OtherTitle,
    /// Doubtful: the title is all there is to go by.
    TitleOnly,
    TitleDiffers,
    YearDiffers,
    LengthDiffers,
    SpokenDiffers,
    /// Unmatched.
    SeveralFit,
    NothingFound,
    NothingFits,
    NameCutShort,
    NameSaysNothing,
    NoTitle,
    UnknownId,
    IdsConflict,
}

impl From<Refusal> for Reason {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Tie => Self::SeveralFit,
            Refusal::NothingFound => Self::NothingFound,
            Refusal::NothingFits => Self::NothingFits,
            Refusal::CutShort => Self::NameCutShort,
            Refusal::SaysNothing => Self::NameSaysNothing,
            Refusal::NoTitle => Self::NoTitle,
            Refusal::UnknownId => Self::UnknownId,
            Refusal::IdsConflict => Self::IdsConflict,
        }
    }
}

/// Which title a film file or the folder of a series got, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub library_id: LibraryId,
    pub subject: Subject,
    /// The file of a film or the folder of a series.
    pub path: String,
    /// The film or the series in the library.
    pub media_id: Option<Uuid>,
    pub said: Said,
    /// The chosen one first, then the likeliest.
    pub candidates: Vec<Candidate>,
    pub chosen: Option<u64>,
    pub how: How,
    pub grade: Grade,
    pub reasons: Vec<Reason>,
    /// Somebody looked into the file for its length and what is spoken.
    pub measured: bool,
    /// The candidates are known as well as they can be.
    pub compared: bool,
}

impl Decision {
    pub(super) fn new(
        library_id: LibraryId,
        subject: Subject,
        path: impl Into<String>,
        said: Said,
        choice: &Choice,
    ) -> Self {
        let household = Household::new();
        let candidates = choice.possible.iter().map(|possible| {
            let about = About {
                title: possible.title.clone(),
                ..About::default()
            };
            let mut candidate = Candidate::new(&about, &said, &household);
            candidate.fits.title = possible.name;
            candidate
        });
        let candidates = candidates.collect();
        let mut decision = Self {
            library_id,
            subject,
            path: path.into(),
            media_id: None,
            said,
            candidates,
            chosen: choice.outcome.ok().map(|(tmdb_id, _)| tmdb_id),
            how: choice.how(),
            grade: Grade::Unmatched,
            reasons: choice
                .outcome
                .err()
                .map(Reason::from)
                .into_iter()
                .collect(),
            measured: false,
            compared: false,
        };
        decision.judge();
        decision
    }

    /// The library has this title now, with everything about it.
    pub(super) fn settle(&mut self, media_id: Uuid, about: &About) {
        self.media_id = Some(media_id);
        self.learn(about, &Household::new());
        self.judge();
    }

    /// Takes in what the catalog says about one of the titles.
    pub fn learn(&mut self, about: &About, household: &Household) {
        let id = about.title.tmdb_id;
        let known = self.candidates.iter().position(|one| one.tmdb_id == id);
        let candidate = match known {
            Some(at) => {
                let mut known = self.candidates.remove(at);
                known.learn(about, &self.said, household);
                known
            }
            None => Candidate::new(about, &self.said, household),
        };
        let at = match known {
            _ if self.chosen == Some(id) => 0,
            Some(at) => at,
            None => self.candidates.len(),
        };
        self.candidates.insert(at, candidate);
        self.candidates.truncate(MOST_CANDIDATES);
    }

    /// The title that was chosen.
    pub fn choice(&self) -> Option<&Candidate> {
        let chosen = self.chosen?;
        self.candidates.iter().find(|one| one.tmdb_id == chosen)
    }

    /// Grades what is known now. Why nothing was chosen does not change.
    pub fn judge(&mut self) {
        let Some(chosen) = self.choice() else {
            self.grade = match self.chosen {
                // Nobody has asked the catalog about it yet.
                Some(_) if matches!(self.how, How::Id | How::Correction) => {
                    Grade::Sure
                }
                Some(_) => Grade::Likely,
                None => Grade::Unmatched,
            };
            return;
        };
        (self.grade, self.reasons) = match self.how {
            How::Id | How::Correction => (Grade::Sure, Vec::new()),
            _ => judge(chosen.fits),
        };
    }
}

fn judge(fits: Fits) -> (Grade, Vec<Reason>) {
    // A name without a year still fits only one film of the right length.
    let title_only = fits.year == Fit::Unknown;
    let right_length = fits.length == Fit::Same;
    let doubts = [
        (fits.title == Fit::Different, Reason::TitleDiffers),
        (fits.year == Fit::Different, Reason::YearDiffers),
        (title_only && !right_length, Reason::TitleOnly),
        (fits.length == Fit::Different, Reason::LengthDiffers),
        (fits.spoken == Fit::Different, Reason::SpokenDiffers),
    ];
    let hints = [
        (fits.title == Fit::Close, Reason::OtherTitle),
        (fits.year == Fit::Close, Reason::NearYear),
        (title_only, Reason::TitleAndLength),
    ];
    let those = |all: &[(bool, Reason)]| -> Vec<Reason> {
        let true_ones = all.iter().filter(|(is_so, _)| *is_so);
        true_ones.map(|(_, reason)| *reason).collect()
    };
    let doubts = those(&doubts);
    if !doubts.is_empty() {
        return (Grade::Doubtful, doubts);
    }
    match those(&hints) {
        hints if hints.is_empty() => (Grade::Sure, hints),
        hints => (Grade::Likely, hints),
    }
}

/// Where decisions are kept.
#[async_trait]
pub trait MatchLog: Send + Sync {
    /// Keeps a decision in the place of the last one about the same path.
    async fn keep(&self, decision: &Decision) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::{
        super::choice::{
            choose,
            tests::{Shelf, said},
        },
        *,
    };

    /// What becomes of a name that is found, or of a film that is kept.
    async fn decided(name: &str, year: Option<u16>, kept: u64) -> Decision {
        let shelf = Shelf::prepared();
        let (subject, said) = (Subject::Film, said(name, year));
        let kept = (kept > 0).then_some(kept);
        let choice = choose(&shelf, subject, &said, kept, None).await.unwrap();
        let library = LibraryId::new();
        let mut decision =
            Decision::new(library, subject, "/film.mkv", said, &choice);
        if let Some(chosen) = decision.chosen {
            decision.settle(Uuid::now_v7(), shelf.get(chosen));
            assert_eq!(decision.candidates[0].tmdb_id, chosen);
        }
        decision
    }

    fn verdict(decision: &Decision) -> (Grade, &[Reason]) {
        (decision.grade, &decision.reasons)
    }

    #[tokio::test]
    async fn a_grade_says_how_a_title_was_found() {
        use {Grade::*, Reason::*};
        for (name, year, kept, grade, reasons) in [
            ("Dune", Some(2021), 0, Sure, vec![]),
            ("Dune", Some(2020), 0, Likely, vec![NearYear]),
            ("Dune: Part One", Some(2021), 0, Likely, vec![OtherTitle]),
            ("Rocky", None, 0, Doubtful, vec![TitleOnly]),
            ("Dune", None, 0, Unmatched, vec![SeveralFit]),
            ("Dune", Some(1999), 0, Unmatched, vec![NothingFits]),
            // The library has it already, right or wrong.
            ("Dune", Some(2021), 438631, Sure, vec![]),
            ("Dune", Some(2021), 841, Doubtful, vec![YearDiffers]),
            (
                "Dune",
                Some(1984),
                1366,
                Doubtful,
                vec![TitleDiffers, YearDiffers],
            ),
        ] {
            let decision = decided(name, year, kept).await;
            assert_eq!(
                verdict(&decision),
                (grade, reasons.as_slice()),
                "{name} {year:?} {kept}"
            );
        }
        let kept = decided("Dune", Some(2021), 438631).await;
        assert_eq!(kept.how, How::Kept);
    }
}
