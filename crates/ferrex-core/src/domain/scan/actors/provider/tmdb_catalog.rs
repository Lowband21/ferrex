//! TMDB as the catalog in which titles are looked for.

use async_trait::async_trait;
use serde::Deserialize;

use super::{
    choice::{Catalog, Found},
    evidence::{About, ProviderId, Subject, Title, year_of},
};
use crate::infra::media::providers::{ProviderError, TmdbApiProvider};

/// A film or a series with everything that `about` asks for beside it. Films
/// have a `title` where series have a `name`.
#[derive(Deserialize)]
struct Details {
    id: u64,
    overview: Option<String>,
    #[serde(alias = "name")]
    title: String,
    #[serde(default, alias = "original_name")]
    original_title: String,
    original_language: Option<String>,
    #[serde(alias = "first_air_date")]
    release_date: Option<String>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    #[serde(default)]
    vote_count: u64,
    #[serde(default)]
    popularity: f64,
    runtime: Option<u32>,
    #[serde(default)]
    episode_run_time: Vec<u32>,
    #[serde(default)]
    spoken_languages: Vec<Language>,
    #[serde(default)]
    created_by: Vec<Person>,
    #[serde(default)]
    genres: Vec<Person>,
    #[serde(default)]
    production_companies: Vec<Person>,
    #[serde(default)]
    credits: Credits,
    #[serde(default)]
    alternative_titles: OtherTitles,
    #[serde(default)]
    translations: Translations,
}

#[derive(Deserialize)]
struct Language {
    #[serde(default)]
    iso_639_1: String,
}

#[derive(Deserialize)]
struct Person {
    name: String,
    #[serde(default)]
    job: String,
}

#[derive(Default, Deserialize)]
struct Credits {
    #[serde(default)]
    cast: Vec<Person>,
    #[serde(default)]
    crew: Vec<Person>,
}

#[derive(Default, Deserialize)]
struct OtherTitles {
    #[serde(default, alias = "results")]
    titles: Vec<Named>,
}

#[derive(Default, Deserialize)]
struct Translations {
    #[serde(default)]
    translations: Vec<Translation>,
}

#[derive(Deserialize)]
struct Translation {
    data: Named,
}

#[derive(Deserialize)]
struct Named {
    #[serde(default, alias = "name")]
    title: Option<String>,
}

impl From<Details> for About {
    fn from(found: Details) -> Self {
        let directed = |person: &Person| person.job == "Director";
        let directors = found.credits.crew.into_iter().filter(directed);
        let alternative = found.alternative_titles.titles.into_iter();
        let translated = found
            .translations
            .translations
            .into_iter()
            .map(|one| one.data);
        // The middle one, as a first episode is often longer.
        let mut episodes = found.episode_run_time;
        episodes.sort_unstable();
        let episode = episodes.get(episodes.len() / 2).copied();
        Self {
            title: Title {
                tmdb_id: found.id,
                name: found.title,
                original_name: found.original_title,
                year: found.release_date.as_deref().and_then(year_of),
                language: found.original_language,
                poster_path: found.poster_path,
                backdrop_path: found.backdrop_path,
                votes: found.vote_count,
                popularity: found.popularity,
            },
            other_names: alternative
                .chain(translated)
                .filter_map(|one| one.title)
                .filter(|name| !name.trim().is_empty())
                .collect(),
            minutes: found.runtime.or(episode).filter(|long| *long > 0),
            spoken: found
                .spoken_languages
                .into_iter()
                .map(|language| language.iso_639_1)
                .collect(),
            by: directors
                .chain(found.created_by)
                .map(|person| person.name)
                .collect(),
            numbers: Vec::new(),
        }
    }
}

impl TmdbApiProvider {
    /// Return the overview with an explicit lookup without adding the plot
    /// to routine searches, decision candidates or provider comparisons.
    pub async fn review_title(
        &self,
        subject: Subject,
        tmdb_id: u64,
    ) -> Result<(About, Option<String>), ProviderError> {
        self.review_entry(subject, tmdb_id)
            .await
            .map(|(about, overview, _)| (about, overview))
    }

    /// Only an explicit attachment needs to persist the full release date.
    pub async fn review_entry(
        &self,
        subject: Subject,
        tmdb_id: u64,
    ) -> Result<(About, Option<String>, Option<chrono::NaiveDate>), ProviderError>
    {
        let (path, also) = match subject {
            Subject::Film => {
                ("movie", "alternative_titles,translations,credits")
            }
            Subject::Series => ("tv", "alternative_titles,translations"),
        };
        let mut found: Details =
            self.title_with(&format!("/{path}/{tmdb_id}"), also).await?;
        if found.id != tmdb_id {
            return Err(ProviderError::ParseError(
                "TMDB answered with another title".into(),
            ));
        }
        let overview = found.overview.take();
        let date = found.release_date.as_deref().and_then(|s| {
            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
        });
        Ok((found.into(), overview, date))
    }
}

#[async_trait]
impl Catalog for TmdbApiProvider {
    async fn search(
        &self,
        subject: Subject,
        name: &str,
        year: Option<u16>,
        region: Option<&str>,
    ) -> Result<Found, ProviderError> {
        Ok(match subject {
            Subject::Film => {
                let page = self.search_movies(name, year, None, region).await?;
                Found {
                    more: page.total_pages != 1
                        || page.page != 1
                        || page.total_results != page.results.len() as u64,
                    titles: page.results.into_iter().map(Title::from).collect(),
                }
            }
            Subject::Series => {
                let page = self.search_series(name, year, None, region).await?;
                Found {
                    more: page.total_pages != 1
                        || page.page != 1
                        || page.total_results != page.results.len() as u64,
                    titles: page.results.into_iter().map(Title::from).collect(),
                }
            }
        })
    }

    async fn about(
        &self,
        subject: Subject,
        tmdb_id: u64,
    ) -> Result<About, ProviderError> {
        Ok(self.review_title(subject, tmdb_id).await?.0)
    }

    async fn told(
        &self,
        subject: Subject,
        tmdb_id: u64,
    ) -> Result<(About, Option<String>), ProviderError> {
        self.review_title(subject, tmdb_id).await
    }

    async fn number_of(
        &self,
        subject: Subject,
        id: &ProviderId,
    ) -> Result<Option<u64>, ProviderError> {
        let is_series = subject == Subject::Series;
        match id {
            ProviderId::Tmdb(number) => Ok(Some(*number)),
            ProviderId::Imdb(id) => {
                self.find_external_id(id, "imdb_id", is_series).await
            }
            ProviderId::Tvdb(id) => {
                let id = id.to_string();
                self.find_external_id(&id, "tvdb_id", is_series).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn films_and_series_are_read_from_different_words() {
        let film = json!({
            "id": 14784, "title": "The Fall", "original_title": "The Fall",
            "original_language": "en", "release_date": "2006-09-09",
            "poster_path": "/fall.jpg", "vote_count": 1700, "popularity": 14.2,
            "runtime": 117, "spoken_languages": [{"iso_639_1": "en"}],
            "credits": {"crew": [
                {"name": "Somebody", "job": "Producer"},
                {"name": "Tarsem Singh", "job": "Director"}
            ]},
            "alternative_titles": {"titles": [{"title": "La caída"}]},
            "translations": {"translations": [
                {"data": {"title": "A bukás"}}, {"data": {"title": ""}}
            ]}
        });
        let film =
            About::from(serde_json::from_value::<Details>(film).unwrap());
        assert_eq!((film.title.year, film.minutes), (Some(2006), Some(117)));
        assert_eq!(film.by, ["Tarsem Singh"]);
        assert_eq!(film.other_names, ["La caída", "A bukás"]);

        let series = json!({
            "id": 71446, "name": "Money Heist",
            "original_name": "La casa de papel", "original_language": "es",
            "first_air_date": "", "poster_path": null, "vote_count": 9,
            "popularity": 1.0, "episode_run_time": [50, 47, 70],
            "spoken_languages": [], "created_by": [{"name": "Álex Pina"}],
            "alternative_titles": {"results": [{"title": "LCDP"}]},
            "translations": {"translations": [
                {"data": {"name": "Haus des Geldes"}}
            ]}
        });
        let series = serde_json::from_value::<Details>(series).unwrap();
        let series = About::from(series);
        assert_eq!(series.title.name, "Money Heist");
        assert_eq!((series.title.year, series.minutes), (None, Some(50)));
        assert_eq!(series.by, ["Álex Pina"]);
        assert_eq!(series.other_names, ["LCDP", "Haus des Geldes"]);
    }
}

impl TmdbApiProvider {
    /// Extended catalog data only for a reviewed or automatically verified
    /// movie or show. Do not request these credits during ordinary searches.
    pub async fn review_video(
        &self,
        subject: Subject,
        id: u64,
    ) -> Result<
        (
            About,
            Option<String>,
            crate::api::types::catalog::VideoDescription,
        ),
        ProviderError,
    > {
        use crate::api::types::catalog::{AnimeTags, VideoDescription};
        let kind = match subject {
            Subject::Film => "movie",
            Subject::Series => "tv",
        };
        let mut found: Details = self
            .title_with(
                &format!("/{kind}/{id}"),
                "alternative_titles,translations,credits",
            )
            .await?;
        if id == 0 || found.id != id {
            return Err(ProviderError::ParseError(
                "TMDB answered with another title".into(),
            ));
        }
        let mut room = 4096usize;
        fn collect<'a>(
            values: impl Iterator<Item = &'a str>,
            limit: usize,
            room: &mut usize,
        ) -> Vec<String> {
            let mut list = Vec::<String>::new();
            for value in values {
                let name = value.trim();
                if name.is_empty()
                    || name.len() > 192
                    || name.len() > *room
                    || name.chars().any(char::is_control)
                    || list.iter().any(|s| s.eq_ignore_ascii_case(name))
                {
                    continue;
                }
                *room -= name.len();
                list.push(name.to_string());
                if list.len() == limit {
                    break;
                }
            }
            list
        }
        let overview = found.overview.take();
        let mut data = VideoDescription {
            genres: collect(
                found.genres.iter().map(|p| p.name.as_str()),
                12,
                &mut room,
            ),
            studios: collect(
                found.production_companies.iter().map(|p| p.name.as_str()),
                12,
                &mut room,
            ),
            premiered: found
                .release_date
                .as_deref()
                .and_then(|s| s.parse().ok()),
            overview: if subject == Subject::Series {
                overview.as_deref().and_then(AnimeTags::synopsis_text)
            } else {
                None
            },
            ..Default::default()
        };
        if subject == Subject::Film {
            data.directors = collect(
                found
                    .credits
                    .crew
                    .iter()
                    .filter(|p| p.job == "Director")
                    .map(|p| p.name.as_str()),
                8,
                &mut room,
            );
            data.writers = collect(
                found
                    .credits
                    .crew
                    .iter()
                    .filter(|p| {
                        matches!(
                            p.job.as_str(),
                            "Screenplay" | "Writer" | "Story"
                        )
                    })
                    .map(|p| p.name.as_str()),
                12,
                &mut room,
            );
        }
        data.cast = collect(
            found.credits.cast.iter().map(|p| p.name.as_str()),
            24,
            &mut room,
        );
        let about = About::from(found);
        data.aliases = collect(
            about
                .other_names
                .iter()
                .filter(|s| {
                    **s != about.title.name && **s != about.title.original_name
                })
                .map(String::as_str),
            16,
            &mut room,
        );
        Ok((about, overview, data))
    }
}
