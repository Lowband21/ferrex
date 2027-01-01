mod local_video;

use std::{
    collections::{HashMap, HashSet},
    convert::TryFrom,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

use async_trait::async_trait;
use chrono::Utc;

use ferrex_model::{
    BackdropSize, ImageMediaType, ImageSize, MediaID, PosterSize,
    VideoMediaType,
};
use tracing::{error, warn};

use super::choice::{Choice, How, choose, claimed};
use super::decision::{Decision, MatchLog};
use super::doubt::{Evidence, look_closer};
use super::evidence::{About, ProviderId, Said, Subject};

use crate::{
    database::repository_ports::{
        images::VarInput,
        library::LibraryRepository,
        media_files::MediaFilesWritePort,
        media_references::{
            CatalogKey, FoundSeason, FoundSeries, MediaReferencesRepository,
        },
    },
    domain::media::tv_parser::{EpisodeAddress, TvParser},
    error::{MediaError, Result},
    infra::media::{
        image_service::ImageService,
        providers::{ProviderError, TmdbApiProvider},
    },
    traits::prelude::MediaIDLike,
    types::{
        details::{
            AlternativeTitle, CastMember, CollectionInfo, ContentRating,
            CrewMember, EnhancedMovieDetails, EnhancedSeriesDetails,
            EpisodeDetails, ExternalIds, GenreInfo, Keyword, NetworkInfo,
            PersonExternalIds, ProductionCompany, ProductionCountry,
            RelatedMediaRef, ReleaseDateEntry, ReleaseDatesByCountry,
            SeasonDetails, SpokenLanguage, Translation, Video,
        },
        files::{MediaFile, MediaFileMetadata, ParsedMediaInfo},
        ids::{EpisodeID, LibraryId, MovieID, SeasonID, SeriesID},
        image::MediaImages,
        media::{EpisodeReference, MovieReference, SeasonReference, Series},
        numbers::{EpisodeNumber, SeasonNumber},
        prelude::LibraryReference,
        titles::{MovieTitle, SeriesTitle},
        urls::{EpisodeURL, MovieURL, SeasonURL, SeriesURL, UrlLike},
    },
};

use crate::database::repositories::origins::REMOTE;
use crate::domain::scan::actors::metadata::{
    DefaultMetadataActor, MediaReadyForIndex, MetadataActor, MetadataCommand,
};
use crate::domain::scan::orchestration::context::{
    EpisodeHint, EpisodeLink, EpisodeRef, EpisodeScanHierarchy,
    FolderScanContext, MovieRootPath, MovieScanHierarchy, ScanNodeKind,
    SeasonLink, SeasonRef, SeriesHint, SeriesLink, SeriesRef, SeriesRootPath,
    SeriesScanHierarchy,
};
use crate::domain::scan::{
    AnalyzeScanHierarchy, MediaFingerprint,
    actors::analyze::MediaAnalyzed,
    orchestration::{
        job::{
            ImageFetchJob, ImageFetchPriority, MetadataEnrichJob, ScanReason,
        },
        series::{
            SeriesFolderClues, SeriesLocator, SeriesMetadataProvider,
            SeriesResolution, collapse_whitespace,
        },
        work_planning::folder_around,
    },
};
use tmdb_api::{
    common::release_date::ReleaseDateKind,
    movie::{
        alternative_titles::Response as MovieAltTitleResponse,
        credits::GetMovieCreditsResponse, external_ids::MovieExternalIds,
        images::GetMovieImagesResponse, keywords::Response as KeywordsResponse,
        release_dates::Response as ReleaseDatesResponse,
        translations::Response as TranslationResponse,
        videos::Response as MovieVideosResponse,
    },
    tvshow::{
        Season as TmdbSeason, aggregate_credits::TVShowAggregateCredits,
        content_rating::Response as SeriesContentRatingResponse,
    },
};
use uuid::Uuid;

const SEASON_NOT_FOUND_PREFIX: &str = "season_not_found";
const EPISODE_NOT_FOUND_PREFIX: &str = "episode_not_found";

// Numeric addresses have no external episode id until the provider
// resolves them. Verify the full reply before reducing numbers to u16.
fn episode_answer_matches(
    (season, episode, id): (u16, u16, Option<u64>),
    (returned_season, returned_episode, returned_id): (u64, u64, u64),
) -> bool {
    returned_id > 0
        && returned_season == u64::from(season)
        && returned_episode == u64::from(episode)
        && id.is_none_or(|value| value == returned_id)
}

pub struct TmdbMetadataActor {
    media_refs: Arc<dyn MediaReferencesRepository>,
    media_files_write: Arc<dyn MediaFilesWritePort>,
    tmdb: Arc<TmdbApiProvider>,
    image_service: Arc<ImageService>,
    matches: Arc<dyn MatchLog>,
    profiles: std::sync::OnceLock<Arc<dyn LibraryRepository>>,
}

impl fmt::Debug for TmdbMetadataActor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TmdbMetadataActor").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone)]
struct EpisodeContextInfo {
    series: SeriesFolderClues,
    season_number: u16,
    episode_number: u16,
    episode_title: Option<String>,
    address: EpisodeAddress,
}

fn episode_catalog_error(error: ProviderError) -> MediaError {
    match error {
        ProviderError::OrderNeedsKey => {
            MediaError::InvalidMedia("episode_order_not_configured".into())
        }
        ProviderError::NotFound => {
            MediaError::NotFound("episode_address_not_found".into())
        }
        ProviderError::ParseError(_) => {
            MediaError::Conflict("episode_identity_conflict".into())
        }
        error => MediaError::Internal(format!(
            "episode catalog lookup failed: {error}"
        )),
    }
}

/// A file as it is on disk, or one that another system has. What that one is
/// like is only known from there.
fn file_at(
    media_id: MediaID,
    path: &str,
    library_id: LibraryId,
    allow_zero_length: bool,
    known: Option<&MediaFileMetadata>,
) -> Result<MediaFile> {
    if !path.starts_with(REMOTE) {
        let path = PathBuf::from(path);
        return Ok(MediaFile::new_with_policy(
            media_id,
            path,
            library_id,
            allow_zero_length,
        )?);
    }
    let filename = Path::new(path).file_name().unwrap_or_default();
    Ok(MediaFile {
        id: Uuid::now_v7(),
        media_id,
        filename: filename.to_string_lossy().into_owned(),
        path: PathBuf::from(path),
        size: known.map_or(0, |known| known.file_size),
        discovered_at: Utc::now(),
        created_at: Utc::now(),
        media_file_metadata: known.cloned(),
        library_id,
    })
}

impl TmdbMetadataActor {
    pub fn new(
        media_refs: Arc<dyn MediaReferencesRepository>,
        media_files_write: Arc<dyn MediaFilesWritePort>,
        tmdb: Arc<TmdbApiProvider>,
        image_service: Arc<ImageService>,
        matches: Arc<dyn MatchLog>,
    ) -> Self {
        Self {
            media_refs,
            media_files_write,
            tmdb,
            image_service,
            matches,
            profiles: std::sync::OnceLock::new(),
        }
    }

    /// Called once when the operator opts in, before registering libraries.
    pub fn enable_anime_profiles(&self, libraries: Arc<dyn LibraryRepository>) {
        let _ = self.profiles.set(libraries);
    }

    async fn anime(&self, id: LibraryId) -> Result<bool> {
        match self.profiles.get() {
            Some(libraries) => libraries.anime_profile(id).await,
            None => Ok(false),
        }
    }

    /// Keeps why something has its title. The title counts without that too,
    /// and the server grades what has no decision later.
    async fn keep(&self, decision: &Decision) {
        if let Err(error) = self.matches.keep(decision).await {
            warn!(path = %decision.path, %error, "a decision was not kept");
        }
    }

    /// Persist TMDB image variants for a movie into tmdb_image_variants.
    /// Maps posters and backdrops from the TMDB images response into VarInput rows.
    async fn persist_tmdb_variants_movie<'a>(
        &'a self,
        media_id: Uuid,
        media_type: ImageMediaType,
        images: &'a GetMovieImagesResponse,
    ) -> Result<Vec<VarInput<'a>>> {
        #[derive(Clone)]
        struct TmpVar<'a> {
            tmdb_path: &'a str,
            imz: ImageSize,
            width: i16,
            height: i16,
            lang: &'a str,
            v_avg: f32,
            v_cnt: u32,
            is_primary: bool,
        }

        fn mark_primary(candidates: &mut [TmpVar<'_>]) {
            if candidates.is_empty() {
                return;
            }
            let mut counts: Vec<u32> =
                candidates.iter().map(|c| c.v_cnt).collect();
            counts.sort_unstable();
            let median = counts[counts.len() / 2];
            let primary_idx = candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| c.v_cnt > median)
                .max_by(|(_, a), (_, b)| {
                    a.v_avg
                        .partial_cmp(&b.v_avg)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i);
            let chosen = primary_idx.or_else(|| {
                candidates
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| {
                        a.v_cnt.cmp(&b.v_cnt).then_with(|| {
                            a.v_avg
                                .partial_cmp(&b.v_avg)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                    })
                    .map(|(idx, _)| idx)
            });

            if let Some(idx) = chosen {
                candidates[idx].is_primary = true;
            }
        }

        let mut poster_vars: Vec<TmpVar<'_>> = images
            .posters
            .iter()
            .map(|poster| TmpVar {
                tmdb_path: &poster.file_path,
                imz: ImageSize::Poster(PosterSize::original(
                    poster.width as u32,
                )),
                width: poster.width as i16,
                height: poster.height as i16,
                lang: poster.iso_639_1.as_deref().unwrap_or(""),
                v_avg: poster.vote_average as f32,
                v_cnt: poster.vote_count as u32,
                is_primary: false,
            })
            .collect();

        let mut backdrop_vars: Vec<TmpVar<'_>> = images
            .backdrops
            .iter()
            .map(|backdrop| TmpVar {
                tmdb_path: &backdrop.file_path,
                imz: ImageSize::Backdrop(BackdropSize::original(
                    backdrop.width as u32,
                )),
                width: backdrop.width as i16,
                height: backdrop.height as i16,
                lang: backdrop.iso_639_1.as_deref().unwrap_or(""),
                v_avg: backdrop.vote_average as f32,
                v_cnt: backdrop.vote_count as u32,
                is_primary: false,
            })
            .collect();

        mark_primary(&mut poster_vars);
        mark_primary(&mut backdrop_vars);

        let mut variants =
            Vec::with_capacity(poster_vars.len() + backdrop_vars.len());
        for v in poster_vars.into_iter().chain(backdrop_vars.into_iter()) {
            variants.push(VarInput {
                media_id,
                media_type,
                tmdb_path: v.tmdb_path,
                imz: v.imz,
                width: v.width,
                height: v.height,
                lang: v.lang,
                v_avg: v.v_avg,
                v_cnt: v.v_cnt,
                is_primary: v.is_primary,
            });
        }

        Ok(variants)
    }

    /// Persist TMDB image variants for a series into tmdb_image_variants.
    /// Maps posters and backdrops from the TMDB images response into VarInput rows.
    async fn persist_tmdb_variants_series<'a>(
        &'a self,
        media_id: Uuid,
        media_type: ImageMediaType,
        images: &'a tmdb_api::tvshow::images::GetTVshowImagesResponse,
    ) -> Result<Vec<VarInput<'a>>> {
        #[derive(Clone)]
        struct TmpVar<'a> {
            tmdb_path: &'a str,
            imz: ImageSize,
            width: i16,
            height: i16,
            lang: &'a str,
            v_avg: f32,
            v_cnt: u32,
            is_primary: bool,
        }

        fn mark_primary(candidates: &mut [TmpVar<'_>]) {
            if candidates.is_empty() {
                return;
            }
            let mut counts: Vec<u32> =
                candidates.iter().map(|c| c.v_cnt).collect();
            counts.sort_unstable();
            let median = counts[counts.len() / 2];
            let primary_idx = candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| c.v_cnt > median)
                .max_by(|(_, a), (_, b)| {
                    a.v_avg
                        .partial_cmp(&b.v_avg)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i);
            let chosen = primary_idx.or_else(|| {
                candidates
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| {
                        a.v_cnt.cmp(&b.v_cnt).then_with(|| {
                            a.v_avg
                                .partial_cmp(&b.v_avg)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                    })
                    .map(|(idx, _)| idx)
            });

            if let Some(idx) = chosen {
                candidates[idx].is_primary = true;
            }
        }

        let mut poster_vars: Vec<TmpVar<'_>> = images
            .posters
            .iter()
            .map(|poster| TmpVar {
                tmdb_path: &poster.file_path,
                imz: ImageSize::Poster(PosterSize::original(
                    poster.width as u32,
                )),
                width: poster.width as i16,
                height: poster.height as i16,
                lang: poster.iso_639_1.as_deref().unwrap_or(""),
                v_avg: poster.vote_average as f32,
                v_cnt: poster.vote_count as u32,
                is_primary: false,
            })
            .collect();

        let mut backdrop_vars: Vec<TmpVar<'_>> = images
            .backdrops
            .iter()
            .map(|backdrop| TmpVar {
                tmdb_path: &backdrop.file_path,
                imz: ImageSize::Backdrop(BackdropSize::from_width(
                    backdrop.width as u32,
                )),
                width: backdrop.width as i16,
                height: backdrop.height as i16,
                lang: backdrop.iso_639_1.as_deref().unwrap_or(""),
                v_avg: backdrop.vote_average as f32,
                v_cnt: backdrop.vote_count as u32,
                is_primary: false,
            })
            .collect();

        mark_primary(&mut poster_vars);
        mark_primary(&mut backdrop_vars);

        let mut variants =
            Vec::with_capacity(poster_vars.len() + backdrop_vars.len());
        for v in poster_vars.into_iter().chain(backdrop_vars.into_iter()) {
            variants.push(VarInput {
                media_id,
                media_type,
                tmdb_path: v.tmdb_path,
                imz: v.imz,
                width: v.width,
                height: v.height,
                lang: v.lang,
                v_avg: v.v_avg,
                v_cnt: v.v_cnt,
                is_primary: v.is_primary,
            });
        }

        Ok(variants)
    }

    async fn resolve_series_from_hint(
        &self,
        library_id: LibraryId,
        root: &SeriesRootPath,
        hint: &SeriesHint,
    ) -> Result<Series> {
        let subject = Subject::Series;
        let chosen = self
            .matches
            .chosen(library_id, subject, root.as_str())
            .await?;
        let mut said =
            self.said_of_series(root, hint, chosen.is_some()).await?;
        let kept = if chosen.is_none() {
            self.matches.before(library_id, root.as_str()).await?
        } else {
            None
        };
        let profile = self.anime(library_id).await?;
        if profile && chosen.is_none() && kept.is_none() {
            said.anime_release(Path::new(root.as_str()), false);
        }
        let (mut decision, provider) = self
            .match_video(
                library_id,
                subject,
                root.as_str(),
                said,
                chosen,
                kept,
                profile,
                hint.region.as_deref(),
            )
            .await?;
        let Some(tmdb_id) = provider else {
            let series = Self::local_series(&decision)?;
            self.media_refs.publish_reviewed_series(&series).await?;
            self.keep(&decision).await;
            return Ok(series);
        };
        let mut series_ref =
            self.build_series_reference(library_id, tmdb_id).await?;
        self.media_refs.store_series_reference(&series_ref).await?;
        self.image_service
            .prewarm_card_backdrop(series_ref.details.primary_backdrop_iid);
        if let Some(stored) = self
            .media_refs
            .get_series_by_tmdb_id(library_id, tmdb_id)
            .await?
        {
            series_ref.id = stored.id;
            series_ref.endpoint = stored.endpoint;
            series_ref.created_at = stored.created_at;
            if series_ref.theme_color.is_none() {
                series_ref.theme_color = stored.theme_color;
            }
        }
        let about = About::from(&series_ref.details);
        decision.settle(series_ref.id.to_uuid(), &about);
        self.keep(&decision).await;
        Ok(series_ref)
    }

    /// What the folder of a series says, and the program that filled it.
    async fn said_of_series(
        &self,
        root: &SeriesRootPath,
        hint: &SeriesHint,
        is_chosen: bool,
    ) -> Result<Said> {
        let path = Path::new(root.as_str());
        let numbers = self.matches.hinted(root.as_str()).await?;
        let mut said = match Said::of_series(path, hint).await {
            // It no longer matters if a file in it makes no sense.
            Err(_) if is_chosen || !numbers.is_empty() => {
                Said::of_series_name(path, hint).unwrap_or_default()
            }
            said => said?,
        };
        said.add_hint(numbers);
        Ok(said)
    }

    /// Stores a film file without waiting for a scan, with the title that
    /// somebody chose for it.
    pub async fn store_film(
        &self,
        library: &LibraryReference,
        path: &str,
    ) -> Result<MediaReadyForIndex> {
        let file = tokio::fs::metadata(path).await?;
        let modified = file.modified()?.duration_since(UNIX_EPOCH);
        let context = folder_around(library, Path::new(path))?;
        let (node, folder) = match context {
            FolderScanContext::Movie(folder) => {
                (ScanNodeKind::MovieFolder, folder)
            }
            FolderScanContext::MovieLibraryRoot(folder) => {
                (ScanNodeKind::MovieFile, folder)
            }
            _ => {
                return Err(MediaError::InvalidMedia(
                    "only a library of films has films".into(),
                ));
            }
        };
        let job = MetadataEnrichJob {
            library_id: library.id,
            media_id: MediaID::Movie(MovieID::new()),
            variant: VideoMediaType::Movie,
            hierarchy: AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
                movie_root_path: folder.movie_root_path,
                movie_id: None,
                extra_tag: None,
            }),
            node,
            path_norm: path.to_owned(),
            // This is what the scan of a folder remembers of a file.
            fingerprint: MediaFingerprint {
                size: file.len(),
                mtime: modified
                    .map(|since| since.as_millis() as i64)
                    .unwrap_or_default(),
                ..MediaFingerprint::default()
            },
            scan_reason: ScanReason::UserRequested,
        };
        self.enrich_movie(job.into()).await
    }

    /// Finds out which title another system means. `None` if nobody can be
    /// sure.
    pub async fn identify(
        &self,
        subject: Subject,
        said: &Said,
        claims: &[ProviderId],
    ) -> Result<Option<u64>> {
        let choice = claimed(&*self.tmdb, subject, said, claims).await?;
        if let Err(refusal) = &choice.outcome {
            tracing::info!(
                title = said.title(),
                ?refusal,
                "nobody can be sure what another system means"
            );
        }
        Ok(choice.outcome.ok().map(|(tmdb_id, _)| tmdb_id))
    }

    /// Looks closer at something that [`Self::identify`] was not sure about.
    /// `Ok` within is the title, if what the other system says about it alone
    /// has settled it. Otherwise that and more helps people to decide.
    pub async fn look_closer(
        &self,
        subject: Subject,
        said: &Said,
        claims: &[ProviderId],
        details: ferrex_sources::provider::Details,
    ) -> Result<std::result::Result<u64, Evidence>> {
        look_closer(&*self.tmdb, subject, said, claims, details).await
    }

    /// Stores a film that another system has. `path` is made up and names its
    /// offer, and nothing is read from there. `metadata` is what is known about
    /// the file.
    pub async fn store_remote_film(
        &self,
        library: LibraryId,
        path: &str,
        tmdb_id: u64,
        metadata: Option<MediaFileMetadata>,
    ) -> Result<MediaReadyForIndex> {
        let folder = Path::new(path).parent().unwrap_or(Path::new(path));
        let folder = folder.to_string_lossy().into_owned();
        let job = MetadataEnrichJob {
            library_id: library,
            media_id: MediaID::Movie(MovieID::new()),
            variant: VideoMediaType::Movie,
            hierarchy: AnalyzeScanHierarchy::Movie(MovieScanHierarchy {
                movie_root_path: MovieRootPath::try_from(folder)?,
                movie_id: None,
                extra_tag: None,
            }),
            node: ScanNodeKind::MovieFolder,
            path_norm: path.to_owned(),
            fingerprint: MediaFingerprint {
                size: metadata.as_ref().map_or(0, |known| known.file_size),
                ..MediaFingerprint::default()
            },
            scan_reason: ScanReason::UserRequested,
        };
        let said = Said::of_film_name(Path::new(path), true);
        let decision = Decision::new(
            library,
            Subject::Film,
            path,
            said.unwrap_or_default(),
            &Choice::known(tmdb_id, How::Id),
        );
        let known = self.media_refs.get_movie_by_tmdb_id(library, tmdb_id);
        if let Some(film) = known.await? {
            let command = job.into();
            return self.join_movie(command, decision, film, metadata).await;
        }
        self.settle_movie(job.into(), decision, Some(tmdb_id), metadata, false)
            .await
    }

    /// Adds a file to a film that this library has already. Nobody asks TMDB
    /// about it again, because a question without an answer would cost what is
    /// known.
    async fn join_movie(
        &self,
        mut command: MetadataCommand,
        mut decision: Decision,
        mut film: MovieReference,
        metadata: Option<MediaFileMetadata>,
    ) -> Result<MediaReadyForIndex> {
        let library = command.analyzed.library_id;
        let path = command.analyzed.path_norm.clone();
        let id = MediaID::Movie(film.id);
        film.file = file_at(id, &path, library, true, metadata.as_ref())?;
        film.file.id = self.media_refs.id_for(CatalogKey::File(&path)).await?;
        let media_id = self.media_refs.join_movie_reference(&film).await?;
        decision.recall(&*self.matches).await?;
        decision.settle(film.id.to_uuid(), &(&film.details).into());
        self.keep(&decision).await;
        self.media_files_write
            .mark_available_with_fingerprint(
                library,
                &path,
                &command.analyzed.fingerprint,
            )
            .await?;
        command.analyzed.analysis.tmdb_id_hint = Some(film.tmdb_id);
        if let AnalyzeScanHierarchy::Movie(hierarchy) =
            &mut command.analyzed.hierarchy
        {
            hierarchy.movie_id = Some(film.id);
        }
        Ok(MediaReadyForIndex {
            library_id: library,
            media_id,
            variant: command.analyzed.variant,
            hierarchy: command.analyzed.hierarchy.clone(),
            node: command.analyzed.node.clone(),
            normalized_title: Some(film.title.to_string()),
            analyzed: command.analyzed,
            prepared_at: Utc::now(),
            image_jobs: Vec::new(),
        })
    }

    /// Stores an episode that another system has, and its series if this
    /// library does not have it yet. `root` is the made-up folder of the
    /// series.
    pub async fn store_remote_episode(
        &self,
        library: LibraryId,
        root: &str,
        path: &str,
        series: u64,
        (season, episode): (u16, u16),
        title: Option<String>,
        metadata: Option<MediaFileMetadata>,
    ) -> Result<MediaReadyForIndex> {
        let known = async || {
            self.media_refs.get_series_by_tmdb_id(library, series).await
        };
        let series = match known().await? {
            Some(series) => series,
            None => {
                let new = self.build_series_reference(library, series).await?;
                self.media_refs.store_series_reference(&new).await?;
                self.image_service
                    .prewarm_card_backdrop(new.details.primary_backdrop_iid);
                known().await?.unwrap_or(new)
            }
        };
        let address = EpisodeAddress::Numbered {
            season,
            first: episode,
            last: episode,
        };
        let job = MetadataEnrichJob {
            library_id: library,
            media_id: MediaID::Episode(EpisodeID::new()),
            variant: VideoMediaType::Episode,
            hierarchy: AnalyzeScanHierarchy::Episode(EpisodeScanHierarchy {
                series_root_path: SeriesRootPath::try_from(root.to_owned())?,
                series: SeriesLink::Resolved(SeriesRef {
                    id: series.id,
                    slug: None,
                    title: Some(series.title.to_string()),
                }),
                season: SeasonLink::Number(season),
                episode: EpisodeLink::Hint(EpisodeHint {
                    number: episode,
                    title,
                    address: Some(address),
                    sidecar: None,
                }),
                additional_episodes: Vec::new(),
            }),
            node: ScanNodeKind::EpisodeFile,
            path_norm: path.to_owned(),
            fingerprint: MediaFingerprint {
                size: metadata.as_ref().map_or(0, |known| known.file_size),
                ..MediaFingerprint::default()
            },
            scan_reason: ScanReason::UserRequested,
        };
        self.enrich_episode(job.into()).await
    }

    /// Gives the folder of a series the title that somebody chose for it. This
    /// is for a folder that has another title in the library.
    pub async fn retitle_series(
        &self,
        library_id: LibraryId,
        root: &SeriesRootPath,
        hint: &SeriesHint,
    ) -> Result<MediaReadyForIndex> {
        let subject = Subject::Series;
        let folder = root.as_str();
        let chosen = self.matches.chosen(library_id, subject, folder).await?;
        let tmdb_id = chosen.ok_or_else(|| {
            MediaError::Conflict("nobody chose a title for this folder".into())
        })?;
        let known = self
            .media_refs
            .get_series_by_tmdb_id(library_id, tmdb_id)
            .await?;
        let series = match known {
            Some(series) => series,
            None => self.build_series_reference(library_id, tmdb_id).await?,
        };
        let mut seasons = Vec::new();
        let numbers = self
            .media_refs
            .seasons_in_folder(library_id, folder)
            .await?;
        for number in numbers {
            seasons.extend(self.find_season(&series, number).await?);
        }
        let found = FoundSeries {
            folder,
            series: &series,
            seasons: &seasons,
        };
        let id = self.media_refs.retitle_series(&found).await?;
        self.image_service
            .prewarm_card_backdrop(series.details.primary_backdrop_iid);
        let said = self.said_of_series(root, hint, true).await;
        let choice = Choice::known(tmdb_id, How::Correction);
        let mut decision = Decision::new(
            library_id,
            subject,
            folder,
            said.unwrap_or_default(),
            &choice,
        );
        decision.settle(id.to_uuid(), &About::from(&series.details));
        self.keep(&decision).await;
        let title = series.title.as_str().to_string();
        Ok(ready_series(library_id, root, id, None, title, tmdb_id))
    }

    /// A season and what TMDB lists about each of its episodes. A scan finds
    /// out the rest.
    async fn find_season(
        &self,
        series: &Series,
        number: u16,
    ) -> Result<Option<FoundSeason>> {
        let tmdb_id = series.tmdb_id;
        let season = match self.tmdb.get_season(tmdb_id, number, None).await {
            Ok(season) => season,
            Err(ProviderError::NotFound) => return Ok(None),
            Err(error) => {
                return Err(MediaError::Internal(format!(
                    "Failed to fetch season {number} for series {tmdb_id}: \
                     {error}"
                )));
            }
        };
        let mut episodes: Vec<_> =
            season.episodes.iter().map(Self::episode_details).collect();
        self.store_stills(&mut episodes).await?;
        let season = self
            .build_season_reference(series.library_id, series, number, season)
            .await?;
        Ok(Some(FoundSeason {
            details: season.details,
            episodes,
        }))
    }

    /// Registers the pictures of episodes, so that they can be shown.
    async fn store_stills(
        &self,
        episodes: &mut [EpisodeDetails],
    ) -> Result<()> {
        let mut pictured = Vec::new();
        let mut stills = Vec::new();
        let paths: Vec<_> = episodes
            .iter()
            .map(|episode| episode.still_path.clone().unwrap_or_default())
            .collect();
        for (at, path) in paths.iter().enumerate() {
            let path = path.trim();
            if path.is_empty() {
                continue;
            }
            pictured.push(at);
            stills.push(VarInput {
                media_id: Uuid::now_v7(),
                media_type: ImageMediaType::Episode,
                tmdb_path: path,
                imz: ImageSize::thumbnail(),
                width: 0,
                height: 0,
                lang: "",
                v_avg: 0.0,
                v_cnt: 0,
                is_primary: true,
            });
        }
        let images = &self.image_service.images;
        let stored = images.upsert_variants(&stills).await?;
        for (at, still) in pictured.into_iter().zip(stored) {
            episodes[at].primary_still_iid = Some(still.iid);
        }
        Ok(())
    }

    fn extract_technical_metadata(
        analysis: &crate::domain::scan::actors::analyze::AnalysisContext,
    ) -> Option<MediaFileMetadata> {
        analysis.technical.clone()
    }

    async fn enrich_series(
        &self,
        command: MetadataCommand,
    ) -> Result<MediaReadyForIndex> {
        let series_id = match command.job.media_id {
            MediaID::Series(id) => id,
            _ => {
                return Err(MediaError::InvalidMedia(
                    "series enrich requires series media id".into(),
                ));
            }
        };

        let series_ref =
            self.media_refs.get_series_reference(&series_id).await?;
        let AnalyzeScanHierarchy::Series(mut hierarchy) =
            command.job.hierarchy.clone()
        else {
            return Err(MediaError::InvalidMedia(
                "series enrich requires series scan hierarchy".into(),
            ));
        };

        hierarchy.series = SeriesLink::Resolved(SeriesRef {
            id: series_ref.id,
            slug: None,
            title: Some(series_ref.title.as_str().to_string()),
        });

        self.image_service
            .prewarm_card_backdrop(series_ref.details.primary_backdrop_iid);

        Ok(MediaReadyForIndex {
            library_id: command.job.library_id,
            media_id: command.job.media_id,
            variant: command.job.variant,
            hierarchy: AnalyzeScanHierarchy::Series(hierarchy),
            node: command.job.node.clone(),
            normalized_title: Some(series_ref.title.as_str().to_string()),
            analyzed: command.analyzed,
            prepared_at: Utc::now(),
            image_jobs: vec![],
        })
    }

    fn derive_episode_info(
        metadata: Option<&MediaFileMetadata>,
        path: &Path,
        hierarchy: &crate::domain::scan::orchestration::context::EpisodeScanHierarchy,
    ) -> Option<EpisodeContextInfo> {
        let hint = match &hierarchy.episode {
            EpisodeLink::Hint(hint) => Some(hint),
            EpisodeLink::Resolved(_) => None,
        };
        let address = hint
            .and_then(|hint| hint.address)
            .or_else(|| EpisodeAddress::from_path(path))?;
        let parsed = match metadata.and_then(|meta| meta.parsed_info.as_ref()) {
            Some(ParsedMediaInfo::Episode(info)) => Some(info),
            _ => None,
        };
        Some(EpisodeContextInfo {
            series: SeriesFolderClues::from_path(path).merge_metadata(
                parsed.map(|info| info.show_name.as_str()),
                None,
            ),
            season_number: 0,
            episode_number: 0,
            episode_title: hint
                .and_then(|hint| hint.title.clone())
                .or_else(|| parsed.and_then(|info| info.episode_title.clone()))
                .or_else(|| TvParser::extract_episode_title(path)),
            address,
        })
    }

    async fn explicit_episode_coordinate(
        &self,
        series_id: u64,
        sidecar: &super::episode_evidence::EpisodeSidecar,
    ) -> Result<super::episode_catalog::EpisodeCoordinate> {
        use super::episode_catalog::EpisodeCoordinate;
        let mut matches = Vec::new();
        if let Some(id) = sidecar.tmdb_id {
            let index = self
                .tmdb
                .get_episode_index(series_id)
                .await
                .map_err(episode_catalog_error)?;
            let mut entries = index.iter().filter(|entry| entry.id == id);
            let entry = entries.next().ok_or_else(|| {
                MediaError::Conflict("episode_identity_conflict".into())
            })?;
            if entries.next().is_some() {
                return Err(MediaError::Conflict(
                    "episode_identity_conflict".into(),
                ));
            }
            matches.push(EpisodeCoordinate::from_entry(entry));
        }
        for (id, source) in [
            (sidecar.imdb_id.clone(), "imdb_id"),
            (sidecar.tvdb_id.map(|id| id.to_string()), "tvdb_id"),
        ] {
            if let Some(id) = id {
                let entry = self
                    .tmdb
                    .find_episode_external_id(series_id, &id, source)
                    .await
                    .map_err(episode_catalog_error)?;
                matches.push(EpisodeCoordinate::from_entry(&entry));
            }
        }
        let first = matches.first().copied().ok_or_else(|| {
            MediaError::NotFound("episode_address_not_found".into())
        })?;
        if matches.iter().any(|item| *item != first) {
            return Err(MediaError::Conflict(
                "episode_identity_conflict".into(),
            ));
        }
        Ok(first)
    }

    async fn tvdb_episode_coordinates(
        &self,
        series: &Series,
        order: &str,
        info: &EpisodeContextInfo,
    ) -> Result<Vec<super::episode_catalog::EpisodeCoordinate>> {
        use super::episode_catalog::{EpisodeCoordinate, date_match};
        let id = series.details.external_ids.tvdb_id.ok_or_else(|| {
            MediaError::NotFound("episode_address_not_found".into())
        })?;
        let season = match info.address {
            EpisodeAddress::Numbered { season, .. } => Some(season),
            _ => None,
        };
        let filters = match info.address {
            EpisodeAddress::Numbered { season, .. } if order != "absolute" => {
                vec![("season", season.to_string())]
            }
            EpisodeAddress::Absolute { number } if order == "absolute" => {
                vec![("episodeNumber", number.to_string())]
            }
            EpisodeAddress::AirDate { date } => {
                vec![("airDate", date.to_string())]
            }
            _ => Vec::new(),
        };
        let entries = self
            .tmdb
            .get_tvdb_episodes(id, order, &filters)
            .await
            .map_err(episode_catalog_error)?;
        let numbers = match info.address {
            EpisodeAddress::Numbered { first, last, .. } => Some((first, last)),
            EpisodeAddress::Absolute { number } if order == "absolute" => {
                Some((number, number))
            }
            EpisodeAddress::AirDate { .. } => None,
            _ => {
                return Err(MediaError::InvalidMedia(
                    "episode_absolute_order_required".into(),
                ));
            }
        };
        let mut tvdb_ids = Vec::new();
        if let Some((first, last)) = numbers {
            let range =
                EpisodeAddress::numbers(first, last).ok_or_else(|| {
                    MediaError::InvalidMedia("invalid_episode_range".into())
                })?;
            for number in range {
                let mut candidates = entries.iter().filter(|entry| {
                    entry.episode_number == number
                        && season.is_none_or(|season| {
                            order == "absolute" || entry.season_number == season
                        })
                });
                let first = candidates.next().ok_or_else(|| {
                    MediaError::NotFound("episode_address_not_found".into())
                })?;
                if candidates.next().is_some() {
                    return Err(MediaError::Conflict(
                        "episode_address_ambiguous".into(),
                    ));
                }
                tvdb_ids.push(first.id);
            }
        } else if let EpisodeAddress::AirDate { date } = info.address {
            let selected = date_match(
                &entries,
                date,
                info.episode_title.as_deref(),
                None,
            )?;
            tvdb_ids.extend(selected.tmdb_id);
        }
        let mut results = Vec::new();
        for tvdb_id in tvdb_ids {
            let entry = self
                .tmdb
                .find_episode_external_id(
                    series.tmdb_id,
                    &tvdb_id.to_string(),
                    "tvdb_id",
                )
                .await
                .map_err(episode_catalog_error)?;
            let candidate = EpisodeCoordinate::from_entry(&entry);
            if results.contains(&candidate) {
                return Err(MediaError::Conflict(
                    "episode_address_ambiguous".into(),
                ));
            }
            results.push(candidate);
        }
        Ok(results)
    }

    async fn episode_coordinates(
        &self,
        series: &Series,
        info: &EpisodeContextInfo,
        hierarchy: &crate::domain::scan::orchestration::context::EpisodeScanHierarchy,
        path: &Path,
        order: &super::episode_catalog::EpisodeOrder,
    ) -> Result<Vec<super::episode_catalog::EpisodeCoordinate>> {
        use super::episode_catalog::{
            EpisodeOrder, date_match, numbered_range,
        };
        if let EpisodeLink::Hint(hint) = &hierarchy.episode
            && let Some(sidecar) = &hint.sidecar
            && let Some(id) = sidecar.season_tmdb_id
        {
            let show = self
                .tmdb
                .get_series(series.tmdb_id, None)
                .await
                .map_err(episode_catalog_error)?;
            let valid = show.seasons.iter().any(|season| {
                season.inner.id == id
                    && (*order != EpisodeOrder::Aired
                        || sidecar.directory_season.is_none_or(|number| {
                            season.inner.season_number == u64::from(number)
                        }))
            });
            if !valid {
                return Err(MediaError::Conflict(
                    "episode_identity_conflict".into(),
                ));
            }
        }
        if let EpisodeLink::Hint(hint) = &hierarchy.episode
            && let Some(sidecar) = &hint.sidecar
            && sidecar.local_key.is_some()
        {
            if let EpisodeAddress::Numbered {
                season: 0,
                first,
                last,
            } = info.address
                && first == last
                && (1000..=i16::MAX as u16).contains(&first)
                && !sidecar.has_catalog_id()
            {
                return Ok(vec![super::episode_catalog::EpisodeCoordinate {
                    season: 0,
                    number: first,
                    tmdb_id: Some(0),
                }]);
            }
            return Err(MediaError::InvalidMedia(
                "local_episode_requires_special_address".into(),
            ));
        }
        let root = Path::new(hierarchy.series_root_path.as_str());
        let group = if let EpisodeOrder::TmdbGroup(id) = order {
            Some(
                self.tmdb
                    .get_alternate_episode_index(series.tmdb_id, id)
                    .await
                    .map_err(episode_catalog_error)?,
            )
        } else {
            None
        };
        let sidecar = match &hierarchy.episode {
            EpisodeLink::Hint(hint) => hint.sidecar.as_ref(),
            EpisodeLink::Resolved(_) => None,
        };
        let explicit = if let Some(sidecar) =
            sidecar.filter(|sidecar| sidecar.has_catalog_id())
        {
            Some(
                self.explicit_episode_coordinate(series.tmdb_id, sidecar)
                    .await?,
            )
        } else {
            None
        };
        let mut coordinates = match (order, info.address) {
            (_, EpisodeAddress::InvalidRange) => {
                Err(MediaError::InvalidMedia("invalid_episode_range".into()))
            }
            (EpisodeOrder::Tvdb(order), address)
                if !matches!(address, EpisodeAddress::ExplicitIdentity) =>
            {
                self.tvdb_episode_coordinates(series, order, info).await
            }
            (_, EpisodeAddress::ExplicitIdentity) => {
                Ok(vec![explicit.ok_or_else(|| {
                    MediaError::NotFound("episode_address_not_found".into())
                })?])
            }
            (
                _,
                EpisodeAddress::Numbered {
                    season: 0,
                    first,
                    last,
                },
            ) => numbered_range(0, first, last, None),
            (
                _,
                EpisodeAddress::Numbered {
                    season,
                    first,
                    last,
                },
            ) => numbered_range(season, first, last, group.as_deref()),
            (_, EpisodeAddress::AirDate { date }) => {
                let season = match &hierarchy.season {
                    SeasonLink::Number(number)
                        if path.parent() != Some(root)
                            && *order == EpisodeOrder::Aired =>
                    {
                        Some(*number)
                    }
                    _ => None,
                };
                let index = self
                    .tmdb
                    .get_episode_index(series.tmdb_id)
                    .await
                    .map_err(episode_catalog_error)?;
                Ok(vec![date_match(
                    &index,
                    date,
                    info.episode_title.as_deref(),
                    season,
                )?])
            }
            (_, EpisodeAddress::Absolute { number }) => {
                let index = group
                    .as_deref()
                    .filter(|index| index.keys().all(|(group, _)| *group == 1))
                    .ok_or_else(|| {
                        MediaError::InvalidMedia(
                            "episode_absolute_order_required".into(),
                        )
                    })?;
                numbered_range(1, number, number, Some(index))
            }
        }?;
        if let (Some(explicit), Some(first)) =
            (explicit, coordinates.first_mut())
        {
            if first.season != explicit.season
                || first.number != explicit.number
                || first.tmdb_id.is_some_and(|id| Some(id) != explicit.tmdb_id)
            {
                return Err(MediaError::Conflict(
                    "episode_identity_conflict".into(),
                ));
            }
            *first = explicit;
        }
        Ok(coordinates)
    }

    async fn queue_local_episode_thumbnail(
        &self,
        library_id: LibraryId,
        episode: &mut EpisodeReference,
        jobs: &mut Vec<ImageFetchJob>,
    ) -> Result<()> {
        #[cfg(feature = "demo")]
        if crate::domain::demo::policy()
            .is_some_and(|policy| policy.skip_episode_thumbnails)
            && crate::domain::demo::is_demo_library(&library_id)
        {
            return Ok(());
        }

        let imz = ImageSize::thumbnail();

        let existing = match episode.details.primary_still_iid {
            Some(iid) => self
                .image_service
                .images
                .lookup_variant_by_iid(iid)
                .await?
                .map(|variant| variant.iid),
            None => None,
        };
        let iid = match existing {
            Some(iid) => iid,
            None => {
                self.upsert_local_episode_thumbnail_variant(
                    episode.id.to_uuid(),
                )
                .await?
            }
        };

        jobs.push(ImageFetchJob {
            library_id,
            iid,
            imz,
            priority_hint: ImageFetchPriority::Backdrop,
        });

        episode.details.primary_still_iid = Some(iid);

        Ok(())
    }

    /// Registers the variant for a thumbnail grabbed from the episode file and
    /// returns its id. The id is assigned by the database, so callers must use
    /// the returned value rather than one they minted.
    async fn upsert_local_episode_thumbnail_variant(
        &self,
        episode_id: Uuid,
    ) -> Result<Uuid> {
        let imz = ImageSize::thumbnail();
        let (width, height) = imz.dimensions().ok_or_else(|| {
            MediaError::Internal(
                "Episode thumbnail size requires explicit dimensions".into(),
            )
        })?;

        let tmdb_path = Self::local_episode_thumbnail_path(Uuid::now_v7());

        let variant = self
            .image_service
            .images
            .upsert_variant(&VarInput {
                media_id: episode_id,
                media_type: ImageMediaType::Episode,
                tmdb_path: &tmdb_path,
                imz,
                width: width as i16,
                height: height as i16,
                lang: "",
                v_avg: 0.0,
                v_cnt: 0,
                is_primary: true,
            })
            .await?;

        Ok(variant.iid)
    }

    fn local_episode_thumbnail_path(iid: Uuid) -> String {
        format!("local-ep-{}", iid)
    }

    async fn queue_person_profile_jobs(
        &self,
        library_id: LibraryId,
        cast: &[CastMember],
        jobs: &mut Vec<ImageFetchJob>,
    ) -> Result<()> {
        let mut seen_people = HashSet::new();

        for member in cast {
            if !seen_people.insert(member.id) {
                continue;
            }

            let has_profile_path = member
                .profile_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .is_some();
            if !has_profile_path {
                continue;
            }

            let Some(iid) = member.image_id else {
                warn!("Missing image id for cast member {}", member.id);
                continue;
            };

            if seen_people.len() > 20 {
                break;
            }
            jobs.push(ImageFetchJob {
                library_id,
                iid,
                imz: ImageSize::profile(),
                priority_hint: ImageFetchPriority::Profile,
            });
        }

        Ok(())
    }

    #[allow(dead_code)]
    fn slugify_title(title: &str) -> String {
        let mut slug = String::new();
        for ch in title.trim().chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
            } else if (ch.is_whitespace()
                || matches!(ch, '.' | '_' | '-' | '/' | '\\'))
                && !slug.ends_with('-')
            {
                slug.push('-');
            }
        }
        slug.trim_matches('-').to_string()
    }

    fn handle_movie_release_dates(
        tmdb_id: u64,
        result: std::result::Result<ReleaseDatesResponse, ProviderError>,
    ) -> Option<(
        Option<String>,
        Vec<ContentRating>,
        Vec<ReleaseDatesByCountry>,
    )> {
        match result {
            Ok(data) => {
                let certification = Self::extract_movie_certification(&data);
                let release_dates = Self::map_movie_release_dates(&data);
                let content_ratings = Self::map_movie_content_ratings(&data);
                Some((certification, content_ratings, release_dates))
            }
            Err(err) => {
                warn!(
                    "Failed to fetch movie release dates for {}: {}",
                    tmdb_id, err
                );
                None
            }
        }
    }

    fn release_date_kind_to_i32(kind: &ReleaseDateKind) -> i32 {
        match kind {
            ReleaseDateKind::Premiere => ReleaseDateKind::Premiere as i32,
            ReleaseDateKind::TheatricalLimited => {
                ReleaseDateKind::TheatricalLimited as i32
            }
            ReleaseDateKind::Theatrical => ReleaseDateKind::Theatrical as i32,
            ReleaseDateKind::Digital => ReleaseDateKind::Digital as i32,
            ReleaseDateKind::Physical => ReleaseDateKind::Physical as i32,
            ReleaseDateKind::TV => ReleaseDateKind::TV as i32,
        }
    }

    fn extract_movie_certification(
        data: &ReleaseDatesResponse,
    ) -> Option<String> {
        let preferred = [
            ReleaseDateKind::Theatrical,
            ReleaseDateKind::TheatricalLimited,
            ReleaseDateKind::Digital,
            ReleaseDateKind::Physical,
            ReleaseDateKind::TV,
            ReleaseDateKind::Premiere,
        ];

        let pick_cert =
            |dates: &[tmdb_api::common::release_date::ReleaseDate]| {
                for kind in preferred.iter() {
                    if let Some(cert) = dates
                        .iter()
                        .filter(|rd| &rd.kind == kind)
                        .filter_map(|rd| rd.certification.as_ref())
                        .find(|cert| !cert.trim().is_empty())
                    {
                        return Some(cert.trim().to_string());
                    }
                }
                dates
                    .iter()
                    .filter_map(|rd| rd.certification.as_ref())
                    .find(|cert| !cert.trim().is_empty())
                    .map(|cert| cert.trim().to_string())
            };

        for region in ["US", "GB", "CA", "AU", "NZ", "FR"] {
            if let Some(entry) =
                data.results.iter().find(|r| r.iso_3166_1 == region)
                && let Some(cert) = pick_cert(&entry.release_dates)
            {
                return Some(cert);
            }
        }

        data.results
            .iter()
            .filter_map(|entry| pick_cert(&entry.release_dates))
            .next()
    }

    fn map_movie_release_dates(
        data: &ReleaseDatesResponse,
    ) -> Vec<ReleaseDatesByCountry> {
        data.results
            .iter()
            .map(|entry| ReleaseDatesByCountry {
                iso_3166_1: entry.iso_3166_1.clone(),
                release_dates: entry
                    .release_dates
                    .iter()
                    .map(|rd| ReleaseDateEntry {
                        certification: rd.certification.clone(),
                        release_date: Some(rd.release_date.to_rfc3339()),
                        release_type: Some(Self::release_date_kind_to_i32(
                            &rd.kind,
                        )),
                        note: rd.note.clone(),
                        iso_639_1: rd.iso_639_1.clone(),
                        descriptors: Vec::new(),
                    })
                    .collect(),
            })
            .collect()
    }

    fn map_movie_content_ratings(
        data: &ReleaseDatesResponse,
    ) -> Vec<ContentRating> {
        data.results
            .iter()
            .filter_map(|entry| {
                entry
                    .release_dates
                    .iter()
                    .find_map(|rd| rd.certification.as_ref())
                    .map(|cert| ContentRating {
                        iso_3166_1: entry.iso_3166_1.clone(),
                        rating: Some(cert.clone()),
                        rating_system: None,
                        descriptors: Vec::new(),
                    })
            })
            .collect()
    }

    fn map_movie_keywords(result: &KeywordsResponse) -> Vec<Keyword> {
        result
            .keywords
            .iter()
            .map(|keyword| Keyword {
                id: keyword.id,
                name: keyword.name.clone(),
            })
            .collect()
    }

    fn map_movie_videos(result: &MovieVideosResponse) -> Vec<Video> {
        result
            .results
            .iter()
            .map(|video| Video {
                key: video.key.clone(),
                name: Some(video.name.clone()),
                site: video.site.clone(),
                video_type: Some(video.kind.clone()),
                official: None,
                iso_639_1: Some(video.iso_639_1.clone()),
                iso_3166_1: Some(video.iso_3166_1.clone()),
                published_at: Some(video.published_at.to_rfc3339()),
                size: u32::try_from(video.size).ok(),
            })
            .collect()
    }

    fn map_movie_translations(
        result: &TranslationResponse,
    ) -> Vec<Translation> {
        result
            .translations
            .iter()
            .map(|translation| Translation {
                iso_3166_1: translation.iso_3166_1.clone(),
                iso_639_1: translation.iso_639_1.clone(),
                name: Some(translation.name.clone()),
                english_name: Some(translation.english_name.clone()),
                title: translation.data.title.clone(),
                overview: translation.data.overview.clone(),
                homepage: translation.data.homepage.clone(),
                tagline: None,
            })
            .collect()
    }

    fn map_movie_alternative_titles(
        result: &MovieAltTitleResponse,
    ) -> Vec<AlternativeTitle> {
        let mut seen = HashSet::new();

        result
            .titles
            .iter()
            .filter_map(|title| {
                let iso_trimmed = title.iso_3166_1.trim();
                let iso_3166_1 = if iso_trimmed.is_empty() {
                    None
                } else {
                    Some(iso_trimmed.to_string())
                };

                let title_type =
                    title.kind.as_ref().map(|kind| kind.trim()).and_then(
                        |kind| {
                            if kind.is_empty() {
                                None
                            } else {
                                Some(kind.to_string())
                            }
                        },
                    );

                let title_text = title.title.trim();
                if title_text.is_empty() {
                    return None;
                }

                let key = (
                    iso_3166_1.clone().unwrap_or_default(),
                    title_type.clone().unwrap_or_default(),
                    title_text.to_string(),
                );

                if !seen.insert(key) {
                    return None;
                }

                Some(AlternativeTitle {
                    title: title_text.to_string(),
                    iso_3166_1,
                    title_type,
                })
            })
            .collect()
    }

    fn map_related_movies(
        result: &tmdb_api::common::PaginatedResult<tmdb_api::movie::MovieShort>,
    ) -> Vec<RelatedMediaRef> {
        result
            .results
            .iter()
            .map(|movie| RelatedMediaRef {
                tmdb_id: movie.inner.id,
                title: Some(movie.inner.title.clone()),
            })
            .collect()
    }

    fn map_movie_external_ids(result: &MovieExternalIds) -> ExternalIds {
        ExternalIds {
            imdb_id: result.imdb_id.clone(),
            tvdb_id: None,
            facebook_id: result.facebook_id.clone(),
            instagram_id: result.instagram_id.clone(),
            twitter_id: result.twitter_id.clone(),
            wikidata_id: result.wikidata_id.clone(),
            tiktok_id: None,
            youtube_id: None,
            freebase_id: None,
            freebase_mid: None,
        }
    }

    /// A bounded metadata-only fetch used by authorized discovery refreshes.
    /// Uses the same exact credit converters as ingestion and performs no
    /// artwork download, library discovery, or model inference.
    pub(crate) async fn fetch_rich_discovery_metadata(
        tmdb: &TmdbApiProvider,
        media: crate::infra::media::providers::tmdb_api_provider::Media,
        id: u64,
        language: Option<&str>,
    ) -> std::result::Result<serde_json::Value, ProviderError> {
        use crate::infra::media::providers::tmdb_api_provider::Media;
        let mut coverage = Vec::new();
        let payload = match media {
            Media::Movie => {
                let base = tmdb.get_movie(id, language).await?;
                if base.inner.id != id {
                    return Err(ProviderError::ParseError(
                        "TMDB movie identity mismatch".into(),
                    ));
                }
                let (credits, keywords, dates, external) = tokio::join!(
                    tmdb.get_movie_credits(id, language),
                    tmdb.get_movie_keywords(id),
                    tmdb.get_movie_release_dates(id),
                    tmdb.get_movie_external_ids(id),
                );
                Self::mark_coverage(
                    &mut coverage,
                    &[
                        "title",
                        "overview",
                        "release_date",
                        "runtime",
                        "genres",
                        "companies",
                        "countries",
                        "languages",
                        "original_language",
                        "collection",
                        "ratings",
                        "status",
                    ],
                    "movie",
                );
                if credits.as_ref().is_ok_and(|c| c.id == id) {
                    Self::mark_coverage(
                        &mut coverage,
                        &["cast", "crew"],
                        "movie",
                    );
                }
                if keywords.is_ok() {
                    Self::mark_coverage(&mut coverage, &["keywords"], "movie");
                }
                if dates.is_ok() {
                    Self::mark_coverage(
                        &mut coverage,
                        &["release_dates", "certification", "content_ratings"],
                        "movie",
                    );
                }
                if external.is_ok() {
                    Self::mark_coverage(
                        &mut coverage,
                        &["external_ids"],
                        "movie",
                    );
                }
                let credits = credits.ok().filter(|c| c.id == id);
                let (certification, content_ratings, release_dates) =
                    Self::handle_movie_release_dates(id, dates)
                        .unwrap_or_default();
                let details = EnhancedMovieDetails {
                    metadata_coverage: coverage,
                    original_language: Some(
                        base.inner.original_language.clone(),
                    ),
                    id,
                    title: base.inner.title.clone(),
                    original_title: Some(base.inner.original_title.clone()),
                    overview: Some(base.inner.overview.clone()),
                    release_date: base
                        .inner
                        .release_date
                        .map(|d| d.to_string()),
                    runtime: base.runtime.map(|v| v as u32),
                    vote_average: Some(base.inner.vote_average as f32),
                    vote_count: Some(base.inner.vote_count as u32),
                    popularity: Some(base.inner.popularity as f32),
                    content_rating: certification,
                    content_ratings,
                    release_dates,
                    genres: base
                        .genres
                        .iter()
                        .map(|g| GenreInfo {
                            id: g.id,
                            name: g.name.clone(),
                        })
                        .collect(),
                    spoken_languages: base
                        .spoken_languages
                        .iter()
                        .map(|l| SpokenLanguage {
                            iso_639_1: Some(l.iso_639_1.clone()),
                            name: l.name.clone(),
                        })
                        .collect(),
                    production_companies: base
                        .production_companies
                        .iter()
                        .map(|c| ProductionCompany {
                            id: c.id,
                            name: c.name.clone(),
                            origin_country: c.origin_country.clone(),
                        })
                        .collect(),
                    production_countries: base
                        .production_countries
                        .iter()
                        .map(|c| ProductionCountry {
                            iso_3166_1: c.iso_3166_1.clone(),
                            name: c.name.clone(),
                        })
                        .collect(),
                    homepage: base.homepage.clone(),
                    status: Some(format!("{:?}", base.status)),
                    tagline: base.tagline.clone(),
                    budget: Some(base.budget),
                    revenue: Some(base.revenue),
                    poster_path: base.inner.poster_path.clone(),
                    backdrop_path: base.inner.backdrop_path.clone(),
                    logo_path: None,
                    primary_poster_iid: None,
                    primary_backdrop_iid: None,
                    images: MediaImages::default(),
                    cast: credits
                        .as_ref()
                        .map(Self::map_cast)
                        .unwrap_or_default(),
                    crew: credits
                        .as_ref()
                        .map(Self::map_crew)
                        .unwrap_or_default(),
                    videos: Vec::new(),
                    keywords: keywords
                        .as_ref()
                        .map(Self::map_movie_keywords)
                        .unwrap_or_default(),
                    external_ids: external
                        .as_ref()
                        .map(Self::map_movie_external_ids)
                        .unwrap_or_default(),
                    alternative_titles: Vec::new(),
                    translations: Vec::new(),
                    collection: base.belongs_to_collection.as_ref().map(|c| {
                        CollectionInfo {
                            id: c.id,
                            name: c.name.clone(),
                            poster_path: c.poster_path.clone(),
                            backdrop_path: c.backdrop_path.clone(),
                        }
                    }),
                    recommendations: Vec::new(),
                    similar: Vec::new(),
                };
                serde_json::to_value(details)
            }
            Media::Series => {
                let base = tmdb.get_series(id, language).await?;
                if base.inner.id != id {
                    return Err(ProviderError::ParseError(
                        "TMDB series identity mismatch".into(),
                    ));
                }
                let (credits, keywords, ratings, external) = tokio::join!(
                    tmdb.get_series_credits(id, language),
                    tmdb.get_series_keywords(id),
                    tmdb.get_tv_content_ratings(id),
                    tmdb.get_series_external_ids(id)
                );
                Self::mark_coverage(
                    &mut coverage,
                    &[
                        "title",
                        "overview",
                        "series_dates",
                        "origin_countries",
                        "in_production",
                        "episode_run_time",
                        "runtime",
                        "genres",
                        "companies",
                        "countries",
                        "languages",
                        "original_language",
                        "ratings",
                        "status",
                        "networks",
                    ],
                    "series",
                );
                if credits.as_ref().is_ok_and(|c| c.id == id) {
                    Self::mark_coverage(
                        &mut coverage,
                        &["cast", "crew"],
                        "series_aggregate",
                    );
                }
                if keywords.is_ok() {
                    Self::mark_coverage(&mut coverage, &["keywords"], "series");
                }
                if ratings.is_ok() {
                    Self::mark_coverage(
                        &mut coverage,
                        &["content_ratings", "certification"],
                        "series",
                    );
                }
                if external.is_ok() {
                    Self::mark_coverage(
                        &mut coverage,
                        &["external_ids"],
                        "series",
                    );
                }
                let credits = credits.ok().filter(|c| c.id == id);
                let (content_rating, content_ratings) = ratings
                    .as_ref()
                    .map(|r| {
                        (
                            Self::extract_series_content_rating(r),
                            Self::map_series_content_ratings(r),
                        )
                    })
                    .unwrap_or_default();
                let details = EnhancedSeriesDetails {
                    metadata_coverage: coverage,
                    original_language: Some(
                        base.inner.original_language.clone(),
                    ),
                    episode_run_time: base
                        .episode_run_time
                        .iter()
                        .map(|v| (*v).min(u32::MAX as u64) as u32)
                        .collect(),
                    id,
                    name: base.inner.name.clone(),
                    original_name: Some(base.inner.original_name.clone()),
                    overview: base.inner.overview.clone(),
                    first_air_date: base
                        .inner
                        .first_air_date
                        .map(|d| d.to_string()),
                    last_air_date: base.last_air_date.map(|d| d.to_string()),
                    number_of_seasons: Some(base.number_of_seasons as u16),
                    number_of_episodes: base
                        .number_of_episodes
                        .map(|n| n as u16),
                    available_seasons: None,
                    available_episodes: None,
                    vote_average: Some(base.inner.vote_average as f32),
                    vote_count: Some(base.inner.vote_count as u32),
                    popularity: Some(base.inner.popularity as f32),
                    content_rating,
                    content_ratings,
                    release_dates: Vec::new(),
                    genres: base
                        .genres
                        .iter()
                        .map(|g| GenreInfo {
                            id: g.id,
                            name: g.name.clone(),
                        })
                        .collect(),
                    networks: base
                        .networks
                        .iter()
                        .map(|n| NetworkInfo {
                            id: n.id,
                            name: n.name.clone(),
                            origin_country: n.origin_country.clone(),
                        })
                        .collect(),
                    origin_countries: base.inner.origin_country.clone(),
                    spoken_languages: base
                        .spoken_languages
                        .iter()
                        .map(|l| SpokenLanguage {
                            iso_639_1: Some(l.iso_639_1.clone()),
                            name: l.name.clone(),
                        })
                        .collect(),
                    production_companies: base
                        .production_companies
                        .iter()
                        .map(|c| ProductionCompany {
                            id: c.id,
                            name: c.name.clone(),
                            origin_country: c.origin_country.clone(),
                        })
                        .collect(),
                    production_countries: base
                        .production_countries
                        .iter()
                        .map(|c| ProductionCountry {
                            iso_3166_1: c.iso_3166_1.clone(),
                            name: c.name.clone(),
                        })
                        .collect(),
                    homepage: (!base.homepage.is_empty())
                        .then_some(base.homepage.clone()),
                    status: Some(base.status.clone()),
                    tagline: base.tagline.clone(),
                    in_production: Some(base.in_production),
                    poster_path: base.inner.poster_path.clone(),
                    backdrop_path: base.inner.backdrop_path.clone(),
                    logo_path: None,
                    primary_poster_iid: None,
                    primary_backdrop_iid: None,
                    images: MediaImages::default(),
                    cast: credits
                        .as_ref()
                        .map(Self::map_series_cast)
                        .unwrap_or_default(),
                    crew: credits
                        .as_ref()
                        .map(Self::map_series_crew)
                        .unwrap_or_default(),
                    videos: Vec::new(),
                    keywords: keywords.unwrap_or_default(),
                    external_ids: external.unwrap_or_default(),
                    alternative_titles: Vec::new(),
                    translations: Vec::new(),
                    episode_groups: Vec::new(),
                    recommendations: Vec::new(),
                    similar: Vec::new(),
                };
                serde_json::to_value(details)
            }
        };
        payload.map_err(|e| ProviderError::ParseError(e.to_string()))
    }

    pub(crate) async fn fetch_rich_episode_metadata(
        tmdb: &TmdbApiProvider,
        series_id: u64,
        season: u16,
        episode: u16,
        language: Option<&str>,
    ) -> std::result::Result<serde_json::Value, ProviderError> {
        let base = tmdb
            .get_episode(series_id, season, episode, language)
            .await?;
        if base.inner.season_number != u64::from(season)
            || base.inner.episode_number != u64::from(episode)
        {
            return Err(ProviderError::ParseError(
                "TMDB episode scope mismatch".into(),
            ));
        }
        let mut coverage = Vec::new();
        Self::mark_coverage(
            &mut coverage,
            &["title", "overview", "episode_dates", "runtime", "ratings"],
            "episode",
        );
        let credits = tmdb
            .get_episode_credits(series_id, season, episode, language)
            .await
            .ok()
            .filter(|c| c.id == base.inner.id);
        if credits.is_some() {
            Self::mark_coverage(&mut coverage, &["cast", "crew"], "episode");
            Self::mark_coverage(
                &mut coverage,
                &["guest_stars"],
                "episode_guest",
            );
        }
        let details = EpisodeDetails {
            id: base.inner.id,
            episode_number: episode,
            season_number: season,
            name: base.inner.name.clone(),
            overview: base.inner.overview.clone(),
            air_date: base.inner.air_date.map(|d| d.to_string()),
            runtime: base.inner.runtime,
            still_path: base.inner.still_path.clone(),
            primary_still_iid: None,
            vote_average: Some(base.inner.vote_average as f32),
            vote_count: Some(base.inner.vote_count as u32),
            production_code: (!base.inner.production_code.is_empty())
                .then_some(base.inner.production_code.clone()),
            external_ids: ExternalIds::default(),
            images: MediaImages::default(),
            videos: Vec::new(),
            keywords: Vec::new(),
            translations: Vec::new(),
            content_ratings: Vec::new(),
            cast: credits
                .as_ref()
                .map(|c| Self::map_episode_cast(&c.cast))
                .unwrap_or_default(),
            guest_stars: credits
                .as_ref()
                .map(|c| Self::map_episode_cast(&c.guest_stars))
                .unwrap_or_default(),
            crew: credits
                .as_ref()
                .map(|c| Self::map_episode_crew(&c.crew))
                .unwrap_or_default(),
            metadata_coverage: coverage,
        };
        serde_json::to_value(details)
            .map_err(|e| ProviderError::ParseError(e.to_string()))
    }

    fn mark_coverage(
        coverage: &mut Vec<ferrex_model::details::MetadataCoverage>,
        fields: &[&str],
        scope: &str,
    ) {
        let fetched_at = Utc::now().timestamp();
        coverage.extend(fields.iter().map(|field| {
            ferrex_model::details::MetadataCoverage {
                field: (*field).into(),
                scope: scope.into(),
                fetched_at,
            }
        }));
    }

    fn map_cast(credits: &GetMovieCreditsResponse) -> Vec<CastMember> {
        let mut next_slot: u32 = 0;
        credits
            .cast
            .iter()
            .map(|c| {
                let slot = if c.person.profile_path.is_some() {
                    let assigned = next_slot;
                    next_slot = next_slot.saturating_add(1);
                    assigned
                } else {
                    u32::MAX
                };

                CastMember {
                    episode_count: None,
                    total_episode_count: None,
                    id: c.person.id,
                    person_id: None,
                    credit_id: Some(c.credit.credit_id.clone()),
                    cast_id: Some(c.cast_id),
                    name: c.person.name.clone(),
                    original_name: Some(c.credit.original_name.clone()),
                    character: c.character.clone(),
                    profile_path: c.person.profile_path.clone(),
                    order: c.order as u32,
                    gender: c.person.gender.map(|g| g as u8),
                    known_for_department: c.credit.known_for_department.clone(),
                    adult: Some(c.credit.adult),
                    popularity: Some(c.credit.popularity as f32),
                    also_known_as: Vec::new(),
                    external_ids: PersonExternalIds::default(),
                    image_slot: slot,
                    image_id: None,
                }
            })
            .collect()
    }

    fn map_crew(credits: &GetMovieCreditsResponse) -> Vec<CrewMember> {
        credits
            .crew
            .iter()
            .map(|c| CrewMember {
                episode_count: None,
                total_episode_count: None,
                id: c.person.id,
                person_id: None,
                credit_id: Some(c.credit.credit_id.clone()),
                name: c.person.name.clone(),
                job: c.job.clone(),
                department: c.department.clone(),
                profile_path: c.person.profile_path.clone(),
                gender: c.person.gender.map(|g| g as u8),
                known_for_department: c.credit.known_for_department.clone(),
                adult: Some(c.credit.adult),
                popularity: Some(c.credit.popularity as f32),
                original_name: Some(c.credit.original_name.clone()),
                also_known_as: Vec::new(),
                external_ids: PersonExternalIds::default(),
                profile_iid: None,
            })
            .collect()
    }

    fn extract_series_content_rating(
        data: &SeriesContentRatingResponse,
    ) -> Option<String> {
        let preferred_regions = ["US", "GB", "CA", "AU", "NZ", "FR"];
        for region in preferred_regions {
            if let Some(entry) =
                data.results.iter().find(|r| r.iso_3166_1 == region)
                && !entry.rating.trim().is_empty()
            {
                return Some(entry.rating.trim().to_string());
            }
        }

        data.results
            .iter()
            .find(|entry| !entry.rating.trim().is_empty())
            .map(|entry| entry.rating.trim().to_string())
    }

    fn map_series_content_ratings(
        data: &SeriesContentRatingResponse,
    ) -> Vec<ContentRating> {
        let mut ratings = Vec::new();
        let mut index_by_iso = HashMap::new();

        for entry in &data.results {
            let iso = match Self::normalize_region_code(&entry.iso_3166_1) {
                Some(code) => code,
                None => continue,
            };

            let mut candidate = ContentRating {
                iso_3166_1: iso.clone(),
                rating: Self::normalize_rating_value(&entry.rating),
                rating_system: None,
                descriptors: Self::normalize_descriptors(&entry.descriptors),
            };

            if let Some(&idx) = index_by_iso.get(&iso) {
                let existing = ratings
                    .get_mut(idx)
                    .expect("series rating index should be valid");
                if Self::should_replace_rating(existing, &candidate) {
                    Self::merge_descriptors(
                        &mut candidate,
                        &existing.descriptors,
                    );
                    *existing = candidate;
                } else {
                    Self::merge_descriptors(existing, &candidate.descriptors);
                }
            } else {
                index_by_iso.insert(iso, ratings.len());
                ratings.push(candidate);
            }
        }

        ratings
    }

    fn normalize_region_code(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_uppercase())
        }
    }

    fn normalize_rating_value(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        let normalized_value = collapse_whitespace(trimmed);
        let normalized = normalized_value.trim();
        if normalized.is_empty() {
            None
        } else {
            Some(normalized.to_string())
        }
    }

    fn normalize_descriptors(values: &[String]) -> Vec<String> {
        let mut normalized = Vec::new();
        let mut seen = HashSet::new();
        for value in values {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }

            let collapsed = collapse_whitespace(trimmed);
            let candidate = collapsed.trim().to_string();
            if candidate.is_empty() {
                continue;
            }

            if seen.insert(candidate.clone()) {
                normalized.push(candidate);
            }
        }

        normalized
    }

    fn should_replace_rating(
        existing: &ContentRating,
        candidate: &ContentRating,
    ) -> bool {
        match (&existing.rating, &candidate.rating) {
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (None, None) => {
                candidate.descriptors.len() > existing.descriptors.len()
            }
            (Some(existing_value), Some(candidate_value)) => {
                let existing_key = Self::rating_compare_key(existing_value);
                let candidate_key = Self::rating_compare_key(candidate_value);
                if existing_key != candidate_key {
                    return false;
                }

                if candidate_value.len() < existing_value.len() {
                    return true;
                }

                candidate.descriptors.len() > existing.descriptors.len()
            }
        }
    }

    fn merge_descriptors(target: &mut ContentRating, additional: &[String]) {
        if additional.is_empty() {
            return;
        }

        let mut seen = target
            .descriptors
            .iter()
            .cloned()
            .collect::<HashSet<String>>();
        for descriptor in additional {
            if seen.insert(descriptor.clone()) {
                target.descriptors.push(descriptor.clone());
            }
        }
    }

    fn rating_compare_key(value: &str) -> String {
        value
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_uppercase()
    }

    fn map_series_cast(credits: &TVShowAggregateCredits) -> Vec<CastMember> {
        let mut next_slot = 0;
        credits
            .cast
            .iter()
            .flat_map(|c| {
                let slot = if c.inner.profile_path.is_some() {
                    let slot = next_slot;
                    next_slot += 1;
                    slot
                } else {
                    u32::MAX
                };
                c.roles
                    .iter()
                    .map(move |role| CastMember {
                        episode_count: Some(
                            role.episode_count.min(u32::MAX as u64) as u32,
                        ),
                        total_episode_count: Some(
                            c.inner.total_episode_count.min(u32::MAX as u64)
                                as u32,
                        ),
                        id: c.inner.id,
                        person_id: None,
                        credit_id: Some(role.credit_id.clone()),
                        cast_id: None,
                        name: c.inner.name.clone(),
                        original_name: Some(c.inner.original_name.clone()),
                        character: role.character.clone(),
                        profile_path: c.inner.profile_path.clone(),
                        order: c.order as u32,
                        gender: (c.inner.gender != 0)
                            .then_some(c.inner.gender as u8),
                        known_for_department: Some(
                            c.inner.known_for_department.clone(),
                        ),
                        adult: Some(c.inner.adult),
                        popularity: Some(c.inner.popularity as f32),
                        also_known_as: Vec::new(),
                        external_ids: PersonExternalIds::default(),
                        image_slot: slot,
                        image_id: None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn map_series_crew(credits: &TVShowAggregateCredits) -> Vec<CrewMember> {
        credits
            .crew
            .iter()
            .flat_map(|c| {
                c.jobs.iter().map(move |job| CrewMember {
                    episode_count: Some(
                        job.episode_count.min(u32::MAX as u64) as u32
                    ),
                    total_episode_count: Some(
                        c.inner.total_episode_count.min(u32::MAX as u64) as u32,
                    ),
                    id: c.inner.id,
                    person_id: None,
                    credit_id: Some(job.credit_id.clone()),
                    name: c.inner.name.clone(),
                    job: job.job.clone(),
                    department: c.department.clone(),
                    profile_path: c.inner.profile_path.clone(),
                    gender: (c.inner.gender != 0)
                        .then_some(c.inner.gender as u8),
                    known_for_department: Some(
                        c.inner.known_for_department.clone(),
                    ),
                    adult: Some(c.inner.adult),
                    popularity: Some(c.inner.popularity as f32),
                    original_name: Some(c.inner.original_name.clone()),
                    also_known_as: Vec::new(),
                    external_ids: PersonExternalIds::default(),
                    profile_iid: None,
                })
            })
            .collect()
    }

    fn map_episode_cast(
        credits: &[crate::infra::media::providers::tmdb_api_provider::EpisodeCastCredit],
    ) -> Vec<CastMember> {
        credits
            .iter()
            .map(|c| CastMember {
                episode_count: Some(1),
                total_episode_count: None,
                id: c.id,
                person_id: None,
                credit_id: Some(c.credit_id.clone()),
                cast_id: c.cast_id,
                name: c.name.clone(),
                original_name: c.original_name.clone(),
                character: c.character.clone(),
                profile_path: c.profile_path.clone(),
                order: c.order,
                gender: c.gender,
                known_for_department: c.known_for_department.clone(),
                adult: c.adult,
                popularity: c.popularity,
                also_known_as: Vec::new(),
                external_ids: PersonExternalIds::default(),
                image_slot: if c.profile_path.is_some() {
                    c.order
                } else {
                    u32::MAX
                },
                image_id: None,
            })
            .collect()
    }

    fn map_episode_crew(
        credits: &[crate::infra::media::providers::tmdb_api_provider::EpisodeCrewCredit],
    ) -> Vec<CrewMember> {
        credits
            .iter()
            .map(|c| CrewMember {
                episode_count: Some(1),
                total_episode_count: None,
                id: c.id,
                person_id: None,
                credit_id: Some(c.credit_id.clone()),
                name: c.name.clone(),
                job: c.job.clone(),
                department: c.department.clone(),
                profile_path: c.profile_path.clone(),
                gender: c.gender,
                known_for_department: c.known_for_department.clone(),
                adult: c.adult,
                popularity: c.popularity,
                original_name: c.original_name.clone(),
                also_known_as: Vec::new(),
                external_ids: PersonExternalIds::default(),
                profile_iid: None,
            })
            .collect()
    }

    async fn enrich_movie(
        &self,
        command: MetadataCommand,
    ) -> Result<MediaReadyForIndex> {
        let metadata =
            Self::extract_technical_metadata(&command.analyzed.analysis);
        let path = PathBuf::from(&command.analyzed.path_norm);
        let dedicated_folder = command.analyzed.node != ScanNodeKind::MovieFile;
        let library_id = command.analyzed.library_id;
        let subject = Subject::Film;
        let anime_profile = self.anime(library_id).await?;
        let path_norm = command.analyzed.path_norm.as_str();
        let chosen =
            self.matches.chosen(library_id, subject, path_norm).await?;
        let numbers = self.matches.hinted(path_norm).await?;
        let mut said = match Said::of_film(&path, dedicated_folder).await {
            // It no longer matters if a file beside the film makes no sense.
            Err(_) if chosen.is_some() || !numbers.is_empty() => {
                Said::of_film_name(&path, dedicated_folder).unwrap_or_default()
            }
            said => said?,
        };
        said.add_hint(numbers);
        let mut known = None;
        if chosen.is_none() {
            known = self
                .known_movie_tmdb_id(library_id, command.analyzed.media_id)
                .await?;
            if known.is_none() {
                known = self.matches.before(library_id, path_norm).await?;
            }
            if known.is_none() && anime_profile {
                said.anime_film(&path).await?;
            }
        }
        let (decision, provider) = self
            .match_video(
                library_id,
                subject,
                path_norm,
                said,
                chosen,
                known,
                anime_profile,
                None,
            )
            .await?;
        self.settle_movie(command, decision, provider, metadata, anime_profile)
            .await
    }

    /// Stores a film once it is decided which one it is.
    async fn settle_movie(
        &self,
        mut command: MetadataCommand,
        mut decision: Decision,
        provider: Option<u64>,
        metadata: Option<MediaFileMetadata>,
        anime_profile: bool,
    ) -> Result<MediaReadyForIndex> {
        let library_id = command.analyzed.library_id;
        let path = PathBuf::from(&command.analyzed.path_norm);
        let path_norm = command.analyzed.path_norm.as_str();
        let movie_ref = if let Some(tmdb_id) = provider {
            decision.recall(&*self.matches).await?;
            self.build_movie_reference(
                library_id,
                path_norm,
                metadata.as_ref(),
                tmdb_id,
            )
            .await?
        } else {
            self.local_movie(&decision, metadata.as_ref()).await?
        };
        let media_id =
            self.media_refs.store_movie_reference(&movie_ref).await?;
        let movie_id = match media_id {
            MediaID::Movie(id) => id,
            other => {
                return Err(MediaError::Internal(format!(
                    "Expected movie id after movie store, got {:?}",
                    other
                )));
            }
        };
        if provider.is_some() {
            decision.settle(movie_id.to_uuid(), &(&movie_ref.details).into());
        }
        self.keep(&decision).await;
        let stored_movie =
            self.media_refs.get_movie_reference(&movie_id).await?;

        let mut image_jobs = Self::movie_primary_image_jobs(
            library_id,
            movie_ref.details.primary_poster_iid,
        );

        self.image_service
            .prewarm_card_backdrop(stored_movie.details.primary_backdrop_iid);

        self.queue_person_profile_jobs(
            library_id,
            &stored_movie.details.cast,
            &mut image_jobs,
        )
        .await?;

        self.media_files_write
            .mark_available_with_fingerprint(
                library_id,
                &command.analyzed.path_norm,
                &command.analyzed.fingerprint,
            )
            .await?;
        if anime_profile && let Some(profiles) = self.profiles.get() {
            let names = crate::domain::scan::catalog::film_names(&path).await;
            profiles
                .refresh_film_names(
                    library_id,
                    &[(command.analyzed.path_norm.clone(), names)],
                )
                .await?;
        }
        command.analyzed.analysis.tmdb_id_hint = provider;
        let AnalyzeScanHierarchy::Movie(ref mut hierarchy) =
            command.analyzed.hierarchy
        else {
            return Err(MediaError::Internal(
                "tmdb movie enrich requires movie hierarchy".into(),
            ));
        };
        hierarchy.movie_id = Some(movie_id);

        return Ok(MediaReadyForIndex {
            library_id: command.job.library_id,
            media_id,
            variant: command.analyzed.variant,
            hierarchy: command.analyzed.hierarchy.clone(),
            node: command.analyzed.node.clone(),
            normalized_title: Some(movie_ref.title.to_string()),
            analyzed: command.analyzed,
            prepared_at: Utc::now(),
            image_jobs,
        });
    }

    async fn known_movie_tmdb_id(
        &self,
        library_id: LibraryId,
        media_id: MediaID,
    ) -> Result<Option<u64>> {
        match media_id {
            MediaID::Movie(movie_id) => {
                self.media_refs
                    .get_movie_tmdb_id(library_id, &movie_id)
                    .await
            }
            _ => Ok(None),
        }
    }

    fn movie_primary_image_jobs(
        library_id: LibraryId,
        primary_poster_iid: Option<Uuid>,
    ) -> Vec<ImageFetchJob> {
        primary_poster_iid
            .map(|iid| ImageFetchJob {
                library_id,
                iid,
                imz: ImageSize::poster(),
                priority_hint: ImageFetchPriority::Poster,
            })
            .into_iter()
            .collect()
    }

    async fn build_movie_reference(
        &self,
        library_id: LibraryId,
        path_norm: &str,
        metadata: Option<&MediaFileMetadata>,
        tmdb_id: u64,
    ) -> Result<MovieReference> {
        // TODO: Passthrough language and region preference
        let tmdb_details =
            self.tmdb.get_movie(tmdb_id, None).await.map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to fetch movie details: {e}"
                ))
            })?;
        if tmdb_id == 0 || tmdb_details.inner.id != tmdb_id {
            return Err(MediaError::Conflict("media_identity_conflict".into()));
        }

        let (
            release_dates_res,
            keywords_res,
            videos_res,
            translations_res,
            alternative_titles_res,
            recommendations_res,
            similar_res,
            external_ids_res,
            credits_res,
            images_res,
        ) = tokio::join!(
            self.tmdb.get_movie_release_dates(tmdb_id),
            self.tmdb.get_movie_keywords(tmdb_id),
            self.tmdb.get_movie_videos(tmdb_id, None),
            self.tmdb.get_movie_translations(tmdb_id),
            self.tmdb.get_movie_alternative_titles(tmdb_id, None),
            self.tmdb.get_movie_recommendations(tmdb_id, None, None),
            self.tmdb.get_movie_similar(tmdb_id, None, None),
            self.tmdb.get_movie_external_ids(tmdb_id),
            self.tmdb.get_movie_credits(tmdb_id, None),
            self.tmdb.get_movie_images(tmdb_id, None),
        );

        let mut metadata_coverage = Vec::new();
        Self::mark_coverage(
            &mut metadata_coverage,
            &[
                "title",
                "overview",
                "release_date",
                "release_dates",
                "runtime",
                "genres",
                "companies",
                "countries",
                "languages",
                "original_language",
                "collection",
                "ratings",
                "status",
            ],
            "movie",
        );
        // Release/certification endpoint coverage must not be inferred from the basic details response.
        metadata_coverage.retain(|c| c.field != "release_dates");
        if release_dates_res.is_ok() {
            Self::mark_coverage(
                &mut metadata_coverage,
                &["release_dates", "certification", "content_ratings"],
                "movie",
            );
        }
        if keywords_res.is_ok() {
            Self::mark_coverage(&mut metadata_coverage, &["keywords"], "movie");
        }
        if external_ids_res.is_ok() {
            Self::mark_coverage(
                &mut metadata_coverage,
                &["external_ids"],
                "movie",
            );
        }
        if credits_res.is_ok() {
            Self::mark_coverage(
                &mut metadata_coverage,
                &["cast", "crew"],
                "movie",
            );
        }

        let (certification, content_ratings, release_dates_list) =
            Self::handle_movie_release_dates(tmdb_id, release_dates_res)
                .unwrap_or_default();

        let keywords = keywords_res
            .map(|res| Self::map_movie_keywords(&res))
            .unwrap_or_else(|err| {
                warn!(
                    "Failed to fetch movie keywords for {}: {}",
                    tmdb_id, err
                );
                Vec::new()
            });

        let videos = videos_res
            .map(|res| Self::map_movie_videos(&res))
            .unwrap_or_else(|err| {
                warn!("Failed to fetch movie videos for {}: {}", tmdb_id, err);
                Vec::new()
            });

        let translations = translations_res
            .map(|res| Self::map_movie_translations(&res))
            .unwrap_or_else(|err| {
                warn!(
                    "Failed to fetch movie translations for {}: {}",
                    tmdb_id, err
                );
                Vec::new()
            });

        let alternative_titles = alternative_titles_res
            .map(|res| Self::map_movie_alternative_titles(&res))
            .unwrap_or_else(|err| {
                warn!(
                    "Failed to fetch movie alternative titles for {}: {}",
                    tmdb_id, err
                );
                Vec::new()
            });

        let recommendations = recommendations_res
            .map(|res| Self::map_related_movies(&res))
            .unwrap_or_else(|err| {
                warn!(
                    "Failed to fetch movie recommendations for {}: {}",
                    tmdb_id, err
                );
                Vec::new()
            });

        let similar = similar_res
            .map(|res| Self::map_related_movies(&res))
            .unwrap_or_else(|err| {
                warn!(
                    "Failed to fetch similar movies for {}: {}",
                    tmdb_id, err
                );
                Vec::new()
            });

        let external_ids = external_ids_res
            .map(|res| Self::map_movie_external_ids(&res))
            .unwrap_or_else(|err| {
                warn!(
                    "Failed to fetch movie external ids for {}: {}",
                    tmdb_id, err
                );
                ExternalIds::default()
            });

        // let (cast, crew) = credits_res
        //     .map(|res| Self::map_movie_credits(&res))
        //     .unwrap_or_else(|err| {
        //         warn!("Failed to fetch movie credits for {}: {}", tmdb_id, err);
        //         (vec![], vec![])
        //     });

        let credits = credits_res.ok();
        // let images = images_res.ok();

        let genres = tmdb_details
            .genres
            .iter()
            .map(|g| GenreInfo {
                id: g.id,
                name: g.name.clone(),
            })
            .collect::<Vec<_>>();
        let production_companies = tmdb_details
            .production_companies
            .iter()
            .map(|c| ProductionCompany {
                id: c.id,
                name: c.name.clone(),
                origin_country: c.origin_country.clone(),
            })
            .collect::<Vec<_>>();
        let production_countries = tmdb_details
            .production_countries
            .iter()
            .map(|country| ProductionCountry {
                iso_3166_1: country.iso_3166_1.clone(),
                name: country.name.clone(),
            })
            .collect::<Vec<_>>();
        let spoken_languages = tmdb_details
            .spoken_languages
            .iter()
            .map(|lang| SpokenLanguage {
                iso_639_1: Some(lang.iso_639_1.clone()),
                name: lang.name.clone(),
            })
            .collect::<Vec<_>>();

        let allow_zero_length = {
            #[cfg(feature = "demo")]
            {
                crate::domain::demo::allow_zero_length_for(&library_id)
            }
            #[cfg(not(feature = "demo"))]
            {
                false
            }
        };

        let key = CatalogKey::Movie {
            library: library_id,
            tmdb_id,
        };
        let movie_id = MovieID(self.media_refs.id_for(key).await?);

        let mut media_file = file_at(
            MediaID::Movie(movie_id),
            path_norm,
            library_id,
            allow_zero_length,
            metadata,
        )?;
        media_file.id =
            self.media_refs.id_for(CatalogKey::File(path_norm)).await?;
        if let Some(meta) = metadata {
            media_file.media_file_metadata = Some(meta.clone());
        }

        let file_id = media_file.id;

        let mut cast = credits.as_ref().map(Self::map_cast).unwrap_or_default();
        let mut crew = credits.as_ref().map(Self::map_crew).unwrap_or_default();

        // Persist person profile variants so the player can request cast/crew
        // portraits by `tmdb_image_variants.id` directly.
        self.persist_person_profile_variants(&mut cast, &mut crew)
            .await?;

        let mut primary_poster_iid: Option<Uuid> = None;
        let mut primary_backdrop_iid: Option<Uuid> = None;
        match images_res {
            Ok(images) => {
                let variants = self
                    .persist_tmdb_variants_movie(
                        movie_id.to_uuid(),
                        ImageMediaType::Movie,
                        &images,
                    )
                    .await?;
                let inserted = self
                    .image_service
                    .images
                    .upsert_variants(&variants)
                    .await?;

                fn pick_primary_iid(
                    variants: &[crate::database::traits::OriginalImage],
                    kind: fn(&ImageSize) -> bool,
                ) -> Option<Uuid> {
                    use std::cmp::Ordering;
                    variants
                        .iter()
                        .filter(|v| kind(&v.imz))
                        .max_by(|a, b| {
                            a.is_primary
                                .cmp(&b.is_primary)
                                .then_with(|| {
                                    a.vote_cnt.cmp(&b.vote_cnt).then_with(
                                        || {
                                            a.vote_avg
                                                .partial_cmp(&b.vote_avg)
                                                .unwrap_or(Ordering::Equal)
                                        },
                                    )
                                })
                                .then_with(|| {
                                    a.imz
                                        .width()
                                        .unwrap_or(0)
                                        .cmp(&b.imz.width().unwrap_or(0))
                                })
                        })
                        .map(|v| v.iid)
                }

                primary_poster_iid = pick_primary_iid(&inserted, |imz| {
                    matches!(imz, ImageSize::Poster(_))
                });
                primary_backdrop_iid = pick_primary_iid(&inserted, |imz| {
                    matches!(imz, ImageSize::Backdrop(_))
                });
            }
            Err(e) => error!("Movie images fetch failed with error: {:#?}", e),
        }

        if primary_poster_iid.is_none()
            && let Some(path) = tmdb_details
                .inner
                .poster_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
        {
            let variant = self
                .image_service
                .images
                .upsert_variant(&VarInput {
                    media_id: movie_id.to_uuid(),
                    media_type: ImageMediaType::Movie,
                    tmdb_path: path,
                    imz: ImageSize::poster(),
                    width: 0,
                    height: 0,
                    lang: "",
                    v_avg: 0.0,
                    v_cnt: 0,
                    is_primary: true,
                })
                .await?;
            primary_poster_iid = Some(variant.iid);
        }

        if primary_backdrop_iid.is_none()
            && let Some(path) = tmdb_details
                .inner
                .backdrop_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
        {
            let variant = self
                .image_service
                .images
                .upsert_variant(&VarInput {
                    media_id: movie_id.to_uuid(),
                    media_type: ImageMediaType::Movie,
                    tmdb_path: path,
                    imz: ImageSize::backdrop(),
                    width: 0,
                    height: 0,
                    lang: "",
                    v_avg: 0.0,
                    v_cnt: 0,
                    is_primary: true,
                })
                .await?;
            primary_backdrop_iid = Some(variant.iid);
        }

        if primary_backdrop_iid.is_none() {
            warn!(
                "missing_primary_backdrop:movie:{}:{}",
                tmdb_id, tmdb_details.inner.title
            );
        };

        let collection =
            tmdb_details
                .belongs_to_collection
                .as_ref()
                .map(|collection| CollectionInfo {
                    id: collection.id,
                    name: collection.name.clone(),
                    poster_path: collection.poster_path.clone(),
                    backdrop_path: collection.backdrop_path.clone(),
                });

        let enhanced = EnhancedMovieDetails {
            original_language: Some(
                tmdb_details.inner.original_language.clone(),
            ),
            metadata_coverage,
            id: tmdb_details.inner.id,
            title: tmdb_details.inner.title.clone(),
            original_title: Some(tmdb_details.inner.original_title.clone()),
            overview: Some(tmdb_details.inner.overview.clone()),
            release_date: tmdb_details
                .inner
                .release_date
                .as_ref()
                .map(|d| d.to_string()),
            runtime: tmdb_details.runtime.map(|r| r as u32),
            vote_average: Some(tmdb_details.inner.vote_average as f32),
            vote_count: Some(tmdb_details.inner.vote_count as u32),
            popularity: Some(tmdb_details.inner.popularity as f32),
            content_rating: certification,
            content_ratings,
            release_dates: release_dates_list,
            genres,
            spoken_languages,
            production_companies,
            production_countries,
            poster_path: tmdb_details.inner.poster_path.clone(),
            backdrop_path: tmdb_details.inner.backdrop_path.clone(),
            logo_path: None,
            primary_poster_iid,
            primary_backdrop_iid,
            images: MediaImages::default(),
            cast,
            crew,
            videos,
            keywords,
            external_ids,
            alternative_titles,
            translations,
            collection,
            recommendations,
            similar,
            homepage: tmdb_details.homepage.clone(),
            status: Some(format!("{:?}", tmdb_details.status)),
            tagline: tmdb_details.tagline.clone(),
            budget: Some(tmdb_details.budget),
            revenue: Some(tmdb_details.revenue),
        };

        let movie_ref = MovieReference {
            id: movie_id,
            library_id,
            batch_id: None,
            tmdb_id,
            title: MovieTitle::new(tmdb_details.inner.title.clone()).map_err(
                |e| MediaError::Internal(format!("Invalid movie title: {e}")),
            )?,
            details: enhanced,
            endpoint: MovieURL::from_string(format!("/stream/{file_id}")),
            file: media_file,
            theme_color: None,
        };

        Ok(movie_ref)
    }

    // async fn store_movie_without_tmdb(
    //     &self,
    //     mut command: MetadataCommand,
    //     metadata: Option<MediaFileMetadata>,
    // ) -> Result<MediaReadyForIndex> {
    //     let allow_zero_length = {
    //         #[cfg(feature = "demo")]
    //         {
    //             crate::demo::allow_zero_length_for(&command.analyzed.library_id)
    //         }
    //         #[cfg(not(feature = "demo"))]
    //         {
    //             false
    //         }
    //     };

    //     let mut media_file = MediaFile::new_with_policy(
    //         PathBuf::from(&command.analyzed.path_norm),
    //         command.analyzed.library_id,
    //         allow_zero_length,
    //     )?;
    //     if let Some(meta) = metadata.clone() {
    //         media_file.media_file_metadata = Some(meta);
    //     }

    //     let title = metadata
    //         .as_ref()
    //         .and_then(|meta| match &meta.parsed_info {
    //             Some(ParsedMediaInfo::Movie(info)) => Some(info.title.clone()),
    //             _ => None,
    //         })
    //         .unwrap_or_else(|| {
    //             Path::new(&command.analyzed.path_norm)
    //                 .file_stem()
    //                 .and_then(|s| s.to_str())
    //                 .unwrap_or_default()
    //                 .replace(['.', '_', '-'], " ")
    //         });

    //     let movie_id = MovieID::new();
    //     let movie_ref = MovieReference {
    //         id: movie_id,
    //         library_id: command.analyzed.library_id,
    //         tmdb_id: 0,
    //         title: MovieTitle::new(title.clone()).map_err(|e| {
    //             MediaError::Internal(format!("Invalid movie title: {e}"))
    //         })?,
    //         details: MediaDetailsOption::Endpoint(format!(
    //             "/movie/lookup/{}",
    //             media_file.id
    //         )),
    //         endpoint: MovieURL::from_string(format!(
    //             "/stream/{}",
    //             media_file.id
    //         )),
    //         file: media_file,
    //         theme_color: None,
    //     };

    //     self.media_refs.store_movie_reference(&movie_ref).await?;

    //     Self::annotate_context(&mut command.analyzed.context, 0);

    //     Ok(MediaReadyForIndex {
    //         library_id: command.job.library_id,
    //         logical_id: Some(movie_ref.id.to_string()),
    //         normalized_title: Some(movie_ref.title.to_string()),
    //         analyzed: command.analyzed,
    //         prepared_at: Utc::now(),
    //         image_jobs: Vec::new(),
    //     })
    // }

    async fn enrich_episode(
        &self,
        mut command: MetadataCommand,
    ) -> Result<MediaReadyForIndex> {
        let metadata =
            Self::extract_technical_metadata(&command.analyzed.analysis);
        let path = PathBuf::from(&command.analyzed.path_norm);
        let AnalyzeScanHierarchy::Episode(mut hierarchy) =
            command.analyzed.hierarchy.clone()
        else {
            return Err(MediaError::Internal(
                "episode enrich requires episode hierarchy".into(),
            ));
        };
        let info =
            Self::derive_episode_info(metadata.as_ref(), &path, &hierarchy)
                .ok_or_else(|| {
                    MediaError::InvalidMedia("episode_address_not_found".into())
                })?;

        let library_id = command.job.library_id;
        if matches!(command.job.scan_reason, ScanReason::BulkSeed)
            && !SeriesLocator::new(self.media_refs.clone())
                .find_existing_series(&hierarchy)
                .await
                .is_some_and(|series| series.tmdb_id > 0)
            && !self.anime(library_id).await?
        {
            return Err(MediaError::Internal(
                "temporarily unavailable: series mapping not ready".into(),
            ));
        }
        let series = self.resolve_series(library_id, &info, &hierarchy).await?;
        use super::episode_catalog::EpisodeOrder;
        let root = Path::new(hierarchy.series_root_path.as_str());
        let order = match EpisodeOrder::read(root).await? {
            Some(order) => order,
            None if series.tmdb_id > 0
                && matches!(info.address, EpisodeAddress::Absolute { .. })
                && matches!(&hierarchy.episode, EpisodeLink::Hint(_))
                && self.anime(library_id).await? =>
            {
                // The provider requires a configured token and a unique
                // mapping back to this show's actual TMDB episode.
                EpisodeOrder::Tvdb("absolute".into())
            }
            None => EpisodeOrder::Aired,
        };
        let coordinates = if series.tmdb_id == 0 {
            if series.library_id != library_id
                || !self.anime(library_id).await?
                || order != EpisodeOrder::Aired
            {
                return Err(MediaError::Conflict(
                    "episode_identity_conflict".into(),
                ));
            }
            let sidecar = match &hierarchy.episode {
                EpisodeLink::Hint(hint) => hint.sidecar.as_ref(),
                EpisodeLink::Resolved(_) => None,
            };
            local_video::coordinates(info.address, sidecar)?
        } else {
            self.episode_coordinates(&series, &info, &hierarchy, &path, &order)
                .await?
        };
        let sidecar = match &hierarchy.episode {
            EpisodeLink::Hint(hint) => hint.sidecar.as_ref(),
            EpisodeLink::Resolved(_) => None,
        };
        // A provider show can still have a separate numbering range for
        // locally identified specials. The show match does not cover them.
        let local_key = sidecar.and_then(|s| s.local_key.as_deref());
        let local_release = if series.tmdb_id == 0
            || (local_key.is_some() && self.anime(library_id).await?)
        {
            Some(
                self.review_episode(
                    &series,
                    &command.analyzed.path_norm,
                    &coordinates,
                    info.episode_title.as_deref(),
                    local_key,
                )
                .await?,
            )
        } else {
            None
        };
        let mut episodes = Vec::with_capacity(coordinates.len());
        let mut seasons = Vec::with_capacity(coordinates.len());
        let mut member_infos = Vec::with_capacity(coordinates.len());
        for (index, coordinate) in coordinates.into_iter().enumerate() {
            let season = if coordinate.tmdb_id == Some(0) {
                self.resolve_local_specials_season(&series).await?
            } else {
                self.resolve_season(library_id, &series, coordinate.season)
                    .await?
            };
            let mut member_info = info.clone();
            member_info.season_number = coordinate.season;
            member_info.episode_number = coordinate.number;
            if index > 0 {
                member_info.episode_title = None;
            }
            let episode = self
                .create_episode_reference(
                    &command,
                    &series,
                    &season,
                    metadata.clone(),
                    &member_info,
                    coordinate.tmdb_id,
                )
                .await?;
            seasons.push(season);
            episodes.push(episode);
            member_infos.push(member_info);
        }

        let source = serde_json::json!({
            "address": info.address,
            "order": if series.tmdb_id==0 {"local".to_owned()} else {order.name()},
            "sidecar": sidecar,
        });
        let mut source = source;
        if let Some(decision) = local_release.as_ref() {
            source["approval"] = serde_json::json!(decision.said.local_item);
        }
        let ids = self
            .media_refs
            .store_episode_bundle(&episodes, Some(&source), local_key)
            .await?;
        if ids.len() != episodes.len() {
            return Err(MediaError::Internal(
                "episode bundle persistence returned incomplete membership"
                    .into(),
            ));
        }
        if let Some(mut release) = local_release {
            release.media_id = ids.first().map(|id| id.to_uuid());
            self.keep(&release).await;
        }
        let mut image_jobs = Vec::new();
        for (episode, id) in episodes.iter_mut().zip(ids) {
            episode.id = id;
            self.queue_local_episode_thumbnail(
                library_id,
                episode,
                &mut image_jobs,
            )
            .await?;
        }
        self.media_files_write
            .mark_available_with_fingerprint(
                library_id,
                &command.analyzed.path_norm,
                &command.analyzed.fingerprint,
            )
            .await?;

        Self::update_episode_hierarchy(
            &mut hierarchy,
            &series,
            &seasons[0],
            &episodes[0],
            &member_infos[0],
        );
        hierarchy.additional_episodes = episodes
            .iter()
            .skip(1)
            .map(|episode| {
                (
                    SeasonRef {
                        id: episode.season_id,
                        number: Some(episode.season_number.value()),
                    },
                    EpisodeRef {
                        id: episode.id,
                        number: Some(episode.episode_number.value()),
                        title: Some(episode.details.name.clone()),
                    },
                )
            })
            .collect();
        let normalized_title = Some(Self::build_episode_normalized_title(
            &series,
            &seasons[0],
            &episodes[0],
            &member_infos[0],
        ));
        command.analyzed.hierarchy = AnalyzeScanHierarchy::Episode(hierarchy);

        Ok(MediaReadyForIndex {
            library_id,
            media_id: MediaID::Episode(episodes[0].id),
            variant: command.analyzed.variant,
            hierarchy: command.analyzed.hierarchy.clone(),
            node: command.analyzed.node.clone(),
            normalized_title,
            analyzed: command.analyzed,
            prepared_at: Utc::now(),
            image_jobs,
        })
    }

    async fn resolve_series(
        &self,
        library_id: LibraryId,
        info: &EpisodeContextInfo,
        hierarchy: &impl crate::domain::scan::orchestration::context::WithSeriesHierarchy,
    ) -> Result<Series> {
        let locator = SeriesLocator::new(self.media_refs.clone());
        if let Some(existing) = locator.find_existing_series(hierarchy).await {
            return Ok(existing);
        }
        let hint =
            hierarchy
                .series_hint()
                .cloned()
                .unwrap_or_else(|| SeriesHint {
                    title: info.series.normalized_title.clone(),
                    year: info.series.year,
                    region: info.series.region.clone(),
                    slug: None,
                });
        self.resolve_series_from_hint(
            library_id,
            hierarchy.series_root(),
            &hint,
        )
        .await
    }

    async fn build_series_reference(
        &self,
        library_id: LibraryId,
        tmdb_id: u64,
    ) -> Result<Series> {
        // TODO: Thread language through
        let details =
            self.tmdb.get_series(tmdb_id, None).await.map_err(|e| {
                MediaError::Internal(format!(
                    "Failed to fetch series details: {e}"
                ))
            })?;
        if tmdb_id == 0 || details.inner.id != tmdb_id {
            return Err(MediaError::Conflict("media_identity_conflict".into()));
        }

        let mut metadata_coverage = Vec::new();
        Self::mark_coverage(
            &mut metadata_coverage,
            &[
                "title",
                "overview",
                "series_dates",
                "origin_countries",
                "in_production",
                "episode_run_time",
                "runtime",
                "genres",
                "companies",
                "countries",
                "languages",
                "original_language",
                "ratings",
                "status",
                "networks",
            ],
            "series",
        );
        let (credits_res, keywords_res, external_ids_res, ratings_res) = tokio::join!(
            self.tmdb.get_series_credits(tmdb_id, None),
            self.tmdb.get_series_keywords(tmdb_id),
            self.tmdb.get_series_external_ids(tmdb_id),
            self.tmdb.get_tv_content_ratings(tmdb_id),
        );
        if credits_res.is_ok() {
            Self::mark_coverage(
                &mut metadata_coverage,
                &["cast", "crew"],
                "series_aggregate",
            );
        }
        if keywords_res.is_ok() {
            Self::mark_coverage(
                &mut metadata_coverage,
                &["keywords"],
                "series",
            );
        }
        if external_ids_res.is_ok() {
            Self::mark_coverage(
                &mut metadata_coverage,
                &["external_ids"],
                "series",
            );
        }
        if ratings_res.is_ok() {
            Self::mark_coverage(
                &mut metadata_coverage,
                &["content_ratings", "certification"],
                "series",
            );
        }
        let keywords = keywords_res.unwrap_or_default();
        let external_ids = external_ids_res.unwrap_or_default();
        let (content_rating, content_ratings) = ratings_res
            .map(|res| {
                (
                    Self::extract_series_content_rating(&res),
                    Self::map_series_content_ratings(&res),
                )
            })
            .unwrap_or_default();
        let credits = credits_res.ok();
        let images = self.tmdb.get_series_images(tmdb_id, None).await.ok();

        let genres = details
            .genres
            .iter()
            .map(|g| GenreInfo {
                id: g.id,
                name: g.name.clone(),
            })
            .collect::<Vec<_>>();
        let networks = details
            .networks
            .iter()
            .map(|n| NetworkInfo {
                id: n.id,
                name: n.name.clone(),
                origin_country: n.origin_country.clone().and_then(|country| {
                    let trimmed = country.trim().to_string();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    }
                }),
            })
            .collect::<Vec<_>>();

        let origin_countries = details.inner.origin_country.clone();

        let spoken_languages = details
            .spoken_languages
            .iter()
            .map(|lang| SpokenLanguage {
                iso_639_1: Some(lang.iso_639_1.clone()),
                name: lang.name.clone(),
            })
            .collect::<Vec<_>>();

        let production_companies = details
            .production_companies
            .iter()
            .map(|company| ProductionCompany {
                id: company.id,
                name: company.name.clone(),
                origin_country: company.origin_country.clone().and_then(
                    |country| {
                        let trimmed = country.trim().to_string();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        }
                    },
                ),
            })
            .collect::<Vec<_>>();

        let production_countries = details
            .production_countries
            .iter()
            .map(|country| ProductionCountry {
                iso_3166_1: country.iso_3166_1.clone(),
                name: country.name.clone(),
            })
            .collect::<Vec<_>>();

        let mut cast = credits
            .as_ref()
            .map(Self::map_series_cast)
            .unwrap_or_default();
        let mut crew = credits
            .as_ref()
            .map(Self::map_series_crew)
            .unwrap_or_default();

        self.persist_person_profile_variants(&mut cast, &mut crew)
            .await?;

        let homepage = if details.homepage.trim().is_empty() {
            None
        } else {
            Some(details.homepage.clone())
        };

        let key = CatalogKey::Series {
            library: library_id,
            tmdb_id,
        };
        let series_id = SeriesID(self.media_refs.id_for(key).await?);

        let mut primary_poster_iid: Option<Uuid> = None;
        let mut primary_backdrop_iid: Option<Uuid> = None;
        if let Some(images) = images {
            let variants = self
                .persist_tmdb_variants_series(
                    series_id.to_uuid(),
                    ImageMediaType::Series,
                    &images,
                )
                .await?;
            let inserted =
                self.image_service.images.upsert_variants(&variants).await?;

            use std::cmp::Ordering;
            let pick_primary_iid =
                |kind: fn(&ImageSize) -> bool| -> Option<Uuid> {
                    inserted
                        .iter()
                        .filter(|v| kind(&v.imz))
                        .max_by(|a, b| {
                            a.is_primary
                                .cmp(&b.is_primary)
                                .then_with(|| {
                                    a.vote_avg
                                        .partial_cmp(&b.vote_avg)
                                        .unwrap_or(Ordering::Equal)
                                })
                                .then_with(|| a.vote_cnt.cmp(&b.vote_cnt))
                        })
                        .map(|v| v.iid)
                };

            primary_poster_iid =
                pick_primary_iid(|imz| matches!(imz, ImageSize::Poster(_)));
            primary_backdrop_iid =
                pick_primary_iid(|imz| matches!(imz, ImageSize::Backdrop(_)));
        }

        if primary_poster_iid.is_none()
            && let Some(path) = details
                .inner
                .poster_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
        {
            let variant = self
                .image_service
                .images
                .upsert_variant(&VarInput {
                    media_id: series_id.to_uuid(),
                    media_type: ImageMediaType::Series,
                    tmdb_path: path,
                    imz: ImageSize::poster(),
                    width: 0,
                    height: 0,
                    lang: "",
                    v_avg: 0.0,
                    v_cnt: 0,
                    is_primary: true,
                })
                .await?;
            primary_poster_iid = Some(variant.iid);
        }

        if primary_backdrop_iid.is_none()
            && let Some(path) = details
                .inner
                .backdrop_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
        {
            let variant = self
                .image_service
                .images
                .upsert_variant(&VarInput {
                    media_id: series_id.to_uuid(),
                    media_type: ImageMediaType::Series,
                    tmdb_path: path,
                    imz: ImageSize::backdrop(),
                    width: 0,
                    height: 0,
                    lang: "",
                    v_avg: 0.0,
                    v_cnt: 0,
                    is_primary: true,
                })
                .await?;
            primary_backdrop_iid = Some(variant.iid);
        }

        let enhanced = EnhancedSeriesDetails {
            episode_run_time: details
                .episode_run_time
                .iter()
                .map(|v| (*v).min(u32::MAX as u64) as u32)
                .collect(),
            original_language: Some(details.inner.original_language.clone()),
            metadata_coverage,
            id: details.inner.id,
            name: details.inner.name.clone(),
            original_name: Some(details.inner.original_name.clone()),
            overview: details.inner.overview.clone(),
            first_air_date: details
                .inner
                .first_air_date
                .as_ref()
                .map(|d| d.to_string()),
            last_air_date: details
                .last_air_date
                .as_ref()
                .map(|d| d.to_string()),
            number_of_seasons: Some(details.number_of_seasons as u16),
            number_of_episodes: details.number_of_episodes.map(|n| n as u16),
            available_seasons: None,
            available_episodes: None,
            vote_average: Some(details.inner.vote_average as f32),
            vote_count: Some(details.inner.vote_count as u32),
            popularity: Some(details.inner.popularity as f32),
            content_rating,
            content_ratings,
            release_dates: Vec::new(),
            genres,
            networks,
            origin_countries,
            spoken_languages,
            production_companies,
            production_countries,
            homepage,
            status: Some(details.status.clone()),
            tagline: details.tagline.clone(),
            in_production: Some(details.in_production),
            poster_path: details.inner.poster_path.clone(),
            backdrop_path: details.inner.backdrop_path.clone(),
            logo_path: None,
            primary_poster_iid,
            primary_backdrop_iid,
            images: MediaImages::default(),
            cast,
            crew,
            videos: Vec::new(),
            keywords,
            external_ids,
            alternative_titles: Vec::new(),
            translations: Vec::new(),
            episode_groups: Vec::new(),
            recommendations: Vec::new(),
            similar: Vec::new(),
        };

        let title =
            SeriesTitle::new(details.inner.name.clone()).map_err(|e| {
                MediaError::Internal(format!(
                    "Invalid series title '{}' ({e})",
                    details.inner.name
                ))
            })?;

        Ok(Series {
            id: series_id,
            library_id,
            tmdb_id,
            title,
            details: enhanced,
            endpoint: SeriesURL::from_string(format!("/series/{}", tmdb_id)),
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            theme_color: None,
        })
    }

    async fn resolve_local_specials_season(
        &self,
        series: &Series,
    ) -> Result<SeasonReference> {
        match self.resolve_season(series.library_id, series, 0).await {
            Ok(season) => return Ok(season),
            Err(MediaError::InvalidMedia(reason))
                if reason.starts_with(SEASON_NOT_FOUND_PREFIX) => {}
            Err(error) => return Err(error),
        }
        self.store_local_season(series, 0).await
    }

    async fn store_local_season(
        &self,
        series: &Series,
        number: u16,
    ) -> Result<SeasonReference> {
        let key = CatalogKey::Season {
            series: series.id,
            number,
        };
        let mut season = SeasonReference {
            id: SeasonID(self.media_refs.id_for(key).await?),
            library_id: series.library_id,
            series_id: series.id,
            tmdb_series_id: series.tmdb_id,
            season_number: SeasonNumber::new(number),
            details: SeasonDetails {
                season_number: number,
                name: if number == 0 {
                    "Specials".into()
                } else {
                    format!("Season {number}")
                },
                ..SeasonDetails::default()
            },
            endpoint: crate::types::urls::SeasonURL::from_string(format!(
                "/series/{}/season/{number}",
                series.id.to_uuid()
            )),
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            theme_color: None,
        };
        if let MediaID::Season(id) =
            self.media_refs.store_season_reference(&season).await?
        {
            season.id = id;
        }
        Ok(season)
    }

    async fn resolve_season(
        &self,
        library_id: LibraryId,
        series_ref: &Series,
        season_number: u16,
    ) -> Result<SeasonReference> {
        if let Some(existing) = self
            .media_refs
            .get_series_seasons(&series_ref.id)
            .await?
            .into_iter()
            .find(|season| season.season_number.value() == season_number)
        {
            return Ok(existing);
        }

        if series_ref.tmdb_id == 0 {
            return self.store_local_season(series_ref, season_number).await;
        }
        let season_details =
            // TODO: Thread language through
            match self
                .tmdb
                .get_season(series_ref.tmdb_id, season_number, None)
                .await
            {
                Ok(details) => details,
                Err(ProviderError::NotFound) => {
                    return Err(MediaError::InvalidMedia(format!(
                        "{}:{}",
                        SEASON_NOT_FOUND_PREFIX, season_number
                    )));
                }
                Err(err) => {
                    return Err(MediaError::Internal(format!(
                        "Failed to fetch season {} for series {}: {err}",
                        season_number, series_ref.tmdb_id
                    )));
                }
            };

        let mut season_ref = self
            .build_season_reference(
                library_id,
                series_ref,
                season_number,
                season_details,
            )
            .await?;

        let actual_id =
            self.media_refs.store_season_reference(&season_ref).await?;

        if MediaID::Season(season_ref.id) != actual_id {
            season_ref.id = SeasonID(actual_id.to_uuid());
        }

        Ok(season_ref)
    }

    async fn build_season_reference(
        &self,
        library_id: LibraryId,
        series_ref: &Series,
        season_number: u16,
        season_details: TmdbSeason,
    ) -> Result<SeasonReference> {
        if season_details.inner.id == 0
            || season_details.inner.season_number != u64::from(season_number)
        {
            return Err(MediaError::Conflict(
                "episode_identity_conflict".into(),
            ));
        }
        let key = CatalogKey::Season {
            series: series_ref.id,
            number: season_number,
        };
        let season_id = SeasonID(self.media_refs.id_for(key).await?);
        let poster_path = season_details.inner.poster_path.clone();
        let primary_poster_iid = if let Some(path) = poster_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            let variant = self
                .image_service
                .images
                .upsert_variant(&VarInput {
                    media_id: season_id.to_uuid(),
                    media_type: ImageMediaType::Season,
                    tmdb_path: path,
                    imz: ImageSize::poster(),
                    width: 0,
                    height: 0,
                    lang: "",
                    v_avg: 0.0,
                    v_cnt: 0,
                    is_primary: true,
                })
                .await?;
            Some(variant.iid)
        } else {
            None
        };

        let details = {
            let name = if season_details.inner.name.trim().is_empty() {
                format!("Season {}", season_number)
            } else {
                season_details.inner.name.clone()
            };

            SeasonDetails {
                id: season_details.inner.id,
                season_number: season_details.inner.season_number as u16,
                name,
                overview: season_details.inner.overview.clone(),
                air_date: season_details
                    .inner
                    .air_date
                    .as_ref()
                    .map(|d| d.to_string()),
                episode_count: season_details.episodes.len() as u16,
                poster_path,
                primary_poster_iid,
                runtime: None,
                external_ids: ExternalIds::default(),
                images: MediaImages::default(),
                videos: Vec::new(),
                keywords: Vec::new(),
                translations: Vec::new(),
            }
        };

        let endpoint_path = if series_ref.tmdb_id > 0 {
            format!("/series/{}/season/{}", series_ref.tmdb_id, season_number)
        } else {
            format!("/series/{}/season/{}", series_ref.id, season_number)
        };

        let endpoint = SeasonURL::from_string(endpoint_path.clone());

        Ok(SeasonReference {
            id: season_id,
            library_id,
            season_number: SeasonNumber::new(season_number),
            series_id: series_ref.id,
            tmdb_series_id: series_ref.tmdb_id,
            details,
            endpoint,
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            theme_color: None,
        })
    }

    /// What TMDB says about an episode, without anybody who took part in it.
    fn episode_details(details: &tmdb_api::tvshow::Episode) -> EpisodeDetails {
        EpisodeDetails {
            cast: Vec::new(),
            metadata_coverage: Vec::new(),
            id: details.inner.id,
            episode_number: details.inner.episode_number as u16,
            season_number: details.inner.season_number as u16,
            name: details.inner.name.clone(),
            overview: details.inner.overview.clone(),
            air_date: details.inner.air_date.as_ref().map(|d| d.to_string()),
            runtime: details.inner.runtime,
            still_path: details.inner.still_path.clone(),
            primary_still_iid: None,
            vote_average: Some(details.inner.vote_average as f32),
            vote_count: Some(details.inner.vote_count as u32),
            production_code: if details.inner.production_code.is_empty() {
                None
            } else {
                Some(details.inner.production_code.clone())
            },
            external_ids: ExternalIds::default(),
            images: MediaImages::default(),
            videos: Vec::new(),
            keywords: Vec::new(),
            translations: Vec::new(),
            guest_stars: Vec::new(),
            crew: Vec::new(),
            content_ratings: Vec::new(),
        }
    }

    async fn create_episode_reference(
        &self,
        command: &MetadataCommand,
        series_ref: &Series,
        season_ref: &SeasonReference,
        metadata: Option<MediaFileMetadata>,
        info: &EpisodeContextInfo,
        expected_tmdb_id: Option<u64>,
    ) -> Result<EpisodeReference> {
        let allow_zero_length = {
            #[cfg(feature = "demo")]
            {
                crate::domain::demo::allow_zero_length_for(
                    &command.analyzed.library_id,
                )
            }
            #[cfg(not(feature = "demo"))]
            {
                false
            }
        };

        let key = CatalogKey::Episode {
            series: series_ref.id,
            season: season_ref.season_number.value(),
            number: info.episode_number,
        };
        let episode_id = EpisodeID(self.media_refs.id_for(key).await?);

        let mut media_file = file_at(
            MediaID::Episode(episode_id),
            &command.analyzed.path_norm,
            command.analyzed.library_id,
            allow_zero_length,
            metadata.as_ref(),
        )?;
        let key = CatalogKey::File(&command.analyzed.path_norm);
        media_file.id = self.media_refs.id_for(key).await?;

        if let Some(meta) = metadata.clone() {
            media_file.media_file_metadata = Some(meta);
        }

        let mut details = if series_ref.tmdb_id == 0 {
            EpisodeDetails {
                season_number: info.season_number,
                episode_number: info.episode_number,
                name: info.episode_title.clone().unwrap_or_else(|| {
                    format!("Episode {}", info.episode_number)
                }),
                ..Default::default()
            }
        } else if expected_tmdb_id == Some(0) {
            EpisodeDetails {
                season_number: 0,
                episode_number: info.episode_number,
                name: info.episode_title.clone().unwrap_or_else(|| {
                    format!("Special {}", info.episode_number)
                }),
                ..EpisodeDetails::default()
            }
        } else {
            // TODO: Thread language through
            match self
                .tmdb
                .get_episode(
                    series_ref.tmdb_id,
                    season_ref.season_number.value(),
                    info.episode_number,
                    None,
                )
                .await
            {
                Ok(details) => {
                    if !episode_answer_matches(
                        (
                            season_ref.season_number.value(),
                            info.episode_number,
                            expected_tmdb_id,
                        ),
                        (
                            details.inner.season_number,
                            details.inner.episode_number,
                            details.inner.id,
                        ),
                    ) {
                        return Err(MediaError::Conflict(
                            "episode_identity_conflict".into(),
                        ));
                    }
                    Self::episode_details(&details)
                }
                Err(ProviderError::NotFound) => {
                    return Err(MediaError::InvalidMedia(format!(
                        "{}:{}:{}:{}",
                        EPISODE_NOT_FOUND_PREFIX,
                        series_ref.tmdb_id,
                        season_ref.season_number.value(),
                        info.episode_number
                    )));
                }
                Err(err) => {
                    return Err(MediaError::Internal(format!(
                        "Failed to fetch episode details for series {} S{}E{}: {err}",
                        series_ref.tmdb_id,
                        season_ref.season_number.value(),
                        info.episode_number
                    )));
                }
            }
        };

        Self::mark_coverage(
            &mut details.metadata_coverage,
            &["title", "overview", "episode_dates", "runtime", "ratings"],
            "episode",
        );
        // A locally approved series has no provider series id. A local
        // special under a provider series has no provider episode id.
        if series_ref.tmdb_id != 0
            && details.id != 0
            && let Ok(credits) = self
                .tmdb
                .get_episode_credits(
                    series_ref.tmdb_id,
                    season_ref.season_number.value(),
                    info.episode_number,
                    None,
                )
                .await
        {
            // Fence a response for another episode before attaching its evidence.
            if credits.id == details.id {
                details.cast = Self::map_episode_cast(&credits.cast);
                details.guest_stars =
                    Self::map_episode_cast(&credits.guest_stars);
                details.crew = Self::map_episode_crew(&credits.crew);
                Self::mark_coverage(
                    &mut details.metadata_coverage,
                    &["cast", "crew"],
                    "episode",
                );
                Self::mark_coverage(
                    &mut details.metadata_coverage,
                    &["guest_stars"],
                    "episode_guest",
                );
                self.persist_person_profile_variants(
                    &mut details.cast,
                    &mut details.crew,
                )
                .await?;
                self.persist_person_profile_variants(
                    &mut details.guest_stars,
                    &mut [],
                )
                .await?;
            }
        }

        let skip_local_thumbnail = {
            #[cfg(feature = "demo")]
            {
                crate::domain::demo::policy()
                    .is_some_and(|policy| policy.skip_episode_thumbnails)
                    && crate::domain::demo::is_demo_library(
                        &command.analyzed.library_id,
                    )
            }
            #[cfg(not(feature = "demo"))]
            {
                false
            }
        };

        // TODO: Pass width and height for thumbnail
        if let Some(path) = details
            .still_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            let variant = self
                .image_service
                .images
                .upsert_variant(&VarInput {
                    media_id: episode_id.to_uuid(),
                    media_type: ImageMediaType::Episode,
                    tmdb_path: path,
                    imz: ImageSize::thumbnail(),
                    width: 0,
                    height: 0,
                    lang: "",
                    v_avg: 0.0,
                    v_cnt: 0,
                    is_primary: true,
                })
                .await?;
            details.primary_still_iid = Some(variant.iid);
        } else if !skip_local_thumbnail {
            // Without a TMDB still the thumbnail is grabbed from the file
            // later. Register its variant now so the stored episode points at
            // the database-assigned id.
            details.primary_still_iid = Some(
                self.upsert_local_episode_thumbnail_variant(
                    episode_id.to_uuid(),
                )
                .await?,
            );
        }

        let file_discovered_at = media_file.discovered_at;
        let file_created_at = media_file.created_at;

        Ok(EpisodeReference {
            id: episode_id,
            library_id: command.analyzed.library_id,
            episode_number: EpisodeNumber::new(info.episode_number),
            season_number: season_ref.season_number,
            season_id: season_ref.id,
            series_id: series_ref.id,
            tmdb_series_id: series_ref.tmdb_id,
            details,
            endpoint: EpisodeURL::from_string(format!(
                "/stream/{}",
                media_file.id
            )),
            file: media_file,
            discovered_at: file_discovered_at,
            created_at: file_created_at,
        })
    }

    async fn persist_person_profile_variants(
        &self,
        cast: &mut [CastMember],
        crew: &mut [CrewMember],
    ) -> Result<()> {
        use ferrex_model::ProfileSize;

        for member in cast.iter_mut() {
            if let (Some(path), Some(person_id)) = (
                member
                    .profile_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|p| !p.is_empty()),
                member.person_id,
            ) {
                let variant = self
                    .image_service
                    .images
                    .upsert_variant(&VarInput {
                        media_id: person_id,
                        media_type: ImageMediaType::Person,
                        tmdb_path: path,
                        imz: ImageSize::Profile(ProfileSize::W185),
                        width: 0,
                        height: 0,
                        lang: "",
                        v_avg: 0.0,
                        v_cnt: 0,
                        is_primary: true,
                    })
                    .await?;
                member.image_id = Some(variant.iid);
            } else {
                continue;
            }
        }

        for member in crew.iter_mut() {
            if let (Some(path), Some(person_id)) = (
                member
                    .profile_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|p| !p.is_empty()),
                member.person_id,
            ) {
                let variant = self
                    .image_service
                    .images
                    .upsert_variant(&VarInput {
                        media_id: person_id,
                        media_type: ImageMediaType::Person,
                        tmdb_path: path,
                        imz: ImageSize::Profile(ProfileSize::W185),
                        width: 0,
                        height: 0,
                        lang: "",
                        v_avg: 0.0,
                        v_cnt: 0,
                        is_primary: true,
                    })
                    .await?;
                member.profile_iid = Some(variant.iid);
            } else {
                continue;
            }
        }

        Ok(())
    }

    fn update_episode_hierarchy(
        hierarchy: &mut crate::domain::scan::orchestration::context::EpisodeScanHierarchy,
        series_ref: &Series,
        season_ref: &SeasonReference,
        episode_ref: &EpisodeReference,
        info: &EpisodeContextInfo,
    ) {
        hierarchy.series = SeriesLink::Resolved(SeriesRef {
            id: series_ref.id,
            slug: None,
            title: Some(series_ref.title.as_ref().to_string()),
        });
        hierarchy.season = SeasonLink::Resolved(SeasonRef {
            id: season_ref.id,
            number: Some(season_ref.season_number.value()),
        });
        hierarchy.episode = EpisodeLink::Resolved(EpisodeRef {
            id: episode_ref.id,
            number: Some(episode_ref.episode_number.value()),
            title: info.episode_title.clone(),
        });
    }

    fn build_episode_normalized_title(
        series_ref: &Series,
        season_ref: &SeasonReference,
        episode_ref: &EpisodeReference,
        info: &EpisodeContextInfo,
    ) -> String {
        let base = format!(
            "{} S{:02}E{:02}",
            series_ref.title.as_str(),
            season_ref.season_number.value(),
            episode_ref.episode_number.value()
        );

        if let Some(title) = info.episode_title.as_ref() {
            format!("{} {}", base, title.trim())
        } else {
            base
        }
    }
}

#[async_trait]
impl MetadataActor for TmdbMetadataActor {
    async fn enrich(
        &self,
        command: MetadataCommand,
    ) -> Result<MediaReadyForIndex> {
        match command.job.variant {
            VideoMediaType::Series => self.enrich_series(command).await,
            VideoMediaType::Movie => self.enrich_movie(command).await,
            VideoMediaType::Season => {
                DefaultMetadataActor::new().enrich(command).await
            }
            VideoMediaType::Episode => self.enrich_episode(command).await,
        }
    }
}

/// A series that everybody can be told about.
fn ready_series(
    library_id: LibraryId,
    root: &SeriesRootPath,
    id: SeriesID,
    slug: Option<String>,
    title: String,
    tmdb_id: u64,
) -> MediaReadyForIndex {
    let series = SeriesRef {
        id,
        slug,
        title: Some(title.clone()),
    };
    let hierarchy = AnalyzeScanHierarchy::Series(SeriesScanHierarchy::new(
        SeriesLink::Resolved(series),
        root.clone(),
    ));
    let analyzed = MediaAnalyzed {
        library_id,
        media_id: MediaID::Series(id),
        variant: VideoMediaType::Series,
        hierarchy: hierarchy.clone(),
        node: ScanNodeKind::SeriesRoot,
        path_norm: root.as_str().to_string(),
        fingerprint: MediaFingerprint::default(),
        analyzed_at: Utc::now(),
        analysis: crate::domain::scan::actors::analyze::AnalysisContext {
            technical: None,
            demo_note: None,
            tmdb_id_hint: (tmdb_id > 0).then_some(tmdb_id),
            probe_error: None,
        },
        thumbnails: Vec::new(),
    };
    MediaReadyForIndex {
        library_id,
        media_id: analyzed.media_id,
        variant: analyzed.variant,
        hierarchy,
        node: analyzed.node.clone(),
        normalized_title: Some(title),
        analyzed,
        prepared_at: Utc::now(),
        image_jobs: vec![],
    }
}

#[async_trait]
impl SeriesMetadataProvider for TmdbMetadataActor {
    async fn resolve_series(
        &self,
        library_id: LibraryId,
        series_root_path: &SeriesRootPath,
        hint: &SeriesHint,
        _folder_name: &str,
    ) -> Result<SeriesResolution> {
        let series_ref = self
            .resolve_series_from_hint(library_id, series_root_path, hint)
            .await?;
        let ready = ready_series(
            library_id,
            series_root_path,
            series_ref.id,
            hint.slug.clone(),
            series_ref.title.as_str().to_string(),
            series_ref.tmdb_id,
        );

        Ok(SeriesResolution {
            series_ref: SeriesRef {
                id: series_ref.id,
                slug: hint.slug.clone(),
                title: Some(series_ref.title.as_str().to_string()),
            },
            ready,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tmdb_api::tvshow::content_rating::ContentRating as TmdbContentRating;

    #[test]
    fn movie_primary_image_jobs_keeps_poster_work() {
        let library_id = LibraryId::new();
        let poster_iid = Uuid::new_v4();

        let jobs = TmdbMetadataActor::movie_primary_image_jobs(
            library_id,
            Some(poster_iid),
        );

        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].library_id, library_id);
        assert_eq!(jobs[0].iid, poster_iid);
        assert_eq!(jobs[0].imz, ImageSize::poster());
    }

    #[test]
    fn map_series_content_ratings_normalizes_and_dedupes() {
        let data = SeriesContentRatingResponse {
            id: 42,
            results: vec![
                TmdbContentRating {
                    iso_3166_1: "AU ".to_string(),
                    rating: " R 18+ ".to_string(),
                    descriptors: vec![" Strong Violence ".to_string()],
                },
                TmdbContentRating {
                    iso_3166_1: "au".to_string(),
                    rating: "R18+".to_string(),
                    descriptors: vec![String::new()],
                },
                TmdbContentRating {
                    iso_3166_1: "US".to_string(),
                    rating: String::new(),
                    descriptors: vec![],
                },
                TmdbContentRating {
                    iso_3166_1: "US".to_string(),
                    rating: "TV-MA".to_string(),
                    descriptors: vec!["drugs".to_string()],
                },
            ],
        };

        let mapped = TmdbMetadataActor::map_series_content_ratings(&data);

        assert_eq!(mapped.len(), 2);

        let au = mapped.iter().find(|r| r.iso_3166_1 == "AU").unwrap();
        assert_eq!(au.rating.as_deref(), Some("R18+"));
        assert_eq!(au.descriptors, vec!["Strong Violence".to_string()]);

        let us = mapped.iter().find(|r| r.iso_3166_1 == "US").unwrap();
        assert_eq!(us.rating.as_deref(), Some("TV-MA"));
        assert_eq!(us.descriptors, vec!["drugs".to_string()]);
    }
    fn credit_person(id: u64) -> serde_json::Value {
        serde_json::json!({"id":id,"name":format!("Person {id}"),"original_name":format!("Person {id}"),"adult":false,"gender":2,"known_for_department":"Acting","popularity":1.0,"profile_path":null})
    }

    #[test]
    fn rich_movie_credits_retain_late_cast_and_every_crew_job() {
        let cast = (0..31)
            .map(|i| {
                let mut value = credit_person(100 + i);
                value["credit_id"] = serde_json::json!(format!("cast-{i}"));
                value["cast_id"] = serde_json::json!(i);
                value["character"] =
                    serde_json::json!(format!("Character {i}"));
                value["order"] = serde_json::json!(i);
                value
            })
            .collect::<Vec<_>>();
        let jobs = [
            "Director",
            "Producer",
            "Writer",
            "Editor",
            "Original Music Composer",
            "Costume Design",
            "Stunts",
            "Casting",
            "Production Design",
            "Sound Mixer",
            "Visual Effects Supervisor",
            "Makeup Artist",
        ];
        let crew = jobs
            .iter()
            .enumerate()
            .map(|(i, job)| {
                let mut value = credit_person(500 + i as u64);
                value["credit_id"] = serde_json::json!(format!("crew-{i}"));
                value["department"] = serde_json::json!("Department");
                value["job"] = serde_json::json!(job);
                value
            })
            .collect::<Vec<_>>();
        let credits: GetMovieCreditsResponse = serde_json::from_value(
            serde_json::json!({"id":42,"cast":cast,"crew":crew}),
        )
        .unwrap();
        let cast = TmdbMetadataActor::map_cast(&credits);
        assert_eq!(cast.len(), 31);
        assert_eq!(
            (cast[30].id, cast[30].order, cast[30].credit_id.as_deref()),
            (130, 30, Some("cast-30"))
        );
        assert_eq!(cast[30].image_slot, u32::MAX);
        let crew = TmdbMetadataActor::map_crew(&credits);
        assert_eq!(
            crew.iter().map(|c| c.job.as_str()).collect::<Vec<_>>(),
            jobs
        );
        assert_eq!(crew[11].credit_id.as_deref(), Some("crew-11"));
    }

    #[test]
    fn rich_series_credits_preserve_all_roles_jobs_and_actual_counts() {
        let mut actor = credit_person(100);
        actor["total_episode_count"] = serde_json::json!(47);
        actor["order"] = serde_json::json!(27);
        actor["roles"] = serde_json::json!([
            {"credit_id":"role-one","character":"Original","episode_count":40},
            {"credit_id":"role-two","character":"Replacement","episode_count":7}
        ]);
        let mut worker = credit_person(500);
        worker["total_episode_count"] = serde_json::json!(15);
        worker["department"] = serde_json::json!("Writing");
        worker["jobs"] = serde_json::json!([
            {"credit_id":"job-one","job":"Writer","episode_count":9},
            {"credit_id":"job-two","job":"Story Editor","episode_count":11}
        ]);
        let credits: TVShowAggregateCredits = serde_json::from_value(
            serde_json::json!({"id":42,"cast":[actor],"crew":[worker]}),
        )
        .unwrap();
        let cast = TmdbMetadataActor::map_series_cast(&credits);
        assert_eq!(cast.len(), 2);
        assert_eq!(cast[1].character, "Replacement");
        assert_eq!(
            (
                cast[1].episode_count,
                cast[1].total_episode_count,
                cast[1].order
            ),
            (Some(7), Some(47), 27)
        );
        assert_eq!(cast[1].credit_id.as_deref(), Some("role-two"));
        let crew = TmdbMetadataActor::map_series_crew(&credits);
        assert_eq!(crew.len(), 2);
        assert_eq!(crew[1].job, "Story Editor");
        assert_eq!(
            (crew[1].episode_count, crew[1].total_episode_count),
            (Some(11), Some(15))
        );
        assert_eq!(crew[1].credit_id.as_deref(), Some("job-two"));
    }

    #[test]
    fn rich_episode_credits_keep_guest_identity_and_scope_distinct() {
        use crate::infra::media::providers::tmdb_api_provider::EpisodeCredits;
        let credits: EpisodeCredits=serde_json::from_value(serde_json::json!({
            "id":321,"cast":[{"id":1,"name":"Regular","character":"Lead","credit_id":"regular","order":3}],
            "guest_stars":[{"id":2,"name":"Guest","character":"Visitor","credit_id":"guest","order":26}],
            "crew":[{"id":3,"name":"Worker","job":"Editor","department":"Editing","credit_id":"edit"}]
        })).unwrap();
        assert_eq!(TmdbMetadataActor::map_episode_cast(&credits.cast)[0].id, 1);
        assert_eq!(
            TmdbMetadataActor::map_episode_cast(&credits.guest_stars)[0]
                .credit_id
                .as_deref(),
            Some("guest")
        );
        assert_eq!(
            TmdbMetadataActor::map_episode_crew(&credits.crew)[0].job,
            "Editor"
        );
        let mut coverage = Vec::new();
        TmdbMetadataActor::mark_coverage(
            &mut coverage,
            &["cast", "crew"],
            "series_aggregate",
        );
        assert!(!coverage.iter().any(|c| c.scope == "episode_guest"));
        TmdbMetadataActor::mark_coverage(
            &mut coverage,
            &["guest_stars"],
            "episode_guest",
        );
        assert!(coverage.iter().any(|c|c.field=="guest_stars"&&c.scope=="episode_guest"));
    }
}
