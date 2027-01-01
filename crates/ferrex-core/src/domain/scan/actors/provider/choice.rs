//! Finds the title that a film file or the folder of a series stands for, and
//! rather none than a guess.

use std::{collections::HashMap, path::Path};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tracing::debug;

use super::{
    evidence::{
        About, Fit, LookedUp, ProviderId, Reading, Said, Source, Subject,
        Title, cut_short, says_nothing, title_fit, year_fit,
    },
    tmdb_match::{
        RankedTitle, YearRank, rank_titles, select_match, select_other_name,
    },
};
use crate::{
    domain::{
        media::tv_parser::TvParser,
        scan::{orchestration::series::clean_series_title, trailers::as_film},
    },
    error::{MediaError, Result},
    infra::media::providers::ProviderError,
};

mod verified;
pub(super) use verified::anime_title;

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

    /// The same with what happens in it, for people who compare titles.
    async fn told(
        &self,
        subject: Subject,
        tmdb_id: u64,
    ) -> std::result::Result<(About, Option<String>), ProviderError> {
        Ok((self.about(subject, tmdb_id).await?, None))
    }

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
    /// By a number from the program that put it there, in the name or in a
    /// file beside it.
    Id,
    /// A published local title without a remote provider identity.
    Local,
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
    /// The file and its folder have the names of different titles.
    NamesDiffer,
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
            Refusal::Tie | Refusal::NamesDiffer => {
                Self::Conflict("media_match_ambiguous".into())
            }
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
    /// The one that was chosen first, then the likeliest.
    pub possible: Vec<Possible>,
    /// The titles that its numbers lead to.
    pub looked_up: LookedUp,
    /// The name that this comes from, as it was read.
    pub reading: Option<Reading>,
}

impl Choice {
    pub fn known(tmdb_id: u64, how: How) -> Self {
        Self::of(Ok((tmdb_id, how)), Vec::new())
    }

    pub(super) fn refused(refusal: Refusal) -> Self {
        Self::of(Err(refusal), Vec::new())
    }

    fn of(outcome: Outcome, mut possible: Vec<Possible>) -> Self {
        let chosen = outcome.ok().map(|(tmdb_id, _)| tmdb_id);
        let is_it = |one: &Possible| Some(one.title.tmdb_id) == chosen;
        if let Some(at) = possible.iter().position(is_it) {
            possible[..=at].rotate_right(1);
        }
        possible.truncate(MOST_CANDIDATES);
        Self {
            outcome,
            possible,
            looked_up: Vec::new(),
            reading: None,
        }
    }

    pub fn how(&self) -> How {
        match self.outcome {
            Ok((_, how)) => how,
            Err(Refusal::Tie | Refusal::NamesDiffer) => How::Tie,
            Err(_) => How::None,
        }
    }

    /// The titles that its name leads to: the one that was found, or all that
    /// fit equally well.
    fn meant(&self) -> Vec<Possible> {
        let meant = self.possible.iter().filter(|one| match self.outcome {
            Ok((tmdb_id, _)) => one.title.tmdb_id == tmdb_id,
            Err(refusal) => refusal == Refusal::Tie,
        });
        meant.cloned().collect()
    }

    /// Whether the folder has led to a film from the year that the file says
    /// too. Then the file probably has its name in another language.
    fn makes_up_for(&self, file: &[Reading]) -> bool {
        let from = self.reading.as_ref().map(|name| name.from);
        let said = file.first().and_then(|name| name.year);
        let is_from_then = |one: &Possible| {
            let year = year_fit(said, one.title.year);
            matches!(year, Fit::Same | Fit::Close)
        };
        from == Some(Source::Folder) && self.meant().iter().any(is_from_then)
    }

    /// Whether a title has this very name, only from another year.
    fn is_called_so(&self) -> bool {
        let fits = |one: &Possible| matches!(one.name, Fit::Same | Fit::Close);
        self.possible.iter().any(fits)
    }

    /// Whether a part of its name leaves out words that belong to a title.
    fn has_more_than(&self, part: &Reading) -> bool {
        let is_of_title = self.outcome == Err(Refusal::CutShort);
        (is_of_title || self.is_called_so())
            && self.reading.as_ref().is_some_and(|whole| {
                part.is_part_of(whole) && !whole.is_part_of(part)
            })
    }

    /// The better one of two that led nowhere. What was found at all helps
    /// people to choose, and a title with this very name helps most.
    fn or(self, other: Self) -> Self {
        let helps = |one: &Self| (one.is_called_so(), !one.possible.is_empty());
        if helps(&other) > helps(&self) {
            other
        } else {
            self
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
    let mut looked_up = LookedUp::new();
    let settled = by_number(catalog, subject, said, &mut looked_up).await?;
    let choice = match (settled, kept) {
        (Some(choice), _) => choice,
        (None, Some(tmdb_id)) => Choice::known(tmdb_id, How::Kept),
        (None, None) => by_name(catalog, subject, said, region).await?,
    };
    Ok(Choice {
        looked_up,
        ..choice
    })
}

/// The title that another system means by a name, and by the numbers that it
/// has for it. Such numbers are often those of another film. So one counts only
/// if the name and the year fit what it leads to, and otherwise the name has to
/// do.
pub(super) async fn claimed(
    catalog: &dyn Catalog,
    subject: Subject,
    said: &Said,
    claims: &[ProviderId],
) -> Result<Choice> {
    for claim in claims {
        let found = look_up(catalog, subject, claim, false).await?;
        let Some(number) = found else { continue };
        let about = match catalog.about(subject, number).await {
            Ok(about) => about,
            Err(ProviderError::NotFound) => continue,
            Err(error) => {
                return Err(MediaError::Internal(format!(
                    "TMDB lookup of a claimed title failed: {error}"
                )));
            }
        };
        let fits = |name: &Reading| {
            let title = title_fit(Some(&name.title), &about);
            matches!(title, Fit::Same | Fit::Close)
                && year_fit(name.year, about.title.year) != Fit::Different
        };
        if said.readings().iter().any(fits) {
            return Ok(Choice::known(number, How::Id));
        }
    }
    by_name(catalog, subject, said, None).await
}

/// The film that a trailer is about, as its name says. A file with such a name
/// has no title of its own, wherever it is.
pub async fn film_of_trailer(
    catalog: &dyn Catalog,
    trailer: &Path,
) -> Result<Option<About>> {
    let Some(film) = as_film(trailer) else {
        return Ok(None);
    };
    let said = Said::of_film_name(&film, false)?;
    let choice = choose(catalog, Subject::Film, &said, None, None).await?;
    let Ok((tmdb_id, _)) = choice.outcome else {
        return Ok(None);
    };
    match catalog.about(Subject::Film, tmdb_id).await {
        Ok(film) => Ok(Some(film)),
        Err(ProviderError::NotFound) => Ok(None),
        Err(error) => Err(MediaError::Internal(format!(
            "TMDB lookup of a trailer's film failed: {error}"
        ))),
    }
}

/// What the numbers settle. Notes in `looked_up` where each of them leads to.
async fn by_number(
    catalog: &dyn Catalog,
    subject: Subject,
    said: &Said,
    looked_up: &mut LookedUp,
) -> Result<Option<Choice>> {
    let [hinted, written] = said.numbers();
    // All numbers that a program gives are of the title that somebody chose in
    // it, so the first one that leads anywhere is enough. Nobody can correct
    // them here, so those that lead nowhere do not refuse the file.
    let mut hint = None;
    for id in hinted {
        if hint.is_none() {
            hint = look_up(catalog, subject, id, false).await?;
        }
        looked_up.push((id.clone(), hint));
    }
    let mut titles = Vec::new();
    for id in written {
        let known = looked_up.iter().find(|(known, _)| known == id);
        let title = match (known.map(|(_, title)| *title), id) {
            (Some(title), _) => title,
            // Whoever stores the title finds out if there is none.
            (None, ProviderId::Tmdb(number))
                if hint.is_none_or(|title| title == *number) =>
            {
                Some(*number)
            }
            (None, _) => {
                let is_needed = hint.is_none();
                let title = look_up(catalog, subject, id, is_needed).await?;
                looked_up.push((id.clone(), title));
                title
            }
        };
        titles.push(title);
    }
    if let Some(title) = hint {
        return Ok(Some(Choice::known(title, How::Id)));
    }
    if titles.contains(&None) {
        return Ok(Some(Choice::refused(Refusal::UnknownId)));
    }
    if titles.windows(2).any(|pair| pair[0] != pair[1]) {
        return Ok(Some(Choice::refused(Refusal::IdsConflict)));
    }
    let title = titles.first().copied().flatten();
    Ok(title.map(|title| Choice::known(title, How::Id)))
}

/// Asks the catalog which title a number leads to. Only one that is needed has
/// to make sense.
async fn look_up(
    catalog: &dyn Catalog,
    subject: Subject,
    id: &ProviderId,
    is_needed: bool,
) -> Result<Option<u64>> {
    let found = match id {
        ProviderId::Tmdb(number) => {
            let about = catalog.about(subject, *number).await;
            about.map(|_| Some(*number))
        }
        id => catalog.number_of(subject, id).await,
    };
    match found {
        Ok(title) => Ok(title),
        Err(ProviderError::NotFound) => Ok(None),
        Err(ProviderError::ParseError(reason)) if is_needed => {
            Err(MediaError::Conflict(reason))
        }
        Err(ProviderError::ParseError(_)) => Ok(None),
        Err(error) => Err(MediaError::Internal(format!(
            "TMDB external ID lookup failed: {error}"
        ))),
    }
}

/// Looks for a title by the names of a file and of its folder. Parts of them
/// only count if the whole names lead nowhere.
async fn by_name(
    catalog: &dyn Catalog,
    subject: Subject,
    said: &Said,
    region: Option<&str>,
) -> Result<Choice> {
    let names = [said.readings(), said.also.clone()];
    let whole = by_names(catalog, subject, &names, region, None).await?;
    if whole.how() != How::None {
        return Ok(whole);
    }
    by_names(catalog, subject, &said.shorter, region, Some(&whole)).await
}

/// Looks for a title by two names. If they lead to different titles, people
/// have to tell.
async fn by_names(
    catalog: &dyn Catalog,
    subject: Subject,
    [names, also]: &[Vec<Reading>; 2],
    region: Option<&str>,
    whole: Option<&Choice>,
) -> Result<Choice> {
    let choice = by_one_name(catalog, subject, names, region, whole).await?;
    if choice.how() == How::Tie || choice.makes_up_for(also) {
        return Ok(choice);
    }
    let other = by_one_name(catalog, subject, also, region, whole).await?;
    let (mut mine, theirs) = (choice.meant(), other.meant());
    if theirs.is_empty() {
        return Ok(choice.or(other));
    }
    if mine.is_empty() {
        return Ok(other);
    }
    let is_meant = |one: &Possible| {
        let id = one.title.tmdb_id;
        theirs.iter().any(|other| other.title.tmdb_id == id)
    };
    if mine.iter().any(is_meant) {
        return Ok(choice);
    }
    mine.extend(theirs);
    Ok(Choice {
        reading: choice.reading,
        ..Choice::of(Err(Refusal::NamesDiffer), mine)
    })
}

/// Looks for a title by one name. If that leads nowhere, the name is read in
/// another way. `whole` is what the whole names have led to, if these are only
/// parts of them.
async fn by_one_name(
    catalog: &dyn Catalog,
    subject: Subject,
    readings: &[Reading],
    region: Option<&str>,
    whole: Option<&Choice>,
) -> Result<Choice> {
    let nothing = || Choice::refused(Refusal::NoTitle);
    let mut refused = whole.cloned().unwrap_or_else(nothing);
    for reading in readings {
        let Reading { title, year, .. } = reading;
        let is_too_short = whole.is_some() && refused.has_more_than(reading);
        if is_too_short || is_no_title(subject, title) {
            continue;
        }
        let choice = look_for(catalog, subject, title, *year, region).await?;
        let choice = Choice {
            reading: Some(reading.clone()),
            ..choice
        };
        if !choice.meant().is_empty() {
            return Ok(choice);
        }
        refused = if refused.reading.is_none() {
            choice
        } else {
            refused.or(choice)
        };
    }
    Ok(refused)
}

/// Folders of a series can be named after a part of it.
pub(super) fn is_no_title(subject: Subject, name: &str) -> bool {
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
            return Ok(Choice::of(outcome, possible(&ranked)));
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
        possible.sort_by_key(|one| !cut_short(name, &one.title));
        Refusal::CutShort
    } else {
        Refusal::NothingFits
    };
    Ok(Choice::of(outcome.unwrap_or(Err(refusal)), possible))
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
        .map(|entry| Possible {
            title: entry.title.clone(),
            name: entry.title_fit(),
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::{super::evidence::Told, *};
    use crate::domain::scan::actors::provider::evidence::Name;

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

        fn add(&mut self, tmdb_id: u64, name: &str, year: u16, other: &str) {
            let title = Title {
                tmdb_id,
                name: name.into(),
                original_name: name.into(),
                year: Some(year),
                ..Title::default()
            };
            let about = About {
                title,
                other_names: vec![other.into()],
                ..About::default()
            };
            self.0.push((Subject::Film, about));
        }

        pub fn get(&self, tmdb_id: u64) -> &About {
            self.find(tmdb_id).unwrap()
        }

        fn find(&self, tmdb_id: u64) -> Option<&About> {
            let mut all = self.0.iter().map(|(_, about)| about);
            all.find(|about| about.title.tmdb_id == tmdb_id)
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
            self.find(tmdb_id).cloned().ok_or(ProviderError::NotFound)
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
    async fn the_likeliest_title_comes_first_among_many() {
        let mut shelf = Shelf::default();
        shelf.add(1, "Last Night Train", 1970, "Night Train Again");
        shelf.add(2, "Night Train Home", 1961, "");
        for year in 1950..1960 {
            shelf.add(year.into(), "Home", year, "");
        }
        shelf.add(3, "Our Planet", 2009, "Home");
        for (said, outcome, first) in [
            (said("Night Train", None), Err(Refusal::CutShort), 2),
            (said("Home", Some(2009)), Ok((3, How::OtherTitle)), 3),
        ] {
            let choice = choose(&shelf, Subject::Film, &said, None, None).await;
            let choice = choice.unwrap();
            assert_eq!(choice.outcome, outcome);
            assert_eq!(choice.possible[0].title.tmdb_id, first);
            assert!(choice.possible.len() <= MOST_CANDIDATES);
        }
    }

    #[tokio::test]
    async fn the_folder_and_the_file_have_to_mean_the_same_film() {
        let shelf = Shelf::prepared();
        for (path, expected, title) in [
            // The file does not say what it is.
            (
                "The.Fall.2006.1080p-GRP/grp-tf.mkv",
                Ok((14784, How::TitleAndYear)),
                "The Fall",
            ),
            // The folder does not, or it is wrong.
            (
                "Rocky.1976-2006.1080p/Rocky.II.1979.mkv",
                Ok((1367, How::TitleAndYear)),
                "Rocky II",
            ),
            (
                "Rocky (1990)/Rocky.1976.mkv",
                Ok((1366, How::TitleAndYear)),
                "Rocky",
            ),
            (
                "Rocky/Rocky part 1.mkv",
                Ok((1366, How::TitleOnly)),
                "Rocky",
            ),
            // They call it differently.
            (
                "Ziemlich.beste.Freunde.2011.1080p-GRP/intouchables.mkv",
                Ok((77338, How::OtherTitle)),
                "Ziemlich beste Freunde",
            ),
            (
                "Rocky.1976.Remastered.1080p.mkv",
                Ok((1366, How::TitleAndYear)),
                "Rocky",
            ),
            // They mean different films.
            (
                "Dune (1984)/Dune.2021.mkv",
                Err(Refusal::NamesDiffer),
                "Dune",
            ),
            (
                "The.Fall.2006.1080p-GRP/rocky.mkv",
                Err(Refusal::NamesDiffer),
                "The Fall",
            ),
            // Some of a name is about the release. The rest of it only counts
            // if the whole names lead nowhere.
            (
                "01. Rocky German (1976)/film.mkv",
                Ok((1366, How::TitleAndYear)),
                "Rocky",
            ),
            (
                "Dune.1984.1080p-GRP/Rocky.German.mkv",
                Ok((841, How::TitleAndYear)),
                "Dune",
            ),
            (
                "Dune.German.1984.1080p/Rocky.German.1976.mkv",
                Err(Refusal::NamesDiffer),
                "Rocky",
            ),
            (
                "Rocky.II.Remastered.1990.1080p.mkv",
                Err(Refusal::NothingFits),
                "Rocky II",
            ),
            // Nothing is called like either of them.
            (
                "Some.Thing.2006.1080p-GRP/grp-st.mkv",
                Err(Refusal::NothingFound),
                "Some Thing",
            ),
        ] {
            let own_folder = path.contains('/');
            let path = Path::new(path);
            let said = Said::of_film_name(path, own_folder).unwrap();
            let film = Subject::Film;
            let choice = choose(&shelf, film, &said, None, None).await.unwrap();
            assert_eq!(choice.outcome, expected, "{path:?}");
            let reading = choice.reading.clone().unwrap();
            assert_eq!(reading.title, title, "{path:?}");
        }
    }

    #[tokio::test]
    async fn some_of_a_name_never_leads_to_another_film() {
        let films = [
            (1, "Rocky", 1976),
            // Some have the name of another one, and a word or a number more.
            (2, "Saw", 2004),
            (3, "Saw 3D", 2010),
            (4, "Hours", 2013),
            (5, "127 Hours", 2010),
            (6, "Quiet Water", 2010),
            (7, "Quiet Water Limited", 2007),
            (8, "2012", 2009),
        ];
        let mut shelf = Shelf::default();
        for (id, title, year) in films {
            shelf.add(id, title, year, "");
        }
        for (id, title, year) in films {
            let (dots, later) = (title.replace(' ', "."), year + 3);
            let names = [
                format!("01. {title} ({year})"),
                format!("{year} - {title}"),
                format!("www.Site.org - {title} ({year})"),
                format!("{dots}.German.DL.1080p.x264-GRP"),
                format!("{dots}.Directors.Cut.{year}.1080p"),
                format!("{dots}.3D.{year}.1080p"),
                format!("{title} Uncut"),
            ];
            let of_another_year = [
                format!("01. {title} ({later})"),
                format!("{title}_{later}").replace(' ', "_"),
                format!("{dots}.Remastered.{later}.1080p"),
            ];
            for name in names.iter().chain(&of_another_year) {
                let path = format!("{name}.mkv");
                let said = Said::of_film_name(Path::new(&path), false).unwrap();
                let choice = choose(&shelf, Subject::Film, &said, None, None);
                let found = choice.await.unwrap().outcome.map(|(id, _)| id);
                assert!(found.is_err() || found == Ok(id), "{name}: {found:?}");
                if title == "Rocky" {
                    assert_eq!(found.is_ok(), names.contains(name), "{name}");
                }
            }
        }
    }

    #[tokio::test]
    async fn people_choose_between_the_films_that_two_names_mean() {
        let shelf = Shelf::prepared();
        for (folder, file, refusal, expected) in [
            (
                ("Dune", Some(1984)),
                ("Dune", Some(2021)),
                Refusal::NamesDiffer,
                vec![841, 438631],
            ),
            // One name can also mean several films.
            (
                ("Rocky", Some(1976)),
                ("The Fall", None),
                Refusal::NamesDiffer,
                vec![1366, 14784, 621191],
            ),
            (
                ("The Fall", None),
                ("Rocky", Some(1976)),
                Refusal::Tie,
                vec![14784, 621191],
            ),
        ] {
            let mut said = said(folder.0, folder.1);
            said.also.push(Reading {
                title: file.0.into(),
                year: file.1,
                from: Source::Name,
            });
            let choice = choose(&shelf, Subject::Film, &said, None, None).await;
            let choice = choice.unwrap();
            assert_eq!(choice.outcome, Err(refusal), "{folder:?} {file:?}");
            assert_eq!(choice.how(), How::Tie);
            let possible = choice.possible.iter().map(|one| one.title.tmdb_id);
            let mut possible: Vec<_> = possible.collect();
            possible.sort_unstable();
            assert_eq!(possible, expected, "{folder:?} {file:?}");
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
    async fn the_program_that_brought_a_film_knows_it_best() {
        let shelf = Shelf::prepared();
        let fall = ProviderId::Imdb("tt0460791".into());
        for (hint, leads_to, expected) in [
            (ProviderId::Tmdb(438631), Some(438631), 438631),
            (fall, Some(14784), 14784),
            // TMDB does not know these, so the number in the name counts.
            (ProviderId::Tvdb(1), None, 841),
            (ProviderId::Tmdb(5), None, 841),
        ] {
            let (value, from) = (ProviderId::Tmdb(841), Source::Name);
            let mut said = Said {
                ids: vec![Told { value, from }],
                ..said("Dune", Some(1984))
            };
            said.add_hint(vec![hint.clone()]);
            let choice = choose(&shelf, Subject::Film, &said, Some(1366), None);
            let choice = choice.await.unwrap();
            assert_eq!(choice.outcome, Ok((expected, How::Id)), "{hint:?}");
            assert_eq!(choice.looked_up[0], (hint, leads_to));
        }
    }

    #[tokio::test]
    async fn the_name_of_a_trailer_leads_to_its_film() {
        let shelf = Shelf::prepared();
        for (name, expected) in [
            ("The.Fall.2019.Trailer.720p.mkv", Some(621191)),
            ("Dune Official Teaser 2 (1984).mkv", Some(841)),
            ("Rocky Trailer.mkv", Some(1366)),
            // It can be about either of the two.
            ("Dune Trailer.mkv", None),
            ("Official Trailer 2.mkv", None),
            // These are no trailers.
            ("Dune (2021).mkv", None),
            ("Dune (2021) Making Of.mkv", None),
        ] {
            let film = film_of_trailer(&shelf, Path::new(name)).await.unwrap();
            let film = film.map(|film| film.title.tmdb_id);
            assert_eq!(film, expected, "{name}");
        }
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
