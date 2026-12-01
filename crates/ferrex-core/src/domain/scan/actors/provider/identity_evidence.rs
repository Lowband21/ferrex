use std::{collections::BTreeSet, path::Path, sync::LazyLock};

use regex::Regex;
use tokio::io::AsyncReadExt;

use crate::error::{MediaError, Result};

static PATH_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([\[({])(tmdb|imdb|tvdb)(?:id)?[-=]([^\])}]*)([\])}])")
        .expect("provider tag pattern")
});

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ProviderId {
    Tmdb(u64),
    Imdb(String),
    Tvdb(u64),
}

impl ProviderId {
    fn parse(provider: &str, value: &str) -> Result<Self> {
        fn positive_number(value: &str) -> Option<u64> {
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            value.parse::<u64>().ok().filter(|number| *number > 0)
        }
        let value = value.trim();
        let id = match provider {
            "tmdb" => positive_number(value).map(Self::Tmdb),
            "tvdb" => positive_number(value).map(Self::Tvdb),
            "imdb" => {
                let lower = value.to_ascii_lowercase();
                let digits = lower.strip_prefix("tt").unwrap_or(&lower);
                positive_number(digits)
                    .map(|_| Self::Imdb(format!("tt{digits}")))
            }
            _ => None,
        };
        id.ok_or_else(|| {
            MediaError::InvalidMedia(format!("invalid explicit {provider} ID"))
        })
    }
}

#[derive(Debug, Default)]
pub(super) struct IdentityEvidence {
    pub ids: BTreeSet<ProviderId>,
    pub title: Option<String>,
    pub year: Option<u16>,
}

impl IdentityEvidence {
    pub fn add_path_name(&mut self, name: &str) -> Result<()> {
        for tag in PATH_ID.captures_iter(name) {
            if !matches!(
                (&tag[1], &tag[4]),
                ("[", "]") | ("(", ")") | ("{", "}")
            ) {
                return Err(MediaError::InvalidMedia(
                    "mismatched brackets around explicit provider ID".into(),
                ));
            }
            self.ids.insert(ProviderId::parse(
                &tag[2].to_ascii_lowercase(),
                &tag[3],
            )?);
        }
        Ok(())
    }

    pub async fn for_series(root: &Path) -> Result<Self> {
        let mut evidence = Self::default();
        if let Some(name) = root.file_name().and_then(|name| name.to_str()) {
            evidence.add_path_name(name)?;
        }
        let path = root.join(".plexmatch");
        let metadata = match tokio::fs::symlink_metadata(&path).await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(evidence);
            }
            Err(error) => return Err(error.into()),
        };
        if !metadata.is_file() {
            return Err(MediaError::InvalidMedia(
                ".plexmatch must be a regular file".into(),
            ));
        }

        const MAX_HINT_BYTES: u64 = 256 * 1024;
        let mut contents = String::new();
        tokio::fs::File::open(path)
            .await?
            .take(MAX_HINT_BYTES + 1)
            .read_to_string(&mut contents)
            .await?;
        if contents.len() as u64 > MAX_HINT_BYTES {
            return Err(MediaError::InvalidMedia(
                ".plexmatch is too large".into(),
            ));
        }
        evidence.add_plexmatch(&contents)?;
        Ok(evidence)
    }

    fn add_plexmatch(&mut self, contents: &str) -> Result<()> {
        for line in contents.trim_start_matches('\u{feff}').lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "title" | "show" if !value.is_empty() => {
                    self.title = Some(value.to_owned());
                }
                "year" => {
                    self.year = Some(
                        value
                            .parse::<u16>()
                            .ok()
                            .filter(|year| (1800..=2200).contains(year))
                            .ok_or_else(|| {
                                MediaError::InvalidMedia(
                                    "invalid .plexmatch year".into(),
                                )
                            })?,
                    );
                }
                "tmdbid" | "imdbid" | "tvdbid" => {
                    let provider = key.trim().to_ascii_lowercase();
                    self.ids.insert(ProviderId::parse(
                        provider.trim_end_matches("id"),
                        value,
                    )?);
                }
                "guid" => {
                    let (provider, id) =
                        value.split_once("://").ok_or_else(|| {
                            MediaError::InvalidMedia(
                                "invalid .plexmatch GUID".into(),
                            )
                        })?;
                    self.ids.insert(ProviderId::parse(
                        &provider.to_ascii_lowercase(),
                        id,
                    )?);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_evidence_survives_title_cleanup_and_keeps_competing_ids() {
        let mut evidence = IdentityEvidence::default();
        evidence
            .add_path_name("Archer (2009) {tmdb-10283} [imdbid=tt1486217]")
            .unwrap();
        evidence.add_plexmatch("# a comment\nShow: Archer\nYear: 2009\nGUID: tvdb://110381\nTmdbId: 42").unwrap();
        assert_eq!(evidence.title.as_deref(), Some("Archer"));
        assert_eq!(evidence.year, Some(2009));
        assert_eq!(
            evidence.ids,
            BTreeSet::from([
                ProviderId::Tmdb(10283),
                ProviderId::Tmdb(42),
                ProviderId::Imdb("tt1486217".into()),
                ProviderId::Tvdb(110381),
            ])
        );
        assert!(evidence.add_path_name("Archer {tmdb-0}").is_err());
    }
}
