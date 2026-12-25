use std::{
    collections::{HashMap, HashSet},
    convert::TryFrom,
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use chrono::Utc;

use ferrex_model::{
    BackdropSize, ImageMediaType, ImageSize, MediaID, PosterSize,
    VideoMediaType,
};
use once_cell::sync::Lazy;
use regex::Regex;
use tracing::{error, warn};

use super::identity_evidence::{IdentityEvidence, ProviderId};
use super::tmdb_match::{
    YearRank, rank_movie_candidates, rank_series_candidates, select_match,
    select_movie_alias_match,
};

use crate::{
    database::repository_ports::{
        images::VarInput,
        media_files::MediaFilesWritePort,
        media_references::{CatalogKey, MediaReferencesRepository},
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
        titles::{MovieTitle, SeriesTitle},
        urls::{EpisodeURL, MovieURL, SeasonURL, SeriesURL, UrlLike},
    },
};

use crate::domain::scan::actors::metadata::{
    DefaultMetadataActor, MediaReadyForIndex, MetadataActor, MetadataCommand,
};
use crate::domain::scan::orchestration::context::{
    EpisodeLink, EpisodeRef, ScanNodeKind, SeasonLink, SeasonRef, SeriesHint,
    SeriesLink, SeriesRef, SeriesRootPath, SeriesScanHierarchy,
};
use crate::domain::scan::{
    AnalyzeScanHierarchy, MediaFingerprint,
    actors::analyze::MediaAnalyzed,
    orchestration::{
        job::{ImageFetchJob, ImageFetchPriority, ScanReason},
        series::{
            SeriesFolderClues, SeriesLocator, SeriesMetadataProvider,
            SeriesResolution, clean_series_title, collapse_whitespace,
        },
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

static MOVIE_FOLDER_YEAR_PATTERN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(.+?)\s*\((\d{4})\)(?:\s.+)?\s*$")
        .expect("movie folder year regex should compile")
});
static MOVIE_FILENAME_YEAR_PARENS_PATTERN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(.+?)\s*\((\d{4})\)")
        .expect("movie filename paren regex should compile")
});
static MOVIE_FILENAME_YEAR_DOT_PATTERN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(.+?)[\.\s]+(\d{4})[\.\s]")
        .expect("movie filename dot regex should compile")
});
const SEASON_NOT_FOUND_PREFIX: &str = "season_not_found";
const EPISODE_NOT_FOUND_PREFIX: &str = "episode_not_found";

pub struct TmdbMetadataActor {
    media_refs: Arc<dyn MediaReferencesRepository>,
    media_files_write: Arc<dyn MediaFilesWritePort>,
    tmdb: Arc<TmdbApiProvider>,
    image_service: Arc<ImageService>,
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
        ProviderError::InvalidApiKey => {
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

impl TmdbMetadataActor {
    pub fn new(
        media_refs: Arc<dyn MediaReferencesRepository>,
        media_files_write: Arc<dyn MediaFilesWritePort>,
        tmdb: Arc<TmdbApiProvider>,
        image_service: Arc<ImageService>,
    ) -> Self {
        Self {
            media_refs,
            media_files_write,
            tmdb,
            image_service,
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

    async fn resolve_explicit_ids(
        &self,
        evidence: &IdentityEvidence,
        is_series: bool,
    ) -> Result<Option<u64>> {
        let mut resolved = None;
        for id in &evidence.ids {
            let found = match id {
                ProviderId::Tmdb(id) => Some(*id),
                ProviderId::Imdb(id) => {
                    self.lookup_external_id(id, "imdb_id", is_series).await?
                }
                ProviderId::Tvdb(id) => {
                    self.lookup_external_id(
                        &id.to_string(),
                        "tvdb_id",
                        is_series,
                    )
                    .await?
                }
            }
            .ok_or_else(|| {
                MediaError::NotFound(
                    "explicit provider ID has no matching TMDB item".into(),
                )
            })?;
            if resolved.is_some_and(|existing| existing != found) {
                return Err(MediaError::Conflict(
                    "media_identity_conflict".into(),
                ));
            }
            resolved = Some(found);
        }
        Ok(resolved)
    }

    async fn lookup_external_id(
        &self,
        id: &str,
        source: &str,
        is_series: bool,
    ) -> Result<Option<u64>> {
        match self.tmdb.find_external_id(id, source, is_series).await {
            Ok(value) => Ok(value),
            Err(ProviderError::NotFound) => Ok(None),
            Err(ProviderError::ParseError(reason)) => {
                Err(MediaError::Conflict(reason))
            }
            Err(error) => Err(MediaError::Internal(format!(
                "TMDB external ID lookup failed: {error}"
            ))),
        }
    }

    async fn resolve_series_from_hint(
        &self,
        library_id: LibraryId,
        root: &SeriesRootPath,
        hint: &SeriesHint,
    ) -> Result<Series> {
        let evidence =
            IdentityEvidence::for_series(Path::new(root.as_str())).await?;
        let title = evidence.title.as_deref().unwrap_or(&hint.title);
        let year = evidence.year.or(hint.year);
        let tmdb_id = if let Some(id) =
            self.resolve_explicit_ids(&evidence, true).await?
        {
            id
        } else {
            if Self::is_invalid_series_title(title) {
                return Err(MediaError::NotFound(
                    "series title required without an explicit ID".into(),
                ));
            }
            self.search_series_identity(title, year, hint.region.as_deref())
                .await?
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
        Ok(series_ref)
    }

    async fn search_series_identity(
        &self,
        title: &str,
        year: Option<u16>,
        region: Option<&str>,
    ) -> Result<u64> {
        let search_results = self
            .tmdb
            .search_series(
                title, year, None, // TODO: Pass through library language
                region,
            )
            .await
            .map_err(|e| {
                MediaError::Internal(format!("TMDB series search failed: {e}"))
            })?;

        let ranked =
            rank_series_candidates(title, year, &search_results.results);
        tracing::debug!(
            query_title = %title,
            query_year = ?year,
            candidates = ranked.len(),
            "TMDB series candidates ranked"
        );
        for entry in ranked.iter().take(3) {
            let title = entry.candidate.inner.name.as_str();
            tracing::debug!(
                tmdb_id = entry.candidate.inner.id,
                title = %title,
                has_poster = entry.rank.has_poster,
                title_exact = entry.rank.title.exact_normalized,
                title_overlap_bp = entry.rank.title.overlap_bp,
                title_jaccard_bp = entry.rank.title.jaccard_bp,
                year_rank = ?entry.rank.year,
                vote_count = entry.rank.vote_count,
                popularity = %entry.rank.popularity,
                "TMDB series candidate"
            );
        }

        select_match(&ranked)
            .map_err(|_| MediaError::Conflict("media_match_ambiguous".into()))?
            .map(|candidate| candidate.inner.id)
            .ok_or_else(|| MediaError::NotFound("media_match_not_found".into()))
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

    fn derive_movie_info(
        metadata: Option<&MediaFileMetadata>,
        path: &Path,
        dedicated_folder: bool,
    ) -> (String, Option<u16>) {
        if !dedicated_folder {
            let stem = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            if let Some(ParsedMediaInfo::Movie(info)) =
                crate::infra::media::metadata::FilenameParser::new()
                    .parse_movie_basename(stem)
            {
                return (info.title, info.year);
            }
        }

        if let Some(meta) = metadata
            && let Some(ParsedMediaInfo::Movie(info)) = &meta.parsed_info
        {
            return (info.title.clone(), info.year);
        }

        if let Some(folder_name) = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
        {
            let (title, year) = Self::parse_movie_folder_name(folder_name);
            if !title.is_empty() {
                return (title, year);
            }
        }

        let filename = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        Self::parse_movie_filename(filename)
    }

    fn parse_movie_folder_name(name: &str) -> (String, Option<u16>) {
        if let Some(captures) = MOVIE_FOLDER_YEAR_PATTERN.captures(name) {
            let title =
                captures.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let year =
                captures.get(2).and_then(|m| m.as_str().parse::<u16>().ok());
            return (title.to_string(), year);
        }
        (name.trim().to_string(), None)
    }

    fn parse_movie_filename(name: &str) -> (String, Option<u16>) {
        if let Some(captures) =
            MOVIE_FILENAME_YEAR_PARENS_PATTERN.captures(name)
        {
            let title = captures
                .get(1)
                .map(|m| m.as_str().replace(['.', '_'], " ").trim().to_string())
                .unwrap_or_else(String::new);
            let year =
                captures.get(2).and_then(|m| m.as_str().parse::<u16>().ok());
            return (title, year);
        }

        if let Some(captures) = MOVIE_FILENAME_YEAR_DOT_PATTERN.captures(name) {
            let title = captures
                .get(1)
                .map(|m| m.as_str().replace(['.', '_'], " ").trim().to_string())
                .unwrap_or_else(String::new);
            let year =
                captures.get(2).and_then(|m| m.as_str().parse::<u16>().ok());
            return (title, year);
        }

        let cleaned = name
            .split(['[', '(', '{'])
            .next()
            .unwrap_or(name)
            .replace(['.', '_', '-'], " ")
            .trim()
            .to_string();
        (cleaned, None)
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

    fn is_invalid_series_title(title: &str) -> bool {
        let trimmed = clean_series_title(title);
        if trimmed.is_empty() {
            return true;
        }
        let lowered = trimmed.to_ascii_lowercase();
        if lowered == "unknown series"
            || lowered == "extras"
            || lowered == "special"
            || lowered == "specials"
        {
            return true;
        }
        // Treat season-like tokens as invalid standalone series titles
        if crate::domain::media::tv_parser::TvParser::parse_season_folder(
            &trimmed,
        )
        .is_some()
        {
            return true;
        }
        false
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
        mut command: MetadataCommand,
    ) -> Result<MediaReadyForIndex> {
        let metadata =
            Self::extract_technical_metadata(&command.analyzed.analysis);
        let path = PathBuf::from(&command.analyzed.path_norm);
        let dedicated_folder = command.analyzed.node != ScanNodeKind::MovieFile;
        let evidence =
            IdentityEvidence::for_movie(&path, dedicated_folder).await?;
        let tmdb_id = match self.resolve_explicit_ids(&evidence, false).await? {
            Some(id) => id,
            None => match self
                .known_movie_tmdb_id(
                    command.analyzed.library_id,
                    command.analyzed.media_id,
                )
                .await?
            {
                // A file that already belongs to a movie (rewritten in place,
                // or a replacement in the movie's folder) keeps that movie
                // unless its own sidecar or name says otherwise.
                Some(id) => {
                    tracing::info!(
                        path = %command.analyzed.path_norm,
                        tmdb_id = id,
                        "keeping the existing movie identity for this file"
                    );
                    id
                }
                None => {
                    let (title, year) = Self::derive_movie_info(
                        metadata.as_ref(),
                        &path,
                        dedicated_folder,
                    );
                    let title = evidence.title.as_deref().unwrap_or(&title);
                    self.search_movie_identity(
                        &clean_series_title(title),
                        evidence.year.or(year),
                    )
                    .await?
                }
            },
        };
        let movie_ref = self
            .build_movie_reference(
                command.analyzed.library_id,
                &command.analyzed.path_norm,
                metadata.as_ref(),
                tmdb_id,
            )
            .await?;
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
        let stored_movie =
            self.media_refs.get_movie_reference(&movie_id).await?;

        let library_id = command.job.library_id;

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
        command.analyzed.analysis.tmdb_id_hint = Some(tmdb_id);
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

    async fn search_movie_identity(
        &self,
        clean_title: &str,
        year_hint: Option<u16>,
    ) -> Result<u64> {
        // Search strategy:
        // - Prefer passing year_hint through to TMDB (reduces noise for common titles)
        // - If no acceptable candidates found and we *did* pass a year, retry without year
        //   to tolerate bad filename years (e.g., "Dune Part Two (2023)" vs TMDB 2024).
        #[derive(Debug, Clone, Copy)]
        enum MovieSearchMode {
            WithYear,
            WithoutYearFallback,
        }

        let search_plan: &[MovieSearchMode] = if year_hint.is_some() {
            &[
                MovieSearchMode::WithYear,
                MovieSearchMode::WithoutYearFallback,
            ]
        } else {
            &[MovieSearchMode::WithYear]
        };

        let mut tried_without_year = false;
        const MAX_ALIAS_CANDIDATES: usize = 6;
        let mut alias_candidates = Some(HashMap::new());

        for mode in search_plan {
            let (search_year, label) = match mode {
                MovieSearchMode::WithYear => (year_hint, "with_year"),
                MovieSearchMode::WithoutYearFallback => {
                    tried_without_year = true;
                    (None, "without_year_fallback")
                }
            };

            // TODO: Thread language and region through
            let search_results = self
                .tmdb
                .search_movies(clean_title, search_year, None, None)
                .await
                .map_err(|e| {
                    MediaError::Internal(format!("TMDB search failed: {e}"))
                })?;

            let ranked = rank_movie_candidates(
                clean_title,
                year_hint,
                &search_results.results,
            );

            tracing::debug!(
                query_title = %clean_title,
                query_year = ?year_hint,
                tmdb_year_param = ?search_year,
                search_mode = %label,
                candidates = ranked.len(),
                "TMDB movie candidates ranked"
            );

            for entry in ranked.iter().take(3) {
                let title = entry.candidate.inner.title.as_str();
                tracing::debug!(
                    tmdb_id = entry.candidate.inner.id,
                    title = %title,
                    has_poster = entry.rank.has_poster,
                    title_exact = entry.rank.title.exact_normalized,
                    title_overlap_bp = entry.rank.title.overlap_bp,
                    title_jaccard_bp = entry.rank.title.jaccard_bp,
                    year_rank = ?entry.rank.year,
                    vote_count = entry.rank.vote_count,
                    popularity = %entry.rank.popularity,
                    "TMDB movie candidate"
                );
            }

            // A less constrained query must not turn an observed tie into a
            // match by dropping one of the candidates from its result page.
            if let Some(candidate) = select_match(&ranked).map_err(|_| {
                MediaError::Conflict("media_match_ambiguous".into())
            })? {
                return Ok(candidate.inner.id);
            }

            // Review a bounded pool of plausible results from both searches.
            if search_results.total_pages > 1 {
                alias_candidates = None;
            }
            if let Some(candidates) = alias_candidates.as_mut() {
                for entry in &ranked {
                    if matches!(
                        entry.rank.year,
                        YearRank::NotApplicable | YearRank::Diff(0 | 1)
                    ) {
                        candidates
                            .entry(entry.candidate.inner.id)
                            .or_insert_with(|| (*entry.candidate).clone());
                    }
                }
                if candidates.len() > MAX_ALIAS_CANDIDATES {
                    alias_candidates = None;
                }
            }
        }

        if let Some(candidates) = alias_candidates {
            let mut movies: Vec<_> = candidates.into_values().collect();
            movies.sort_by_key(|movie| movie.inner.id);
            let ranked = rank_movie_candidates(clean_title, year_hint, &movies);
            let mut aliases = HashMap::new();
            for movie in &movies {
                let id = movie.inner.id;
                let response = self
                    .tmdb
                    .get_movie_alternative_titles(id, None)
                    .await
                    .map_err(|error| {
                        MediaError::Internal(format!(
                            "TMDB alternative title lookup failed: {error}"
                        ))
                    })?;
                aliases.insert(
                    id,
                    response
                        .titles
                        .into_iter()
                        .map(|item| item.title)
                        .collect(),
                );
            }
            if let Some(movie) =
                select_movie_alias_match(clean_title, &ranked, &aliases)
                    .map_err(|_| {
                        MediaError::Conflict("media_match_ambiguous".into())
                    })?
            {
                return Ok(movie.inner.id);
            }
        }

        if tried_without_year && year_hint.is_some() {
            tracing::info!(
                query_title = %clean_title,
                query_year = ?year_hint,
                "No acceptable TMDB candidates found with year filter; also tried without year"
            );
        }

        Err(MediaError::NotFound("media_match_not_found".into()))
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

        let mut media_file = MediaFile::new_with_policy(
            MediaID::Movie(movie_id),
            PathBuf::from(path_norm),
            library_id,
            allow_zero_length,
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
        {
            return Err(MediaError::Internal(
                "temporarily unavailable: series mapping not ready".into(),
            ));
        }
        let series = self.resolve_series(library_id, &info, &hierarchy).await?;
        let order = super::episode_catalog::EpisodeOrder::read(Path::new(
            hierarchy.series_root_path.as_str(),
        ))
        .await?;
        let coordinates = self
            .episode_coordinates(&series, &info, &hierarchy, &path, &order)
            .await?;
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

        let sidecar = match &hierarchy.episode {
            EpisodeLink::Hint(hint) => hint.sidecar.as_ref(),
            EpisodeLink::Resolved(_) => None,
        };
        let source = serde_json::json!({
            "address": info.address,
            "order": order.name(),
            "sidecar": sidecar,
        });
        let local_key =
            sidecar.and_then(|sidecar| sidecar.local_key.as_deref());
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
        let key = CatalogKey::Season {
            series: series.id,
            number: 0,
        };
        let mut season = SeasonReference {
            id: SeasonID(self.media_refs.id_for(key).await?),
            library_id: series.library_id,
            series_id: series.id,
            tmdb_series_id: series.tmdb_id,
            season_number: SeasonNumber::new(0),
            details: SeasonDetails {
                name: "Specials".into(),
                ..SeasonDetails::default()
            },
            endpoint: crate::types::urls::SeasonURL::from_string(format!(
                "/series/{}/season/0",
                series.tmdb_id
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

        let mut media_file = MediaFile::new_with_policy(
            MediaID::Episode(episode_id),
            PathBuf::from(&command.analyzed.path_norm),
            command.analyzed.library_id,
            allow_zero_length,
        )?;
        let key = CatalogKey::File(&command.analyzed.path_norm);
        media_file.id = self.media_refs.id_for(key).await?;

        if let Some(meta) = metadata.clone() {
            media_file.media_file_metadata = Some(meta);
        }

        // let (episode_details, tmdb_episode_id) = if series_ref.tmdb_id > 0 {
        let mut details = if expected_tmdb_id == Some(0) {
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
                    if expected_tmdb_id.is_some_and(|id| id != details.inner.id)
                    {
                        return Err(MediaError::Conflict(
                            "episode_identity_conflict".into(),
                        ));
                    }
                    let mapped = EpisodeDetails {
                        cast: Vec::new(),
                        metadata_coverage: Vec::new(),
                        id: details.inner.id,
                        episode_number: details.inner.episode_number as u16,
                        season_number: details.inner.season_number as u16,
                        name: details.inner.name.clone(),
                        overview: details.inner.overview.clone(),
                        air_date: details
                            .inner
                            .air_date
                            .as_ref()
                            .map(|d| d.to_string()),
                        runtime: details.inner.runtime,
                        still_path: details.inner.still_path.clone(),
                        primary_still_iid: None,
                        vote_average: Some(details.inner.vote_average as f32),
                        vote_count: Some(details.inner.vote_count as u32),
                        production_code: if details
                            .inner
                            .production_code
                            .is_empty()
                        {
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
                    };
                    mapped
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
        if expected_tmdb_id != Some(0)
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
        let hierarchy = SeriesScanHierarchy::new(
            SeriesLink::Resolved(SeriesRef {
                id: series_ref.id,
                slug: hint.slug.clone(),
                title: Some(series_ref.title.as_str().to_string()),
            }),
            series_root_path.clone(),
        );

        let analyzed = MediaAnalyzed {
            library_id,
            media_id: MediaID::Series(series_ref.id),
            variant: VideoMediaType::Series,
            hierarchy: AnalyzeScanHierarchy::Series(hierarchy.clone()),
            node: ScanNodeKind::SeriesRoot,
            path_norm: series_root_path.as_str().to_string(),
            fingerprint: MediaFingerprint::default(),
            analyzed_at: Utc::now(),
            analysis: crate::domain::scan::actors::analyze::AnalysisContext {
                technical: None,
                demo_note: None,
                tmdb_id_hint: Some(series_ref.tmdb_id),
                probe_error: None,
            },
            thumbnails: Vec::new(),
        };

        let ready = MediaReadyForIndex {
            library_id,
            media_id: analyzed.media_id,
            variant: analyzed.variant,
            hierarchy: AnalyzeScanHierarchy::Series(hierarchy.clone()),
            node: analyzed.node.clone(),
            normalized_title: Some(series_ref.title.as_str().to_string()),
            analyzed,
            prepared_at: Utc::now(),
            image_jobs: vec![],
        };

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
    fn parse_movie_folder_name_extracts_title_and_year() {
        let (title, year) =
            TmdbMetadataActor::parse_movie_folder_name("Alien (1979)");
        assert_eq!(title, "Alien");
        assert_eq!(year, Some(1979));
    }

    #[test]
    fn parse_movie_folder_name_passes_through_when_year_missing() {
        let (title, year) = TmdbMetadataActor::parse_movie_folder_name("Alien");
        assert_eq!(title, "Alien");
        assert_eq!(year, None);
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
