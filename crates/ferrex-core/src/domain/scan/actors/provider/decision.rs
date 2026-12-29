//! Why a file has the title it has, and how far to trust that.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    choice::{Choice, How, MOST_CANDIDATES, Refusal},
    evidence::{
        About, Fit, Household, ProviderId, Said, Source, Subject, Title, Told,
        length_fit, spoken, spoken_fit, title_fit, year_fit,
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
    IdDiffers,
    TitleDiffers,
    YearDiffers,
    LengthDiffers,
    SpokenDiffers,
    /// Doubtful if a program chose one of the titles, or else unmatched.
    IdsConflict,
    /// Unmatched.
    SeveralFit,
    NamesDiffer,
    NothingFound,
    NothingFits,
    NameCutShort,
    NameSaysNothing,
    NoTitle,
    UnknownId,
}

impl From<Refusal> for Reason {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Tie => Self::SeveralFit,
            Refusal::NamesDiffer => Self::NamesDiffer,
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

/// What a look into the file of a film, or into the episodes of a series,
/// found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measured {
    /// How long it is, or an episode as a rule.
    pub minutes: Option<u32>,
    pub spoken: Vec<String>,
    /// How long the catalog says that the same episodes are.
    pub episode: Option<u32>,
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
        let mut said = Said {
            looked_up: choice.looked_up.clone(),
            ..said
        };
        if let Some(name) = &choice.reading {
            said.read_as(name);
        }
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

    /// Why something has a title that it got before anybody kept decisions.
    pub fn of_known(
        library_id: LibraryId,
        subject: Subject,
        path: impl Into<String>,
        media_id: Uuid,
        said: Said,
        about: &About,
    ) -> Self {
        let choice = Choice::known(about.title.tmdb_id, How::Kept);
        let mut decision = Self::new(library_id, subject, path, said, &choice);
        let mut numbers = decision.said.ids.iter();
        if numbers.any(|id| about.numbers.contains(&id.value))
            && !decision.has_another_number()
        {
            decision.how = How::Id;
        }
        decision.settle(media_id, about);
        decision
    }

    /// Whether the file has the number of another title. That of the program
    /// that put it there counts more than those in names and files.
    fn has_another_number(&self) -> bool {
        let [hinted, written] = self.said.numbers();
        let hinted = self.leads_elsewhere(&hinted);
        hinted
            .or_else(|| self.leads_elsewhere(&written))
            .unwrap_or(false)
    }

    /// Whether one of these numbers is of another title. Nothing if nobody
    /// knows where they lead.
    fn leads_elsewhere(&self, ids: &[&ProviderId]) -> Option<bool> {
        let titles = ids.iter().filter_map(|id| self.said.title_of(id));
        let elsewhere = titles.map(|title| Some(title) != self.chosen);
        elsewhere.reduce(|one, other| one || other)
    }

    /// Whether the program that put it there says this title.
    fn is_brought(&self) -> bool {
        let [hinted, _] = self.said.numbers();
        self.how == How::Id && self.leads_elsewhere(&hinted) == Some(false)
    }

    /// Takes in which film somebody had chosen for another file in its folder.
    /// If the program that put it there says another one, that can be a new
    /// film or an old mistake of the program, so people have to tell.
    pub async fn recall(&mut self, log: &dyn MatchLog) -> Result<()> {
        if !self.is_brought() {
            return Ok(());
        }
        let earlier = log.chosen_beside(self.library_id, &self.path).await?;
        if let Some(earlier) = earlier.filter(|one| self.chosen != Some(*one)) {
            let (value, from) = (ProviderId::Tmdb(earlier), Source::Somebody);
            self.said.ids.push(Told { value, from });
            self.judge();
        }
        Ok(())
    }

    /// The library has this title now, with everything about it.
    pub(super) fn settle(&mut self, media_id: Uuid, about: &About) {
        self.media_id = Some(media_id);
        self.said.read_like(about);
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
                // The same episodes tell more than those of the whole series.
                let measured = known.minutes.filter(|_| {
                    self.subject == Subject::Series && self.chosen == Some(id)
                });
                known.learn(about, &self.said, household);
                if measured.is_some() {
                    known.minutes = measured;
                    known.measure(&self.said, household);
                }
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

    /// Adds a title that could be meant, unless it is there already.
    pub(super) fn offer(&mut self, title: &Title) {
        let mut known = self.candidates.iter();
        if self.candidates.len() < MOST_CANDIDATES
            && !known.any(|one| one.tmdb_id == title.tmdb_id)
        {
            let about = About {
                title: title.clone(),
                ..About::default()
            };
            let household = Household::new();
            let candidate = Candidate::new(&about, &self.said, &household);
            self.candidates.push(candidate);
        }
    }

    /// Takes in what a look into the file found.
    pub fn measure(&mut self, found: Measured, household: &Household) {
        self.said.minutes = found.minutes;
        self.said.spoken = found.spoken;
        self.measured = true;
        if let Some(chosen) = self.chosen
            && let Some(episode) = found.episode
        {
            let mut all = self.candidates.iter_mut();
            if let Some(series) = all.find(|one| one.tmdb_id == chosen) {
                series.minutes = Some(episode);
            }
        }
        for candidate in &mut self.candidates {
            candidate.measure(&self.said, household);
        }
        let doubtful = self.grade == Grade::Doubtful;
        self.judge();
        // Nobody looks for other titles as long as this one seems right.
        self.compared &= doubtful || self.grade != Grade::Doubtful;
    }

    /// The title that was chosen.
    pub fn choice(&self) -> Option<&Candidate> {
        let chosen = self.chosen?;
        self.candidates.iter().find(|one| one.tmdb_id == chosen)
    }

    pub(super) fn local(
        library_id: LibraryId,
        subject: Subject,
        path: &str,
        media_id: Uuid,
        said: Said,
    ) -> Self {
        Self {
            library_id,
            subject,
            path: path.to_owned(),
            media_id: Some(media_id),
            said,
            candidates: Vec::new(),
            chosen: None,
            how: How::Local,
            grade: Grade::Likely,
            reasons: Vec::new(),
            measured: true,
            compared: true,
        }
    }

    /// Grades what is known now. Why nothing was chosen does not change.
    pub fn judge(&mut self) {
        if self.how == How::Local {
            return;
        }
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
        let [_, written] = self.said.numbers();
        (self.grade, self.reasons) = match self.how {
            // A program chose this title, and a file beside it or somebody
            // says another.
            How::Id if self.leads_elsewhere(&written) == Some(true) => {
                (Grade::Doubtful, vec![Reason::IdsConflict])
            }
            How::Id | How::Correction => (Grade::Sure, Vec::new()),
            _ => judge(chosen.fits, self.has_another_number()),
        };
    }
}

fn judge(fits: Fits, another_number: bool) -> (Grade, Vec<Reason>) {
    // A name without a year still fits only one film of the right length.
    let title_only = fits.year == Fit::Unknown;
    let right_length = fits.length == Fit::Same;
    let doubts = [
        (another_number, Reason::IdDiffers),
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

/// Where decisions are kept, and what people said about them.
#[async_trait]
pub trait MatchLog: Send + Sync {
    /// The title that somebody chose for a film file or the folder of a
    /// series. It comes before everything else.
    async fn chosen(
        &self,
        library_id: LibraryId,
        subject: Subject,
        path: &str,
    ) -> Result<Option<u64>>;

    /// The title that one of them had when somebody ignored it, or before its
    /// folder came to this library or to another disk. It goes on to have that
    /// one, also after it was away.
    async fn before(
        &self,
        library_id: LibraryId,
        path: &str,
    ) -> Result<Option<u64>>;

    /// A published local subject stays local on rescan, including after
    /// indexing was reset and an external service has become reachable.
    async fn local_approval(
        &self,
        _decision: &Decision,
    ) -> Result<Option<bool>> {
        Ok(None)
    }
    async fn was_local(&self, _item: Uuid) -> Result<bool> {
        Ok(false)
    }

    /// The numbers that a program gave with a film file or the folder of a
    /// series, if one put it there.
    async fn hinted(&self, path: &str) -> Result<Vec<ProviderId>>;

    /// The film that somebody chose last for a file in the folder of this one.
    /// It has to be a folder that a program made for a single film.
    async fn chosen_beside(
        &self,
        library_id: LibraryId,
        path: &str,
    ) -> Result<Option<u64>>;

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
    use std::path::Path;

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

    #[tokio::test]
    async fn a_look_into_the_file_can_change_the_grade() {
        use {Grade::*, Reason::*};
        let nobody = Household::new();
        let french: Household = ["fr".to_owned()].into();
        for (name, year, minutes, spoken, household, grade, reasons) in [
            // Without a year, the length settles it.
            (
                "Rocky",
                None,
                119,
                "en",
                &nobody,
                Likely,
                vec![TitleAndLength],
            ),
            (
                "Rocky",
                None,
                45,
                "en",
                &nobody,
                Doubtful,
                vec![TitleOnly, LengthDiffers],
            ),
            ("Dune", Some(2021), 149, "en", &nobody, Sure, vec![]),
            ("Dune", Some(2021), 170, "en", &nobody, Sure, vec![]),
            (
                "Dune",
                Some(2021),
                60,
                "en",
                &nobody,
                Doubtful,
                vec![LengthDiffers],
            ),
            (
                "Dune",
                Some(2021),
                155,
                "fr",
                &nobody,
                Doubtful,
                vec![SpokenDiffers],
            ),
            // Everything is dubbed here.
            ("Dune", Some(2021), 155, "fr", &french, Sure, vec![]),
            ("Dune", Some(2021), 155, "", &nobody, Sure, vec![]),
        ] {
            let mut decision = decided(name, year, 0).await;
            let spoken = spoken.split_terminator(' ').map(str::to_owned);
            let found = Measured {
                minutes: Some(minutes),
                spoken: spoken.collect(),
                episode: None,
            };
            decision.measure(found, household);
            assert!(decision.measured);
            assert_eq!(
                verdict(&decision),
                (grade, reasons.as_slice()),
                "{name} {year:?} {minutes}"
            );
        }
    }

    #[test]
    fn a_film_in_the_library_is_right_if_either_name_fits() {
        let shelf = Shelf::prepared();
        for (path, known, reasons) in [
            ("The.Fall.2006.1080p-GRP/grp-tf.mkv", 14784, vec![]),
            ("Rocky.1976-2006.1080p/Rocky.II.1979.mkv", 1367, vec![]),
            ("Rocky.1976.Remastered.1080p/rocky.mkv", 1366, vec![]),
            ("Rocky.German.1976.1080p/01 - Rocky.mkv", 1366, vec![]),
            ("Dune (1984)/Dune.2021.mkv", 841, vec![]),
            ("Dune (1984)/Dune.2021.mkv", 438631, vec![]),
            (
                "Dune (1984)/Dune.2021.mkv",
                1366,
                vec![Reason::TitleDiffers, Reason::YearDiffers],
            ),
            // The file does not say that the year of the folder is wrong.
            (
                "Rocky (1990) [1080p]/Rocky.mkv",
                1366,
                vec![Reason::YearDiffers],
            ),
        ] {
            let decision = Decision::of_known(
                LibraryId::new(),
                Subject::Film,
                path,
                Uuid::now_v7(),
                Said::of_film_name(Path::new(path), true).unwrap(),
                shelf.get(known),
            );
            assert_eq!(decision.reasons, reasons, "{path} {known}");
        }
    }

    #[test]
    fn the_same_episodes_tell_more_than_the_whole_series() {
        let (shelf, nobody) = (Shelf::prepared(), Household::new());
        let mut series = Decision::of_known(
            LibraryId::new(),
            Subject::Series,
            "/The Office",
            Uuid::now_v7(),
            said("The Office", Some(2001)),
            shelf.get(2996),
        );
        assert_eq!(series.grade, Grade::Sure);
        let found = Measured {
            minutes: Some(25),
            episode: Some(50),
            ..Measured::default()
        };
        series.measure(found, &nobody);
        let too_short = (Grade::Doubtful, &[Reason::LengthDiffers][..]);
        assert_eq!(verdict(&series), too_short);
        // For a series TMDB often has no length, or only a rough one.
        for minutes in [None, Some(25)] {
            let about = About {
                minutes,
                ..shelf.get(2996).clone()
            };
            series.learn(&about, &nobody);
            series.judge();
            assert_eq!(verdict(&series), too_short, "{minutes:?}");
        }
    }
}
