//! Which of the titles that a search found is the one, if any of them is.

use std::cmp::Ordering;
use std::collections::HashSet;

use super::evidence::{Fit, Name, Title};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct TitleMatch {
    pub exact_normalized: bool,
    contains_normalized: bool,
    /// The same but for small words, accents or spaces.
    same_words: bool,
    overlap_bp: u16,
    jaccard_bp: u16,
    intersection_tokens: u16,
}

impl TitleMatch {
    pub fn is_acceptable(self) -> bool {
        self.exact_normalized || self.same_words
    }

    fn cmp_best(self, other: Self) -> Ordering {
        self.exact_normalized
            .cmp(&other.exact_normalized)
            .then_with(|| self.same_words.cmp(&other.same_words))
            .then_with(|| self.overlap_bp.cmp(&other.overlap_bp))
            .then_with(|| self.jaccard_bp.cmp(&other.jaccard_bp))
            .then_with(|| {
                self.contains_normalized.cmp(&other.contains_normalized)
            })
            .then_with(|| {
                self.intersection_tokens.cmp(&other.intersection_tokens)
            })
    }
}

/// How the years compare, if a year was said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum YearRank {
    NotApplicable,
    Diff(u16),
    Unknown,
}

impl YearRank {
    fn new(said: Option<u16>, title: Option<u16>) -> Self {
        match (said, title) {
            (None, _) => Self::NotApplicable,
            (Some(_), None) => Self::Unknown,
            (Some(said), Some(title)) => Self::Diff(said.abs_diff(title)),
        }
    }

    fn cmp_best(self, other: Self) -> Ordering {
        use YearRank::*;
        match (self, other) {
            (NotApplicable, _) | (_, NotApplicable) => Ordering::Equal,
            (Diff(a), Diff(b)) => b.cmp(&a), // lower diff is better
            (Diff(_), Unknown) => Ordering::Greater,
            (Unknown, Diff(_)) => Ordering::Less,
            (Unknown, Unknown) => Ordering::Equal,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct RankedTitle<'a> {
    pub title: &'a Title,
    pub names: TitleMatch,
    pub year: YearRank,
}

impl RankedTitle<'_> {
    pub fn is_acceptable(&self) -> bool {
        self.names.is_acceptable()
            && match self.year {
                YearRank::NotApplicable => self.names.exact_normalized,
                YearRank::Diff(diff) => diff <= 1,
                YearRank::Unknown => false,
            }
    }

    pub fn title_fit(&self) -> Fit {
        if self.names.is_acceptable() {
            Fit::Same
        } else {
            Fit::Different
        }
    }

    fn cmp_best(&self, other: &Self) -> Ordering {
        self.names
            .cmp_best(other.names)
            .then_with(|| self.year.cmp_best(other.year))
            .then_with(|| self.title.votes.cmp(&other.title.votes))
            .then_with(|| {
                self.title.popularity.total_cmp(&other.title.popularity)
            })
    }
}

#[derive(Debug)]
pub(super) struct AmbiguousMatch;

/// Select only when the leading candidate has stronger identity evidence.
/// Votes, popularity and artwork cannot resolve an identity tie.
pub(super) fn select_match<'a>(
    ranked: &[RankedTitle<'a>],
) -> Result<Option<&'a Title>, AmbiguousMatch> {
    let mut acceptable = ranked.iter().filter(|entry| entry.is_acceptable());
    let Some(best) = acceptable.next() else {
        return Ok(None);
    };
    if acceptable.next().is_some_and(|next| {
        next.names.exact_normalized == best.names.exact_normalized
            && next.year == best.year
    }) {
        return Err(AmbiguousMatch);
    }
    Ok(Some(best.title))
}

fn title_match(query: &Name, candidate: &Name) -> TitleMatch {
    let (said, name) = (&query.plain, &candidate.plain);
    let exact_normalized = !said.is_empty() && said == name;
    let contains_normalized =
        name.contains(said.as_str()) || said.contains(name.as_str());

    let query_set: HashSet<&str> =
        query.words.iter().map(String::as_str).collect();
    let candidate_set: HashSet<&str> =
        candidate.words.iter().map(String::as_str).collect();
    let intersection = query_set.intersection(&candidate_set).count();
    let union = query_set.union(&candidate_set).count();

    TitleMatch {
        exact_normalized,
        contains_normalized,
        same_words: query.sounds_like(candidate),
        overlap_bp: (intersection * 1000 / query_set.len().max(1)) as u16,
        jaccard_bp: (intersection * 1000 / union.max(1)) as u16,
        intersection_tokens: intersection as u16,
    }
}

fn best_title_match<'a>(
    query: &Name,
    names: impl IntoIterator<Item = &'a String>,
) -> TitleMatch {
    names
        .into_iter()
        .map(|name| title_match(query, &Name::new(name)))
        .fold(TitleMatch::default(), |best, current| {
            if current.cmp_best(best) == Ordering::Greater {
                current
            } else {
                best
            }
        })
}

/// The titles from the one that fits best to the one that fits least.
pub(super) fn rank_titles<'a>(
    said: &str,
    year: Option<u16>,
    titles: impl IntoIterator<Item = &'a Title>,
) -> Vec<RankedTitle<'a>> {
    let query = Name::new(said);
    let mut ranked: Vec<_> = titles
        .into_iter()
        .map(|title| RankedTitle {
            title,
            names: best_title_match(
                &query,
                [&title.name, &title.original_name],
            ),
            year: YearRank::new(year, title.year),
        })
        .collect();
    ranked.sort_by(|a, b| b.cmp_best(a));
    ranked
}

/// The one title that is called exactly this somewhere else, if there is one.
/// `other_names` has those of each of the ranked titles.
pub(super) fn select_other_name<'a>(
    said: &str,
    ranked: &[RankedTitle<'a>],
    other_names: impl Fn(&Title) -> Vec<String>,
) -> Result<Option<&'a Title>, AmbiguousMatch> {
    let query = Name::new(said);
    let mut confirmed: Vec<_> = ranked
        .iter()
        .filter_map(|entry| {
            let names = best_title_match(&query, &other_names(entry.title));
            names.exact_normalized.then(|| RankedTitle {
                names,
                ..entry.clone()
            })
        })
        .collect();
    confirmed.sort_by(|a, b| b.cmp_best(a));
    select_match(&confirmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(id: u64, name: &str, year: Option<u16>, votes: u64) -> Title {
        Title {
            tmdb_id: id,
            name: name.into(),
            original_name: name.into(),
            year,
            votes,
            popularity: votes as f64,
            ..Title::default()
        }
    }

    fn chosen(
        said: &str,
        year: Option<u16>,
        titles: &[Title],
    ) -> Result<Option<u64>, AmbiguousMatch> {
        let ranked = rank_titles(said, year, titles);
        Ok(select_match(&ranked)?.map(|title| title.tmdb_id))
    }

    #[test]
    fn the_year_decides_between_equal_titles_and_votes_do_not() {
        let titles = [
            title(1, "Alien", Some(1979), 10),
            title(2, "Alien", Some(2003), 100_000),
        ];
        assert_eq!(chosen("Alien", Some(1979), &titles).unwrap(), Some(1));
        assert!(chosen("Alien", None, &titles).is_err());
        assert_eq!(chosen("Archer", None, &titles).unwrap(), None);
    }

    #[test]
    fn a_longer_title_does_not_replace_the_exact_one() {
        let titles = [
            title(2, "Dune Messiah", Some(2021), 100_000),
            title(1, "Dune", Some(2021), 10),
        ];
        assert_eq!(chosen("Dune", Some(2021), &titles).unwrap(), Some(1));
    }

    #[test]
    fn neither_a_sequel_nor_a_remake_stands_in() {
        let titles = [
            title(1, "Rocky", Some(2006), 100_000),
            title(2, "Rocky II", Some(1977), 100_000),
            title(3, "Rocky 4", Some(1977), 100_000),
        ];
        for said in ["Rocky", "Rocky 3"] {
            assert_eq!(chosen(said, Some(1977), &titles).unwrap(), None);
        }
    }

    #[test]
    fn punctuation_and_accents_are_no_difference() {
        let titles = [
            title(11, "IT Welcome to Derry - Behind the Scenes", Some(2025), 9),
            title(10, "IT: Welcome to Derry", Some(2025), 2),
            title(12, "Der Himmel über Berlin", Some(1987), 5),
            title(13, "Amélie", Some(2001), 5),
            title(14, "Ocean's Eleven", Some(2001), 5),
            title(15, "WALL·E", Some(2008), 5),
            title(16, "The Queen's Gambit", Some(2020), 5),
        ];
        let said = "IT Welcome to Derry";
        assert_eq!(chosen(said, Some(2025), &titles).unwrap(), Some(10));
        for said in ["Der Himmel ueber Berlin", "Der Himmel uber Berlin"] {
            assert_eq!(chosen(said, Some(1987), &titles).unwrap(), Some(12));
        }
        assert_eq!(chosen("Amelie", Some(2001), &titles).unwrap(), Some(13));
        // Downloads have no apostrophes in their names.
        for (said, year, id) in [
            ("Oceans Eleven", 2001, 14),
            ("Walle", 2008, 15),
            ("Queens Gambit", 2020, 16),
        ] {
            let found = chosen(said, Some(year), &titles).unwrap();
            assert_eq!(found, Some(id), "{said}");
        }
        // Without the year, only the exact title is good enough.
        assert_eq!(chosen("Amelie", None, &titles).unwrap(), None);
    }

    #[test]
    fn another_name_has_to_be_exact_and_its_year_right() {
        let titles = [
            title(11, "Star Wars", Some(1977), 1),
            title(12, "A Remake", Some(2005), 200),
        ];
        let name = "Star Wars: Episode IV - A New Hope";
        let choose = |said: &str, year| {
            let ranked = rank_titles(said, year, &titles);
            assert!(select_match(&ranked).unwrap().is_none());
            select_other_name(said, &ranked, |_| vec![name.into()])
                .map(|title| title.map(|title| title.tmdb_id))
        };
        let said = "Star Wars, Episode IV - A New Hope";
        assert_eq!(choose(said, Some(1977)).unwrap(), Some(11));
        assert_eq!(choose(said, Some(1985)).unwrap(), None);
        assert_eq!(choose("A New Hope", Some(1977)).unwrap(), None);
        assert!(choose(said, None).is_err());
    }
}
