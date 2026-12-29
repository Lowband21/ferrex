use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::domain::media::tv_parser::EpisodeAddress;
use crate::error::{MediaError, Result};
use crate::infra::media::providers::tmdb_api_provider::CatalogEpisode;

use super::identity_evidence::read_sidecar;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) enum EpisodeOrder {
    #[default]
    Aired,
    TmdbGroup(String),
    Tvdb(String),
}

impl EpisodeOrder {
    pub(super) fn name(&self) -> String {
        match self {
            Self::Aired => "tmdb-aired".into(),
            Self::TmdbGroup(id) => format!("tmdb-group:{id}"),
            Self::Tvdb(order) => format!("tvdb:{order}"),
        }
    }

    /// An explicit order, including tmdb-aired, wins over every library default.
    pub(super) async fn read(series_root: &Path) -> Result<Option<Self>> {
        for directory in [Some(series_root), series_root.parent()]
            .into_iter()
            .flatten()
        {
            if let Some(contents) =
                read_sidecar(&directory.join(".ferrex-episode-order")).await?
            {
                let value = contents.trim().trim_start_matches('\u{feff}');
                if value == "tmdb-aired" {
                    return Ok(Some(Self::Aired));
                }
                if let Some(group) = value.strip_prefix("tmdb-group:")
                    && !group.is_empty()
                    && group.len() <= 64
                    && group.bytes().all(|byte| byte.is_ascii_alphanumeric())
                {
                    return Ok(Some(Self::TmdbGroup(group.to_owned())));
                }
                if let Some(order) = value.strip_prefix("tvdb:") {
                    let order =
                        if order == "aired" { "official" } else { order };
                    if matches!(
                        order,
                        "default"
                            | "official"
                            | "dvd"
                            | "absolute"
                            | "alternate"
                            | "regional"
                            | "altdvd"
                            | "alttwo"
                    ) {
                        return Ok(Some(Self::Tvdb(order.to_owned())));
                    }
                }
                return Err(MediaError::InvalidMedia("invalid .ferrex-episode-order (expected tmdb-aired, tmdb-group:<id>, or tvdb:<order>)".into()));
            }
        }
        Ok(None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct EpisodeCoordinate {
    pub season: u16,
    pub number: u16,
    pub tmdb_id: Option<u64>,
}

impl EpisodeCoordinate {
    pub(super) fn from_entry(entry: &CatalogEpisode) -> Self {
        Self {
            season: entry.season_number,
            number: entry.episode_number,
            tmdb_id: Some(entry.id),
        }
    }
}

pub(super) fn numbered_range(
    season: u16,
    first: u16,
    last: u16,
    group: Option<&HashMap<(u16, u16), CatalogEpisode>>,
) -> Result<Vec<EpisodeCoordinate>> {
    let numbers = EpisodeAddress::numbers(first, last).ok_or_else(|| {
        MediaError::InvalidMedia("invalid_episode_range".into())
    })?;
    let mut result = Vec::new();
    let mut unique = HashSet::new();
    for number in numbers {
        let member = if let Some(group) = group {
            EpisodeCoordinate::from_entry(
                group.get(&(season, number)).ok_or_else(|| {
                    MediaError::NotFound("episode_address_not_found".into())
                })?,
            )
        } else {
            EpisodeCoordinate {
                season,
                number,
                tmdb_id: None,
            }
        };
        if !unique.insert((member.season, member.number)) {
            return Err(MediaError::Conflict(
                "episode_address_ambiguous".into(),
            ));
        }
        result.push(member);
    }
    Ok(result)
}

pub(super) fn date_match(
    index: &[CatalogEpisode],
    date: chrono::NaiveDate,
    title: Option<&str>,
    season: Option<u16>,
) -> Result<EpisodeCoordinate> {
    let candidates: Vec<_> = index
        .iter()
        .filter(|episode| {
            episode.air_date == Some(date)
                && season.is_none_or(|season| episode.season_number == season)
        })
        .collect();
    if let [episode] = candidates.as_slice() {
        return Ok(EpisodeCoordinate::from_entry(episode));
    }
    if let Some(title) = title {
        let plain = title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if !plain.is_empty() {
            let mut matches = candidates.iter().filter(|entry| {
                entry
                    .name
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|word| !word.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase()
                    == plain
            });
            if let Some(episode) = matches.next()
                && matches.next().is_none()
            {
                return Ok(EpisodeCoordinate::from_entry(episode));
            }
        }
    }
    if candidates.is_empty() {
        Err(MediaError::NotFound("episode_address_not_found".into()))
    } else {
        Err(MediaError::Conflict("episode_address_ambiguous".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_day_episodes_require_a_distinct_title_or_season() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 4, 21).unwrap();
        let index = [
            CatalogEpisode {
                id: 101,
                season_number: 2,
                episode_number: 1,
                air_date: Some(date),
                overview: None,
                name: "Morning News".into(),
            },
            CatalogEpisode {
                id: 102,
                season_number: 2,
                episode_number: 2,
                air_date: Some(date),
                overview: None,
                name: "Late Edition".into(),
            },
            CatalogEpisode {
                id: 201,
                season_number: 0,
                episode_number: 1,
                air_date: Some(date),
                overview: None,
                name: "Late Edition".into(),
            },
        ];
        assert!(matches!(
            date_match(&index, date, None, Some(2)),
            Err(MediaError::Conflict(_))
        ));
        assert!(matches!(
            date_match(&index, date, Some("Late.Edition"), None),
            Err(MediaError::Conflict(_))
        ));
        assert_eq!(
            date_match(&index, date, Some("Late.Edition"), Some(2))
                .unwrap()
                .tmdb_id,
            Some(102)
        );
    }
}
