//! Provider-free matching on the ordinary video scan. The path affects
//! identity only inside its library. Display titles and orders can change.
use super::super::choice::{Refusal, is_no_title};
use super::super::evidence::{Source, is_no_name};
use super::*;
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn local_id(library: LibraryId, kind: Subject, path: &str) -> Uuid {
    let mut digest = Sha256::new();
    digest.update(b"ferrex/local-video/v1");
    digest.update(library.as_uuid().as_bytes());
    digest.update(match kind {
        Subject::Film => b"film".as_slice(),
        Subject::Series => b"series".as_slice(),
    });
    digest.update(path.as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest.finalize()[..16]);
    id[6] = (id[6] & 0x0f) | 0x80;
    id[8] = (id[8] & 0x3f) | 0x80;
    Uuid::from_bytes(id)
}

fn usable(kind: Subject, said: &Said) -> bool {
    let Some(title) = said.title.as_ref() else {
        return false;
    };
    let name = title.value.trim();
    if !said.ids.is_empty()
        || is_no_name(name)
        || is_no_title(kind, name)
        || name.chars().count() > 512
        || name.chars().any(char::is_control)
        || !name.chars().any(char::is_alphabetic)
    {
        return false;
    }
    if matches!(title.from, Source::Ferrex | Source::Nfo | Source::Plexmatch) {
        return true;
    }
    let lower = name.to_lowercase();
    if matches!(
        lower.as_str(),
        "unknown"
            | "untitled"
            | "anime"
            | "video"
            | "movie"
            | "sample"
            | "trailer"
            | "extras"
            | "specials"
            | "1080p"
            | "720p"
            | "2160p"
            | "480p"
    ) {
        return false;
    }
    // If the file and the folder name different works, do not choose one
    // merely because a provider is offline.
    said.also.iter().all(|other| {
        other.title.trim().to_lowercase() == lower
            && said.year().zip(other.year).is_none_or(|(a, b)| a == b)
    })
}

/// Replacing a film at the same path needs a new decision. Adding another
/// episode does not change the identity of the series directory.
async fn source_id(
    library: LibraryId,
    subject: Subject,
    path: &str,
) -> Result<Uuid> {
    let meta = tokio::fs::symlink_metadata(path).await?;
    if !(matches!(subject, Subject::Film) && meta.is_file()
        || matches!(subject, Subject::Series) && meta.is_dir())
    {
        return Err(MediaError::InvalidMedia(
            "unavailable local source".into(),
        ));
    }
    #[cfg(unix)]
    let disk = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let disk = format!("{:?}", meta.created()?);
    let mut key = format!("{path}\0{disk}");
    if meta.is_file() {
        let modified = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| {
            MediaError::InvalidMedia("local source time is invalid".into())
        })?;
        key.push_str(&format!(":{}:{}", meta.len(), modified.as_nanos()));
    }
    Ok(local_id(library, subject, &key))
}

impl TmdbMetadataActor {
    async fn request_review<T>(&self, mut proposal: Decision) -> Result<T> {
        proposal.grade = super::super::decision::Grade::Unmatched;
        proposal.media_id = None;
        self.matches.keep(&proposal).await?;
        Err(Refusal::NothingFound.into())
    }

    /// Reviewing a series name does not authorize arbitrary new files in
    /// that directory. Review the numbered range as one release.
    pub(super) async fn review_episode(
        &self,
        series: &Series,
        path: &str,
        coordinates: &[super::super::episode_catalog::EpisodeCoordinate],
        name: Option<&str>,
        local_key: Option<&str>,
    ) -> Result<Decision> {
        let first = coordinates.first().ok_or_else(|| {
            MediaError::InvalidMedia("empty episode range".into())
        })?;
        let last = coordinates.last().unwrap_or(first);
        let show = series.id.to_uuid();
        let library = series.library_id;
        let file = source_id(library, Subject::Film, path).await?;
        let mut label = format!(
            "{} S{:02}E{:02}",
            series.title.as_str(),
            first.season,
            first.number
        );
        if coordinates.len() > 1 {
            label.push_str(&format!("-E{:02}", last.number));
        }
        if let Some(title) = name.map(str::trim).filter(|name| !name.is_empty())
        {
            label.push_str(" · ");
            label.extend(title.chars().filter(|c| !c.is_control()).take(256));
        }
        if let Some(key) = local_key {
            label.push_str(" · ");
            label.push_str(key);
        }
        let item = local_id(
            library,
            Subject::Series,
            &format!(
                "{show}\0{file}\0{label}\0{}",
                local_key.unwrap_or_default()
            ),
        );
        let said = Said {
            title: Some(super::super::evidence::Told {
                value: label,
                from: Source::Name,
            }),
            local_item: Some(item),
            local_episode_of: Some(show),
            ..Default::default()
        };
        let proposal =
            Decision::local(library, Subject::Series, path, item, said);
        if self.matches.local_approval(&proposal).await? != Some(true) {
            return self.request_review(proposal).await;
        }
        Ok(proposal)
    }

    pub(super) async fn match_video(
        &self,
        library: LibraryId,
        subject: Subject,
        path: &str,
        said: Said,
        chosen: Option<u64>,
        kept: Option<u64>,
        profile: bool,
        region: Option<&str>,
    ) -> Result<(Decision, Option<u64>)> {
        let may_propose = profile
            && chosen.is_none()
            && kept.is_none()
            && usable(subject, &said);
        // A proposal is an ordinary unmatched item until an authorized
        // reviewer confirms these exact facts. Never publish on a timeout.
        let local = if may_propose {
            let mut proposal = said.clone();
            let id = source_id(library, subject, path).await?;
            proposal.local_item = Some(id);
            let decision =
                Decision::local(library, subject, path, id, proposal);
            let approved = self.matches.local_approval(&decision).await?;
            if approved == Some(true) {
                return Ok((decision, None));
            }
            if approved.is_some()
                || !self.tmdb.is_configured()
                || self.matches.was_local(id).await?
            {
                return self.request_review(decision).await;
            }
            Some(decision)
        } else {
            None
        };
        let choice = if !may_propose
            && profile
            && kept.is_none()
            && chosen.is_none()
            && self
                .matches
                .was_local(source_id(library, subject, path).await?)
                .await?
        {
            Choice::refused(Refusal::IdsConflict)
        } else if profile
            && !self.tmdb.is_configured()
            && chosen.is_none()
            && kept.is_none()
        {
            Choice::refused(if said.ids.is_empty() {
                Refusal::NamesDiffer
            } else {
                Refusal::UnknownId
            })
        } else if let Some(tmdb) = chosen {
            Choice::known(tmdb, How::Correction)
        } else if profile {
            if let Some(id) = kept {
                Choice::known(id, How::Kept)
            } else {
                let generation = self.tmdb.catalog_generation();
                let answer = tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    super::super::choice::anime_title(
                        &*self.tmdb,
                        subject,
                        &said,
                        region,
                    ),
                )
                .await
                .ok();
                answer
                    .filter(|_| self.tmdb.catalog_generation() == generation)
                    .unwrap_or_else(|| Choice::refused(Refusal::NothingFound))
            }
        } else {
            choose(&*self.tmdb, subject, &said, kept, region).await?
        };
        if let Some(proposal) = local
            && matches!(
                choice.outcome,
                Err(Refusal::NothingFound | Refusal::NothingFits)
            )
        {
            return self.request_review(proposal).await;
        }
        let decision = Decision::new(library, subject, path, said, &choice);
        match choice.outcome {
            Ok((tmdb, _)) => Ok((decision, Some(tmdb))),
            Err(refusal) => {
                if profile {
                    self.matches.keep(&decision).await?;
                } else {
                    self.keep(&decision).await;
                }
                Err(refusal.into())
            }
        }
    }

    pub(super) fn local_series(decision: &Decision) -> Result<Series> {
        let name = decision
            .said
            .title()
            .ok_or_else(|| {
                MediaError::InvalidMedia("missing local series title".into())
            })?
            .to_owned();
        let id = SeriesID(decision.media_id.ok_or_else(|| {
            MediaError::InvalidMedia("missing local series".into())
        })?);
        Ok(Series {
            id,
            library_id: decision.library_id,
            tmdb_id: 0,
            title: SeriesTitle::new(name.clone())
                .map_err(|err| MediaError::InvalidMedia(err.to_string()))?,
            details: EnhancedSeriesDetails {
                name,
                ..Default::default()
            },
            endpoint: SeriesURL::from_string(format!(
                "/series/{}",
                id.to_uuid()
            )),
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            theme_color: None,
        })
    }

    pub(super) async fn local_movie(
        &self,
        decision: &Decision,
        metadata: Option<&MediaFileMetadata>,
    ) -> Result<MovieReference> {
        let library_id = decision.library_id;
        let path = &decision.path;
        let name = decision
            .said
            .title()
            .ok_or_else(|| {
                MediaError::InvalidMedia("missing local film title".into())
            })?
            .to_owned();
        let id = MovieID(decision.media_id.ok_or_else(|| {
            MediaError::InvalidMedia("missing local film".into())
        })?);
        let mut file = MediaFile::new_with_policy(
            MediaID::Movie(id),
            PathBuf::from(path),
            library_id,
            false,
        )?;
        file.id = self.media_refs.id_for(CatalogKey::File(path)).await?;
        file.media_file_metadata = metadata.cloned();
        Ok(MovieReference {
            id,
            library_id,
            batch_id: None,
            tmdb_id: 0,
            title: MovieTitle::new(name.clone())
                .map_err(|err| MediaError::InvalidMedia(err.to_string()))?,
            details: EnhancedMovieDetails {
                title: name,
                ..Default::default()
            },
            endpoint: MovieURL::from_string(format!("/stream/{}", file.id)),
            file,
            theme_color: None,
        })
    }
}

/// A local season and episode position need no fabricated catalog id.
pub(super) fn coordinates(
    address: EpisodeAddress,
    sidecar: Option<&super::super::episode_evidence::EpisodeSidecar>,
) -> Result<Vec<super::super::episode_catalog::EpisodeCoordinate>> {
    let conflict = || MediaError::Conflict("episode_identity_conflict".into());
    if sidecar.is_some_and(|e| e.has_catalog_id() || e.season_tmdb_id.is_some())
    {
        return Err(conflict());
    }
    let (season, first, last) = match address {
        EpisodeAddress::Numbered {
            season,
            first,
            last,
        } => (season, first, last),
        EpisodeAddress::Absolute { number } => (
            sidecar.and_then(|e| e.directory_season).unwrap_or(1),
            number,
            number,
        ),
        _ => {
            return Err(MediaError::InvalidMedia(
                "episode_address_not_found".into(),
            ));
        }
    };
    if first == 0
        || last > i16::MAX as u16
        || season > i16::MAX as u16
        || (first != last && sidecar.is_some_and(|e| e.local_key.is_some()))
    {
        return Err(conflict());
    }
    super::super::episode_catalog::numbered_range(season, first, last, None)
}

#[cfg(all(test, feature = "database"))]
mod tests;
