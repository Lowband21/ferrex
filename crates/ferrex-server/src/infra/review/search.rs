//! Finds the title that somebody has in mind for a file.

use ferrex_core::{
    domain::scan::actors::provider::{
        choice::Catalog,
        decision::Candidate,
        evidence::{Household, ProviderId, Said, Subject},
    },
    infra::media::providers::ProviderError,
};
use futures::future::join_all;

/// More would not be read.
const MOST: usize = 12;

/// What somebody typed, as one of the things that it can mean.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Wanted {
    Number(ProviderId),
    Words(String, Option<u16>),
}

/// Titles that fit a name, a name with a year, or a link or a number of TMDB,
/// IMDb or TVDB. Each is compared with what the file says, and comes with what
/// happens in it.
pub async fn titles(
    catalog: &dyn Catalog,
    subject: Subject,
    text: &str,
    said: &Said,
    household: &Household,
) -> Result<Vec<(Candidate, Option<String>)>, ProviderError> {
    let mut numbers: Vec<u64> = Vec::new();
    let mut has_words = false;
    for wanted in read(subject, text) {
        let found: Vec<u64> = match wanted {
            Wanted::Number(id) => catalog
                .number_of(subject, &id)
                .await
                .or_else(nothing)?
                .into_iter()
                .collect(),
            // Less precise words only help if the others found nothing.
            Wanted::Words(..) if has_words => continue,
            Wanted::Words(name, year) => {
                let found = catalog.search(subject, &name, year, None).await?;
                has_words = !found.titles.is_empty();
                found.titles.into_iter().map(|one| one.tmdb_id).collect()
            }
        };
        for number in found {
            if !numbers.contains(&number) {
                numbers.push(number);
            }
        }
    }
    numbers.truncate(MOST);
    let asked = numbers.iter().map(|id| catalog.told(subject, *id));
    let mut titles = Vec::new();
    let mut trouble = None;
    for about in join_all(asked).await {
        match about {
            Ok((about, story)) => {
                titles.push((Candidate::new(&about, said, household), story));
            }
            Err(ProviderError::NotFound) => {}
            Err(error) => trouble = Some(error),
        }
    }
    match trouble {
        Some(error) if titles.is_empty() => Err(error),
        _ => Ok(titles),
    }
}

/// A number that does not exist finds nothing.
fn nothing(error: ProviderError) -> Result<Option<u64>, ProviderError> {
    match error {
        ProviderError::NotFound => Ok(None),
        error => Err(error),
    }
}

/// What a text can mean, the most precise first.
fn read(subject: Subject, text: &str) -> Vec<Wanted> {
    let text = text.trim();
    let lower = text.to_lowercase();
    if let Some((_, path)) = lower.split_once("themoviedb.org/") {
        // A link to a film does not name a series.
        let kind = match subject {
            Subject::Film => "movie/",
            Subject::Series => "tv/",
        };
        let id = path.split_once(kind).and_then(|(_, rest)| digits(rest));
        let id = id.map(|id| Wanted::Number(ProviderId::Tmdb(id)));
        return id.into_iter().collect();
    }
    let imdb = lower.match_indices("tt").find_map(|(at, _)| {
        let id = digits(&lower[at + 2..]).filter(|id| *id > 9_999)?;
        (at == 0 || lower.contains("imdb")).then_some(id)
    });
    if let Some(id) = imdb {
        let id = ProviderId::Imdb(format!("tt{id:07}"));
        return vec![Wanted::Number(id)];
    }
    let numbers: [(&str, fn(u64) -> ProviderId); 2] =
        [("tmdb", ProviderId::Tmdb), ("tvdb", ProviderId::Tvdb)];
    for (name, id) in numbers {
        let rest = lower.strip_prefix(name);
        let rest = rest.map(|rest| rest.trim_start_matches("id"));
        let number =
            rest.map(|rest| rest.trim_start_matches([' ', '-', ':', '=', '#']));
        if let Some(number) = number.and_then(|text| text.parse().ok()) {
            return vec![Wanted::Number(id(number))];
        }
    }
    let all = Wanted::Words(text.to_owned(), None);
    if text.is_empty() {
        return Vec::new();
    }
    // Some films are called by a number.
    if text.bytes().all(|one| one.is_ascii_digit()) {
        let id = digits(text).map(|id| Wanted::Number(ProviderId::Tmdb(id)));
        return [Some(all), id].into_iter().flatten().collect();
    }
    let parts = text.rsplit_once(' ').and_then(|(name, last)| {
        let year = last.trim_matches(['(', ')', '[', ']']);
        let year = (year.len() == 4).then(|| year.parse::<u16>().ok())??;
        let name = name.trim_end_matches([' ', ',', '-']);
        (1870..=2100)
            .contains(&year)
            .then(|| Wanted::Words(name.to_owned(), Some(year)))
    });
    // `Blade Runner 2049` has no year at all.
    [parts, Some(all)].into_iter().flatten().collect()
}

/// The number that a text begins with.
fn digits(text: &str) -> Option<u64> {
    let end = text
        .find(|one: char| !one.is_ascii_digit())
        .unwrap_or(text.len());
    text[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Wanted::*;

    #[test]
    fn a_text_can_be_a_link_a_number_or_a_name() {
        let words = |name: &str, year| Words(name.into(), year);
        let tmdb = |id| Number(ProviderId::Tmdb(id));
        for (text, wanted) in [
            (
                "https://www.themoviedb.org/movie/14784-the-fall?language=de",
                vec![tmdb(14784)],
            ),
            // That is a series.
            ("https://www.themoviedb.org/tv/2996-the-office", vec![]),
            (
                "https://www.imdb.com/title/tt0460791/",
                vec![Number(ProviderId::Imdb("tt0460791".into()))],
            ),
            (
                "tt0460791",
                vec![Number(ProviderId::Imdb("tt0460791".into()))],
            ),
            ("TMDB 14784", vec![tmdb(14784)]),
            ("tmdbid=14784", vec![tmdb(14784)]),
            ("tvdb-73244", vec![Number(ProviderId::Tvdb(73244))]),
            ("1917", vec![words("1917", None), tmdb(1917)]),
            (
                "The Fall 2006",
                vec![
                    words("The Fall", Some(2006)),
                    words("The Fall 2006", None),
                ],
            ),
            (
                " The Fall (2006) ",
                vec![
                    words("The Fall", Some(2006)),
                    words("The Fall (2006)", None),
                ],
            ),
            ("Attack the Block", vec![words("Attack the Block", None)]),
            ("Ocean's 11", vec![words("Ocean's 11", None)]),
            ("", vec![]),
        ] {
            assert_eq!(read(Subject::Film, text), wanted, "{text}");
        }
        assert_eq!(
            read(Subject::Series, "themoviedb.org/tv/2996-the-office"),
            [tmdb(2996)]
        );
    }
}
