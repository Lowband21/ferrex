//! Finds the title that a film file or the folder of a series stands for, and
//! rather none than a guess.

use std::collections::HashMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tracing::debug;

use super::{
    evidence::{
        About, Fit, ProviderId, Said, Subject, Title, cut_short, says_nothing,
        title_fit, year_fit,
    },
    tmdb_match::{
        RankedTitle, YearRank, rank_titles, select_match, select_other_name,
    },
};
use crate::{
    domain::{
        media::tv_parser::TvParser,
        scan::orchestration::series::clean_series_title,
    },
    error::{MediaError, Result},
    infra::media::providers::ProviderError,
};

/// So many titles are kept for people to choose from.
pub(super) const MOST_CANDIDATES: usize = 8;
/// Looking for other names takes a request for each title.
const MOST_NAMED: usize = 6;

/// Where titles come from.
#[async_trait]
pub trait Catalog: Send + Sync {
    /// Titles with such a name, the likeliest first.
    async fn search(
        &self,
        subject: Subject,
        name: &str,
        year: Option<u16>,
        region: Option<&str>,
    ) -> std::result::Result<Found, ProviderError>;

    /// Everything about one of them.
    async fn about(
        &self,
        subject: Subject,
        tmdb_id: u64,
    ) -> std::result::Result<About, ProviderError>;

    /// The number of a title that another provider has a number for.
    async fn number_of(
        &self,
        subject: Subject,
        id: &ProviderId,
    ) -> std::result::Result<Option<u64>, ProviderError>;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub titles: Vec<Title>,
    /// There are too many to show them all.
    pub more: bool,
}

/// How a title was chosen.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// Somebody said so.
    Correction,
    /// By a number in the name or in a file beside it.
    Id,
    /// The file had it already.
    Kept,
    TitleAndYear,
    /// The year is one off.
    TitleAndNearYear,
    /// Nothing says the year.
    TitleOnly,
    /// The title is called that elsewhere.
    OtherTitle,
    /// Nothing was chosen.
    None,
    /// Nothing was chosen, because several fit.
    Tie,
}

/// Why nothing was chosen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Refusal {
    /// Several titles fit equally well.
    Tie,
    NothingFound,
    /// Something was found, but not this.
    NothingFits,
    /// What was found goes on where the name ends.
    CutShort,
    /// The name says that it is a part of something, such as `Extras disc 3`.
    SaysNothing,
    /// There is no name to look for.
    NoTitle,
    /// No title has the number that was given.
    UnknownId,
    /// The numbers belong to different titles.
    IdsConflict,
}

impl From<Refusal> for MediaError {
    /// These words are how the rest of the scan tells them apart.
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Tie => Self::Conflict("media_match_ambiguous".into()),
            Refusal::NothingFound
            | Refusal::NothingFits
            | Refusal::CutShort
            | Refusal::SaysNothing => {
                Self::NotFound("media_match_not_found".into())
            }
            Refusal::NoTitle => {
                Self::NotFound("title required without an explicit ID".into())
            }
            Refusal::UnknownId => Self::NotFound(
                "explicit provider ID has no matching TMDB item".into(),
            ),
            Refusal::IdsConflict => {
                Self::Conflict("media_identity_conflict".into())
            }
        }
    }
}

/// A title that something could be, and how its name fits.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Possible {
    pub title: Title,
    pub name: Fit,
}

/// What came of looking for a title.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Choice {
    pub outcome: std::result::Result<(u64, How), Refusal>,
    /// What was found, the likeliest first.
    pub possible: Vec<Possible>,
}

impl Choice {
    pub fn known(tmdb_id: u64, how: How) -> Self {
        Self {
            outcome: Ok((tmdb_id, how)),
            possible: Vec::new(),
        }
    }

    fn refused(refusal: Refusal) -> Self {
        Self {
            outcome: Err(refusal),
            possible: Vec::new(),
        }
    }

    pub fn how(&self) -> How {
        match self.outcome {
            Ok((_, how)) => how,
            Err(Refusal::Tie) => How::Tie,
            Err(_) => How::None,
        }
    }
}

/// Decides for what is `said`. Numbers come first, and then the title that a
/// file is known by already.
pub(super) async fn choose(
    catalog: &dyn Catalog,
    subject: Subject,
    said: &Said,
    kept: Option<u64>,
    region: Option<&str>,
) -> Result<Choice> {
    if let Some(choice) = by_number(catalog, subject, said).await? {
        return Ok(choice);
    }
    if let Some(tmdb_id) = kept {
        return Ok(Choice::known(tmdb_id, How::Kept));
    }
    match said.title().filter(|name| !is_no_title(subject, name)) {
        Some(name) => {
            look_for(catalog, subject, name, said.year(), region).await
        }
        None => Ok(Choice::refused(Refusal::NoTitle)),
    }
}

async fn by_number(
    catalog: &dyn Catalog,
    subject: Subject,
    said: &Said,
) -> Result<Option<Choice>> {
    let mut numbers = Vec::new();
    for id in &said.ids {
        let number = match &id.value {
            ProviderId::Tmdb(number) => Some(*number),
            id => match catalog.number_of(subject, id).await {
                Ok(number) => number,
                Err(ProviderError::NotFound) => None,
                Err(ProviderError::ParseError(reason)) => {
                    return Err(MediaError::Conflict(reason));
                }
                Err(error) => {
                    return Err(MediaError::Internal(format!(
                        "TMDB external ID lookup failed: {error}"
                    )));
                }
            },
        };
        let Some(number) = number else {
            return Ok(Some(Choice::refused(Refusal::UnknownId)));
        };
        numbers.push(number);
    }
    if numbers.windows(2).any(|pair| pair[0] != pair[1]) {
        return Ok(Some(Choice::refused(Refusal::IdsConflict)));
    }
    Ok(numbers.first().map(|id| Choice::known(*id, How::Id)))
}

/// Folders of a series can be named after a part of it.
fn is_no_title(subject: Subject, name: &str) -> bool {
    let name = clean_series_title(name);
    let parts = ["unknown series", "extras", "special", "specials"];
    name.is_empty()
        || subject == Subject::Series
            && (parts.contains(&name.to_ascii_lowercase().as_str())
                || TvParser::parse_season_folder(&name).is_some())
}

/// Looks for a title by its name. The year narrows the search. Without a
/// result the search goes on without it, as names are often a year off.
async fn look_for(
    catalog: &dyn Catalog,
    subject: Subject,
    name: &str,
    year: Option<u16>,
    region: Option<&str>,
) -> Result<Choice> {
    let mut seen: Vec<Title> = Vec::new();
    // Names from elsewhere only settle it if every title was looked at.
    let mut all_seen = true;
    let searches = [year, None];
    let once = usize::from(year.is_none());
    for asked in searches.into_iter().skip(once) {
        let found = catalog
            .search(subject, name, asked, region)
            .await
            .map_err(|error| {
                MediaError::Internal(format!("TMDB search failed: {error}"))
            })?;
        debug!(
            %name, ?year, ?asked, titles = found.titles.len(),
            "searched for a title"
        );
        all_seen &= !found.more;
        for title in found.titles {
            if !seen.iter().any(|one| one.tmdb_id == title.tmdb_id) {
                seen.push(title);
            }
        }
        // A tie ends it. The wider search could show only one of the two.
        let ranked = rank_titles(name, year, &seen);
        let outcome = match select_match(&ranked) {
            Err(_) => Some(Err(Refusal::Tie)),
            Ok(Some(title)) => {
                let year = year_fit(year, title.year);
                Some(Ok((title.tmdb_id, how_by(year))))
            }
            Ok(None) => None,
        };
        if let Some(outcome) = outcome {
            return Ok(Choice {
                outcome,
                possible: possible(&ranked),
            });
        }
    }

    let ranked = rank_titles(name, year, &seen);
    let mut possible = possible(&ranked);
    let plausible: Vec<_> = ranked
        .iter()
        .filter(|title| {
            matches!(
                title.year,
                YearRank::NotApplicable | YearRank::Diff(0 | 1)
            )
        })
        .cloned()
        .collect();
    let outcome = if all_seen && plausible.len() <= MOST_NAMED {
        by_other_name(catalog, subject, name, &plausible, &mut possible).await?
    } else {
        None
    };
    let refusal = if says_nothing(name) {
        Refusal::SaysNothing
    } else if possible.is_empty() {
        Refusal::NothingFound
    } else if possible.iter().any(|one| cut_short(name, &one.title)) {
        Refusal::CutShort
    } else {
        Refusal::NothingFits
    };
    Ok(Choice {
        outcome: outcome.unwrap_or(Err(refusal)),
        possible,
    })
}

type Outcome = std::result::Result<(u64, How), Refusal>;

/// Whether one of these titles has the name in another country.
async fn by_other_name(
    catalog: &dyn Catalog,
    subject: Subject,
    name: &str,
    plausible: &[RankedTitle<'_>],
    possible: &mut [Possible],
) -> Result<Option<Outcome>> {
    let mut names: HashMap<u64, Vec<String>> = HashMap::new();
    for entry in plausible {
        let id = entry.title.tmdb_id;
        let about = catalog.about(subject, id).await.map_err(|error| {
            MediaError::Internal(format!(
                "TMDB alternative title lookup failed: {error}"
            ))
        })?;
        names.insert(id, about.other_names);
    }
    let names_of =
        |title: &Title| names.get(&title.tmdb_id).cloned().unwrap_or_default();
    let selected = select_other_name(name, plausible, names_of);
    let Some(selected) = selected.transpose() else {
        return Ok(None);
    };
    for one in possible {
        let about = About {
            title: one.title.clone(),
            other_names: names_of(&one.title),
            ..About::default()
        };
        one.name = one.name.or(title_fit(Some(name), &about));
    }
    Ok(Some(match selected {
        Ok(title) => Ok((title.tmdb_id, How::OtherTitle)),
        Err(_) => Err(Refusal::Tie),
    }))
}

fn how_by(year: Fit) -> How {
    match year {
        Fit::Same => How::TitleAndYear,
        Fit::Unknown => How::TitleOnly,
        Fit::Close | Fit::Different => How::TitleAndNearYear,
    }
}

fn possible(ranked: &[RankedTitle<'_>]) -> Vec<Possible> {
    ranked
        .iter()
        .take(MOST_CANDIDATES)
        .map(|entry| Possible {
            title: entry.title.clone(),
            name: entry.title_fit(),
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::{super::evidence::Told, *};
    use crate::domain::scan::actors::provider::evidence::{Name, Source};

    /// A few titles that are easily taken for each other.
    #[derive(Default)]
    pub(crate) struct Shelf(Vec<(Subject, About)>);

    impl Shelf {
        pub fn prepared() -> Self {
            use Subject::*;
            let mut shelf = Self::default();
            for (
                subject,
                id,
                name,
                original,
                year,
                minutes,
                language,
                others,
            ) in [
                (Film, 14784, "The Fall", "", 2006, 117, "en", ""),
                (Film, 621191, "The Fall", "", 2019, 7, "en", ""),
                (Film, 841, "Dune", "", 1984, 137, "en", ""),
                (Film, 438631, "Dune", "", 2021, 155, "en", "Dune: Part One"),
                (
                    Film,
                    144,
                    "Wings of Desire",
                    "Der Himmel über Berlin",
                    1987,
                    128,
                    "de",
                    "",
                ),
                (
                    Film,
                    77338,
                    "The Intouchables",
                    "Intouchables",
                    2011,
                    113,
                    "fr",
                    "Ziemlich beste Freunde",
                ),
                (Film, 1366, "Rocky", "", 1976, 120, "en", ""),
                (Film, 1367, "Rocky II", "", 1979, 119, "en", ""),
                (Series, 2316, "The Office", "", 2005, 22, "en", ""),
                (Series, 2996, "The Office", "", 2001, 30, "en", ""),
                (
                    Series,
                    71446,
                    "Money Heist",
                    "La casa de papel",
                    2017,
                    50,
                    "es",
                    "Haus des Geldes",
                ),
            ] {
                let original =
                    if original.is_empty() { name } else { original };
                let title = Title {
                    tmdb_id: id,
                    name: name.into(),
                    original_name: original.into(),
                    year: Some(year),
                    language: Some(language.into()),
                    ..Title::default()
                };
                let about = About {
                    title,
                    other_names: vec![others.into()],
                    minutes: Some(minutes),
                    spoken: vec![language.into()],
                    ..About::default()
                };
                shelf.0.push((subject, about));
            }
            shelf
        }

        pub fn get(&self, tmdb_id: u64) -> &About {
            let mut all = self.0.iter().map(|(_, about)| about);
            all.find(|about| about.title.tmdb_id == tmdb_id).unwrap()
        }
    }

    #[async_trait]
    impl Catalog for Shelf {
        /// Finds everything that shares its first words with the name, as
        /// generously as the real one.
        async fn search(
            &self,
            subject: Subject,
            name: &str,
            year: Option<u16>,
            _region: Option<&str>,
        ) -> std::result::Result<Found, ProviderError> {
            let start = |name: &str| {
                let words = Name::new(name).plain;
                words.split(' ').take(2).collect::<Vec<_>>().join(" ")
            };
            let titles = self.0.iter().filter(|(kind, about)| {
                let title = &about.title;
                *kind == subject
                    && year.is_none_or(|year| title.year == Some(year))
                    && [&title.name, &title.original_name]
                        .into_iter()
                        .chain(&about.other_names)
                        .any(|other| start(other) == start(name))
            });
            let titles = titles.map(|(_, about)| about.title.clone());
            Ok(Found {
                titles: titles.collect(),
                more: false,
            })
        }

        async fn about(
            &self,
            _subject: Subject,
            tmdb_id: u64,
        ) -> std::result::Result<About, ProviderError> {
            Ok(self.get(tmdb_id).clone())
        }

        async fn number_of(
            &self,
            _subject: Subject,
            id: &ProviderId,
        ) -> std::result::Result<Option<u64>, ProviderError> {
            Ok((*id == ProviderId::Imdb("tt0460791".into())).then_some(14784))
        }
    }

    pub(crate) fn said(name: &str, year: Option<u16>) -> Said {
        let from = Source::Folder;
        Said {
            title: Some(Told {
                value: name.into(),
                from,
            }),
            year: year.map(|value| Told { value, from }),
            ..Said::default()
        }
    }

    #[tokio::test]
    async fn awkward_names_end_as_they_should() {
        use Subject::*;
        let shelf = Shelf::prepared();
        for (subject, name, year, expected) in [
            // Several titles with the same name, some of them remakes.
            (Film, "The Fall", None, Err(Refusal::Tie)),
            (Film, "The Fall", Some(2006), Ok((14784, How::TitleAndYear))),
            (Film, "Dune", None, Err(Refusal::Tie)),
            (Film, "Dune", Some(1984), Ok((841, How::TitleAndYear))),
            (Film, "Dune", Some(2021), Ok((438631, How::TitleAndYear))),
            (Series, "The Office", None, Err(Refusal::Tie)),
            (
                Series,
                "The Office",
                Some(2001),
                Ok((2996, How::TitleAndYear)),
            ),
            // Wrong years.
            (
                Film,
                "Dune",
                Some(2020),
                Ok((438631, How::TitleAndNearYear)),
            ),
            (Film, "Dune", Some(1999), Err(Refusal::NothingFits)),
            // Names from elsewhere, and other spellings.
            (
                Film,
                "Ziemlich beste Freunde",
                Some(2011),
                Ok((77338, How::OtherTitle)),
            ),
            (
                Series,
                "Haus des Geldes",
                Some(2017),
                Ok((71446, How::OtherTitle)),
            ),
            (
                Film,
                "Der Himmel ueber Berlin",
                Some(1987),
                Ok((144, How::TitleAndYear)),
            ),
            (Film, "Rocky", None, Ok((1366, How::TitleOnly))),
            // Names that nobody can know the title from.
            (Film, "Rocky II", Some(1976), Err(Refusal::NothingFits)),
            (Film, "Der Himmel ueber", Some(1987), Err(Refusal::CutShort)),
            (
                Film,
                "holiday export final",
                None,
                Err(Refusal::NothingFound),
            ),
            (Film, "Extras disc 3", None, Err(Refusal::SaysNothing)),
            (Series, "Season 1", None, Err(Refusal::NoTitle)),
        ] {
            let said = said(name, year);
            let choice = choose(&shelf, subject, &said, None, None).await;
            assert_eq!(choice.unwrap().outcome, expected, "{name} {year:?}");
        }
    }

    #[tokio::test]
    async fn a_number_counts_more_than_a_name_and_has_to_be_right() {
        let shelf = Shelf::prepared();
        let from = Source::Name;
        let numbers = |ids: &[ProviderId]| Said {
            ids: ids
                .iter()
                .map(|id| Told {
                    value: id.clone(),
                    from,
                })
                .collect(),
            ..said("Dune", Some(2021))
        };
        let fall = ProviderId::Imdb("tt0460791".into());
        for (ids, expected) in [
            (vec![fall.clone()], Ok((14784, How::Id))),
            (
                vec![fall.clone(), ProviderId::Tmdb(14784)],
                Ok((14784, How::Id)),
            ),
            (vec![fall, ProviderId::Tmdb(841)], Err(Refusal::IdsConflict)),
            (vec![ProviderId::Tvdb(1)], Err(Refusal::UnknownId)),
        ] {
            let said = numbers(&ids);
            // The film that the file has already does not matter then.
            let choice = choose(&shelf, Subject::Film, &said, Some(1366), None);
            assert_eq!(choice.await.unwrap().outcome, expected, "{ids:?}");
        }
        let said = said("Dune", Some(2021));
        let kept = choose(&shelf, Subject::Film, &said, Some(1366), None).await;
        assert_eq!(kept.unwrap().outcome, Ok((1366, How::Kept)));
    }

    #[tokio::test]
    async fn everything_that_was_found_can_be_chosen_from() {
        let shelf = Shelf::prepared();
        let said = said("The Fall", Some(2006));
        let choice = choose(&shelf, Subject::Film, &said, None, None).await;
        // The search with the year found no other.
        assert_eq!(choice.unwrap().possible.len(), 1);
        let said = super::tests::said("The Fall", None);
        let choice = choose(&shelf, Subject::Film, &said, None, None).await;
        let possible = choice.unwrap().possible;
        let fits: Vec<_> = possible.iter().map(|one| one.name).collect();
        assert_eq!(fits, [Fit::Same; 2]);
    }
}
