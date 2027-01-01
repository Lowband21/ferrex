//! What the servers send, and what Ferrex makes of it.

use crate::{
    error::SourceError,
    offer::{
        self, Account, Claims, Offer, OfferKind, Release, Section, SectionOf,
    },
    provider::Details,
};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;

/// A word, whatever it was sent as. Nothing and an empty word are the same.
fn text<'de, D: Deserializer<'de>>(
    from: D,
) -> Result<Option<String>, D::Error> {
    Ok(word(Value::deserialize(from)?))
}

fn word(value: Value) -> Option<String> {
    let word = match value {
        Value::String(word) => word.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!word.is_empty()).then_some(word)
}

/// A whole number that is not negative. `"12"`, `12` and `12.0` are the same.
fn whole<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
    Ok(number(Value::deserialize(from)?))
}

fn number(value: Value) -> Option<u64> {
    let word = word(value)?;
    if let Ok(number) = word.parse() {
        return Some(number);
    }
    let number: f64 = word.parse().ok()?;
    (0.0..9e15).contains(&number).then_some(number as u64)
}

/// `1`, `"1"`, `true` and `"true"`.
fn yes<'de, D: Deserializer<'de>>(from: D) -> Result<Option<bool>, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::Bool(yes) => Some(yes),
        other => word(other).map(|word| matches!(&*word, "1" | "true" | "yes")),
    })
}

/// Several words, or a single one.
fn texts<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::Array(all) => all.into_iter().filter_map(word).collect(),
        one => word(one).into_iter().collect(),
    })
}

/// An object. PHP sends an empty one as an empty list.
fn object<'de, D, T>(from: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn time(seconds: Option<u64>) -> Option<DateTime<Utc>> {
    let seconds = seconds.filter(|seconds| *seconds > 0)?;
    DateTime::from_timestamp(i64::try_from(seconds).ok()?, 0)
}

fn date(text: Option<&str>) -> Option<NaiveDate> {
    let text = text?.get(..10)?;
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

fn year(said: Option<u64>, released: Option<NaiveDate>) -> Option<u16> {
    let said = said.and_then(|year| u16::try_from(year).ok());
    let released = released.and_then(|date| u16::try_from(date.year()).ok());
    said.or(released)
        .filter(|year| (1870..=2200).contains(year))
}

fn claims(tmdb: [Option<u64>; 2], imdb: Option<String>) -> Claims {
    let one = |tmdb: &Option<u64>| tmdb.filter(|id| *id > 0);
    let imdb = imdb.filter(|id| offer::is_imdb(id));
    Claims {
        tmdb: tmdb.iter().find_map(one),
        imdb,
    }
}

fn sections(all: Vec<String>, one: Option<String>) -> Vec<String> {
    let mut all = if all.is_empty() {
        one.into_iter().collect()
    } else {
        all
    };
    // Stands for none.
    all.retain(|key| key != "0");
    all
}

fn container(word: Option<String>) -> Option<String> {
    word.and_then(offer::container)
}

/// The answer to a sign-in.
#[derive(Debug, Deserialize)]
pub(super) struct SignIn {
    user_info: User,
}

#[derive(Debug, Deserialize)]
struct User {
    #[serde(default, deserialize_with = "yes")]
    auth: Option<bool>,
    #[serde(default, deserialize_with = "text")]
    status: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    exp_date: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    active_cons: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    max_connections: Option<u64>,
}

impl SignIn {
    pub(super) fn account(self) -> Result<Account, SourceError> {
        let user = self.user_info;
        if user.auth == Some(false) {
            return Err(SourceError::SignIn);
        }
        let status = user.status.unwrap_or_default().to_ascii_lowercase();
        let over = ["expired", "banned", "disabled"].contains(&&*status);
        let ends = time(user.exp_date);
        if over || ends.is_some_and(|ends| ends <= Utc::now()) {
            return Err(SourceError::Ended);
        }
        let count = |number: Option<u64>| {
            number.and_then(|number| u32::try_from(number).ok())
        };
        Ok(Account {
            // 0 stands for no limit.
            streams: count(user.max_connections).filter(|limit| *limit > 0),
            in_use: count(user.active_cons),
            ends,
        })
    }
}

/// A section of the catalogue.
#[derive(Debug, Deserialize)]
pub(super) struct Category {
    #[serde(default, deserialize_with = "text")]
    category_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    category_name: Option<String>,
}

impl Category {
    pub(super) fn section(self, of: SectionOf) -> Option<Section> {
        let key = self.category_id?;
        let name = self.category_name.unwrap_or_else(|| key.clone());
        Some(Section { key, of, name })
    }
}

/// A film in a list.
#[derive(Debug, Deserialize)]
pub(super) struct Film {
    #[serde(default, deserialize_with = "text")]
    stream_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    name: Option<String>,
    #[serde(default, deserialize_with = "text")]
    category_id: Option<String>,
    #[serde(default, deserialize_with = "texts")]
    category_ids: Vec<String>,
    #[serde(default, deserialize_with = "text")]
    container_extension: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    added: Option<u64>,
    // Servers have the one, the other or both.
    #[serde(default, deserialize_with = "whole")]
    tmdb_id: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    tmdb: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    imdb_id: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    year: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    release_date: Option<String>,
    #[serde(default, deserialize_with = "yes")]
    is_adult: Option<bool>,
    #[serde(default, deserialize_with = "text")]
    stream_icon: Option<String>,
    #[serde(default, deserialize_with = "text")]
    cover: Option<String>,
}

impl Film {
    pub(super) fn offer(self) -> Option<Offer> {
        let released = date(self.release_date.as_deref());
        Some(Offer {
            key: self.stream_id?,
            kind: OfferKind::Film,
            name: self.name?,
            year: year(self.year, released),
            released,
            claims: claims([self.tmdb_id, self.tmdb], self.imdb_id),
            sections: sections(self.category_ids, self.category_id),
            release: Release {
                container: container(self.container_extension),
                ..Release::default()
            },
            adult: self.is_adult.unwrap_or(false),
            cover: self.stream_icon.or(self.cover),
            changed: time(self.added),
        })
    }
}

/// A series in a list.
#[derive(Debug, Deserialize)]
pub(super) struct Series {
    #[serde(default, deserialize_with = "text")]
    series_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    name: Option<String>,
    #[serde(default, deserialize_with = "text")]
    category_id: Option<String>,
    #[serde(default, deserialize_with = "texts")]
    category_ids: Vec<String>,
    #[serde(default, deserialize_with = "whole")]
    last_modified: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    tmdb_id: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    tmdb: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    imdb_id: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    year: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    release_date: Option<String>,
    #[serde(default, rename = "releaseDate", deserialize_with = "text")]
    release_date_too: Option<String>,
    #[serde(default, deserialize_with = "yes")]
    is_adult: Option<bool>,
    #[serde(default, deserialize_with = "text")]
    cover: Option<String>,
}

impl Series {
    pub(super) fn offer(self) -> Option<Offer> {
        let released = date(self.release_date.as_deref());
        let released =
            released.or_else(|| date(self.release_date_too.as_deref()));
        Some(Offer {
            key: self.series_id?,
            kind: OfferKind::Series,
            name: self.name?,
            year: year(self.year, released),
            released,
            claims: claims([self.tmdb_id, self.tmdb], self.imdb_id),
            sections: sections(self.category_ids, self.category_id),
            release: Release::default(),
            adult: self.is_adult.unwrap_or(false),
            cover: self.cover,
            changed: time(self.last_modified),
        })
    }
}

/// What a server found out about a file, as FFprobe puts it.
#[derive(Debug, Default, Deserialize)]
struct FileInfo {
    #[serde(default, deserialize_with = "whole")]
    tmdb_id: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    tmdb: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    imdb_id: Option<String>,
    #[serde(default, deserialize_with = "text")]
    air_date: Option<String>,
    #[serde(default, deserialize_with = "text")]
    releasedate: Option<String>,
    #[serde(default, deserialize_with = "text")]
    release_date: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    duration_secs: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    duration: Option<String>,
    /// Thousands of bits per second.
    #[serde(default, deserialize_with = "whole")]
    bitrate: Option<u64>,
    #[serde(default, deserialize_with = "object")]
    video: Picture,
    #[serde(default, deserialize_with = "object")]
    audio: Sound,
    #[serde(default, deserialize_with = "text")]
    plot: Option<String>,
    #[serde(default, deserialize_with = "text")]
    description: Option<String>,
    #[serde(default, deserialize_with = "text")]
    director: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Picture {
    #[serde(default, deserialize_with = "text")]
    codec_name: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    width: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    height: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    color_transfer: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Sound {
    #[serde(default, deserialize_with = "text")]
    codec_name: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    channels: Option<u64>,
}

impl FileInfo {
    fn release(&self, extension: Option<String>) -> Release {
        let seconds = self.duration_secs.filter(|seconds| *seconds > 0);
        let seconds =
            seconds.or_else(|| clock(self.duration.as_deref().unwrap_or("")));
        let size = |number: Option<u64>| {
            let number = number.filter(|number| *number > 0);
            number.and_then(|number| u32::try_from(number).ok())
        };
        let transfer = self.video.color_transfer.as_deref();
        Release {
            container: container(extension),
            duration_ms: seconds.and_then(|one| one.checked_mul(1000)),
            width: size(self.video.width),
            height: size(self.video.height),
            hdr: transfer
                .map(|one| matches!(one, "smpte2084" | "arib-std-b67")),
            video: self.video.codec_name.clone(),
            audio: self.audio.codec_name.clone(),
            channels: size(self.audio.channels)
                .and_then(|number| u16::try_from(number).ok()),
            bit_rate: self
                .bitrate
                .filter(|rate| *rate > 0)
                .and_then(|rate| rate.checked_mul(1000)),
        }
    }

    fn released(&self) -> Option<NaiveDate> {
        [&self.air_date, &self.releasedate, &self.release_date]
            .into_iter()
            .find_map(|one| date(one.as_deref()))
    }

    fn details(self, extension: Option<String>) -> Details {
        let release = self.release(extension);
        let short = |text: Option<String>, most| {
            text.map(|text| text.chars().take(most).collect())
        };
        Details {
            claims: claims([self.tmdb_id, self.tmdb], self.imdb_id),
            release,
            story: short(self.plot.or(self.description), STORY),
            by: short(self.director, BY),
        }
    }
}

/// So many letters of a story, and of whoever made it, are worth reading.
const STORY: usize = 1_000;
const BY: usize = 200;

/// Seconds in `01:57:32`.
fn clock(text: &str) -> Option<u64> {
    let parts: Option<Vec<u64>> = text
        .split(':')
        .map(|part| part.trim().parse().ok())
        .collect();
    let [hours, minutes, seconds] = parts?[..] else {
        return None;
    };
    let fits = hours < 100 && minutes < 60 && seconds < 60;
    let all = hours * 3600 + minutes * 60 + seconds;
    (fits && all > 0).then_some(all)
}

/// The answer about one film.
#[derive(Debug, Deserialize)]
pub(super) struct FilmInfo {
    #[serde(default, deserialize_with = "object")]
    info: FileInfo,
    #[serde(default, deserialize_with = "object")]
    movie_data: FilmData,
}

#[derive(Debug, Default, Deserialize)]
struct FilmData {
    #[serde(default, deserialize_with = "text")]
    container_extension: Option<String>,
}

impl FilmInfo {
    pub(super) fn details(self) -> Details {
        self.info.details(self.movie_data.container_extension)
    }
}

/// The answer about one series.
#[derive(Debug, Deserialize)]
pub(super) struct SeriesInfo {
    #[serde(default)]
    episodes: Value,
    #[serde(default, deserialize_with = "object")]
    info: FileInfo,
}

#[derive(Debug, Deserialize)]
struct Episode {
    #[serde(default, deserialize_with = "text")]
    id: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    season: Option<u64>,
    #[serde(default, deserialize_with = "whole")]
    episode_num: Option<u64>,
    #[serde(default, deserialize_with = "text")]
    title: Option<String>,
    #[serde(default, deserialize_with = "text")]
    container_extension: Option<String>,
    #[serde(default, deserialize_with = "whole")]
    added: Option<u64>,
    #[serde(default, deserialize_with = "object")]
    info: FileInfo,
}

impl SeriesInfo {
    /// About the series. The length that some give here is that of an episode.
    pub(super) fn details(self) -> Details {
        Details {
            release: Release::default(),
            ..self.info.details(None)
        }
    }

    pub(super) fn offers(self, series: &str) -> Vec<Offer> {
        // Seasons by their number, or one after the other without it.
        let seasons: Vec<(Option<u64>, Value)> = match self.episodes {
            Value::Object(all) => {
                let number = |key: String| key.trim().parse().ok();
                all.into_iter()
                    .map(|(key, one)| (number(key), one))
                    .collect()
            }
            Value::Array(all) => {
                all.into_iter().map(|one| (None, one)).collect()
            }
            _ => Vec::new(),
        };
        let mut offers = Vec::new();
        for (season, episodes) in seasons {
            let episodes = match episodes {
                Value::Array(all) => all,
                Value::Object(all) => {
                    all.into_iter().map(|(_, one)| one).collect()
                }
                _ => continue,
            };
            let episodes = episodes.into_iter().filter_map(|one| {
                let one: Episode = serde_json::from_value(one).ok()?;
                one.offer(series, season)
            });
            offers.extend(episodes);
        }
        offers.sort_by_key(|offer| match &offer.kind {
            OfferKind::Episode {
                season, episode, ..
            } => (*season, *episode),
            _ => (0, 0),
        });
        offers
    }
}

impl Episode {
    fn offer(self, series: &str, season: Option<u64>) -> Option<Offer> {
        let small = |number: Option<u64>| u16::try_from(number?).ok();
        let season = small(self.season.or(season))?;
        let episode = small(self.episode_num)?;
        let released = self.info.released();
        let name = self.title.unwrap_or_else(|| format!("Episode {episode}"));
        Some(Offer {
            key: self.id?,
            kind: OfferKind::Episode {
                series: series.to_owned(),
                season,
                episode,
            },
            name,
            year: year(None, released),
            released,
            claims: Claims::default(),
            sections: Vec::new(),
            release: self.info.release(self.container_extension),
            adult: false,
            cover: None,
            changed: time(self.added),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn film(value: Value) -> Option<Offer> {
        serde_json::from_value::<Film>(value).ok()?.offer()
    }

    #[test]
    fn a_film_reads_the_same_in_every_dialect() {
        let one = film(json!({
            "stream_id": 7, "name": "Heat (1995)", "added": "1700000000",
            "category_id": "3", "category_ids": [3], "tmdb_id": "949",
            "imdb_id": "tt0113277", "container_extension": "mkv", "year": 1995,
            "is_adult": 0, "rating": "7.9", "direct_source": "",
            "stream_icon": "http://tv.example.org/heat.jpg",
        }));
        let other = film(json!({
            "stream_id": "7", "name": " Heat (1995) ", "added": 1700000000,
            "category_id": 3, "tmdb": 949, "tmdb_id": null,
            "imdb_id": "tt0113277", "container_extension": ".MKV",
            "release_date": "", "year": "1995", "is_adult": "0",
            "stream_icon": "", "cover": "http://tv.example.org/heat.jpg",
        }));
        assert!(one.is_some());
        assert_eq!(one, other);
    }

    #[test]
    fn what_makes_no_sense_is_left_out() {
        let offer = film(json!({
            "stream_id": 7, "name": "Heat", "added": "", "category_id": "0",
            "tmdb_id": "0", "imdb_id": "n/a", "container_extension": "../x",
            "year": "unknown", "release_date": "1995-12-15 00:00", "is_adult": {},
        }))
        .unwrap();
        assert_eq!(offer.claims, Claims::default());
        assert_eq!(offer.year, Some(1995));
        assert_eq!(offer.release.container, None);
        assert!(offer.sections.is_empty() && !offer.adult);
        assert_eq!(offer.changed, None);
        assert_eq!(film(json!({"stream_id": 7, "name": ""})), None);
        assert_eq!(film(json!({"name": "Heat"})), None);
    }

    #[test]
    fn episodes_come_in_order_from_both_shapes() {
        let one = |id: u32, number: u32| {
            json!({
                "id": id.to_string(), "episode_num": number, "title": "One",
                "container_extension": "mp4", "season": 1,
                "info": {"duration_secs": 2520, "bitrate": 4000,
                    "video": {"codec_name": "hevc", "width": 3840, "height": 1920,
                        "color_transfer": "smpte2084"},
                    "audio": {"codec_name": "eac3", "channels": 6}},
            })
        };
        let mapped = json!({"episodes": {"1": [one(12, 2), one(11, 1)]}});
        let listed = json!({"episodes": [[one(12, 2), one(11, 1)]]});
        let read = |value| {
            serde_json::from_value::<SeriesInfo>(value)
                .unwrap()
                .offers("5")
        };
        let offers = read(mapped);
        assert_eq!(offers, read(listed));
        let keys: Vec<_> = offers.iter().map(|one| one.key.as_str()).collect();
        assert_eq!(keys, ["11", "12"]);
        let release = &offers[0].release;
        assert_eq!(release.duration_ms, Some(2_520_000));
        assert_eq!(release.bit_rate, Some(4_000_000));
        assert_eq!((release.height, release.hdr), (Some(1920), Some(true)));
        assert_eq!(release.channels, Some(6));
        for empty in [
            json!({"episodes": []}),
            json!({}),
            json!({"episodes": null}),
        ] {
            assert!(read(empty).is_empty());
        }
    }

    #[test]
    fn an_empty_answer_about_a_film_is_no_error() {
        let read = |value| {
            serde_json::from_value::<FilmInfo>(value).unwrap().details()
        };
        assert_eq!(
            read(json!({"info": [], "movie_data": []})),
            Details::default()
        );
        let details = read(json!({
            "info": {"tmdb_id": 949, "duration": "02:50:12", "video": [], "audio": "",
                "plot": "", "description": " A thief and a cop meet. ",
                "director": "Michael Mann"},
            "movie_data": {"container_extension": "mkv"},
        }));
        assert_eq!(details.story.as_deref(), Some("A thief and a cop meet."));
        assert_eq!(details.by.as_deref(), Some("Michael Mann"));
        assert_eq!(details.claims.tmdb, Some(949));
        assert_eq!(details.release.duration_ms, Some(10_212_000));
        assert_eq!(details.release.container.as_deref(), Some("mkv"));
    }

    #[test]
    fn an_account_says_what_it_may_do() {
        let read = |user: Value| {
            let answer = json!({"user_info": user, "server_info": {}});
            serde_json::from_value::<SignIn>(answer).unwrap().account()
        };
        let account = read(json!({
            "auth": 1, "status": "Active", "exp_date": "4102444800",
            "active_cons": "1", "max_connections": "2",
        }));
        let account = account.unwrap();
        assert_eq!((account.streams, account.in_use), (Some(2), Some(1)));
        assert!(account.ends.is_some());
        let free =
            read(json!({"auth": "1", "exp_date": null, "max_connections": 0}));
        assert_eq!(free, Ok(Account::default()));
        assert_eq!(read(json!({"auth": 0})), Err(SourceError::SignIn));
        for over in [
            json!({"auth": 1, "status": "Expired"}),
            json!({"auth": 1, "status": "Banned"}),
            json!({"auth": 1, "status": "Active", "exp_date": "1000000000"}),
        ] {
            assert_eq!(read(over), Err(SourceError::Ended));
        }
    }
}
