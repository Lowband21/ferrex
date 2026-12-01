use std::fmt;

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("API error: {0}")]
    ApiError(String),

    #[error("Not found")]
    NotFound,

    #[error("Rate limited")]
    RateLimited,

    #[error("Invalid API key")]
    InvalidApiKey,

    #[error("Network error: {0}")]
    NetworkError(#[from] reqwest::Error),

    #[error("Parse error: {0}")]
    ParseError(String),
}

/// The client's own messages ("internal server error with code 429",
/// "couldn't execute request") name no transient condition, so the scan
/// dispatcher dead-lettered jobs that hit a rate limit, a server error or a
/// dropped connection. The request source is never shown: its URL carries the
/// API key. Other statuses keep their message, which callers match for 404.
fn client_error(err: tmdb_api::error::Error) -> ProviderError {
    use tmdb_api::error::Error;

    match err {
        Error::Server { code: 429, .. } => ProviderError::RateLimited,
        Error::Server { code, .. } if code >= 500 => ProviderError::ApiError(
            format!("TMDB temporarily unavailable (HTTP {code})"),
        ),
        Error::Request { .. } => {
            ProviderError::ApiError("TMDB connection failed".into())
        }
        other => ProviderError::ApiError(other.to_string()),
    }
}

use super::tmdb_discover::{
    DiscoverMovieItem, DiscoverMovieQuery, DiscoverPage, DiscoverTvItem,
    DiscoverTvQuery,
};
use ferrex_model::ImageSize;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tmdb_api::{
    client::{Client, reqwest::Client as ReqwestClient},
    common::{
        EntityResults, LanguagePageParams, LanguageParams, PaginatedResult,
        release_date::LocatedReleaseDates, video::Video,
    },
    genre::Response as GenreResponse,
    movie::{
        Movie as TmdbMovieDetails, MovieShort,
        alternative_titles::{
            Params as CountryParams, Response as MovieAltTitleResponse,
        },
        credits::GetMovieCreditsResponse,
        external_ids::MovieExternalIds,
        images::GetMovieImagesResponse,
        keywords::Response as KeywordsResponse,
        popular::Params,
        search::Params as MovieSearchParams,
        translations::Response as TranslationResponse,
    },
    tvshow::{
        TVShowShort,
        aggregate_credits::TVShowAggregateCredits,
        content_rating::Response as SeriesContentRatingResponse,
        images::{GetTVshowImagesResponse, Params as SeriesImageParams},
        search::Params as SeriesSearchParams,
    },
};
use tracing::error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Movie,
    Series,
}

const TMDB_IMAGE_BASE: &str = "https://image.tmdb.org/t/p";
const TMDB_V3_BASE: &str = "https://api.themoviedb.org/3";

/// Episode credits require their own response: the third-party details type
/// discards character, credit ID, department and job from its person records.
#[derive(Debug, Deserialize)]
pub struct EpisodeCredits {
    pub id: u64,
    pub cast: Vec<EpisodeCastCredit>,
    pub guest_stars: Vec<EpisodeCastCredit>,
    pub crew: Vec<EpisodeCrewCredit>,
}

#[derive(Debug, Deserialize)]
pub struct EpisodeCastCredit {
    pub id: u64,
    pub name: String,
    pub credit_id: String,
    pub character: String,
    #[serde(default)]
    pub order: u32,
    pub profile_path: Option<String>,
    pub original_name: Option<String>,
    pub cast_id: Option<u64>,
    pub gender: Option<u8>,
    pub known_for_department: Option<String>,
    pub adult: Option<bool>,
    pub popularity: Option<f32>,
}

#[derive(Debug, Deserialize)]
pub struct EpisodeCrewCredit {
    pub id: u64,
    pub name: String,
    pub credit_id: String,
    pub department: String,
    pub job: String,
    pub profile_path: Option<String>,
    pub original_name: Option<String>,
    pub gender: Option<u8>,
    pub known_for_department: Option<String>,
    pub adult: Option<bool>,
    pub popularity: Option<f32>,
}

/// Locale shared by metadata requests and playback defaults. A region never
/// implies a language; an absent language keeps the provider's own default.
pub fn configured_locale() -> (Option<String>, Option<String>) {
    fn value(name: &str) -> Option<String> {
        std::env::var(name)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }
    (value("TMDB_LANG"), value("TMDB_REGION"))
}

pub struct TmdbApiProvider {
    client: Client<ReqwestClient>,
    http: reqwest::Client,
    discovery_http: Option<reqwest::Client>,
    api_key: String,
    env_language: Option<String>,
    env_region: Option<String>,
}

impl fmt::Debug for TmdbApiProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TmdbApiProvider")
            .field("client", &"tmdb_api::Client<ReqwestExecutor>")
            .finish()
    }
}

impl Default for TmdbApiProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl TmdbApiProvider {
    pub fn is_configured(&self) -> bool {
        !self.api_key.trim().is_empty()
    }
    pub fn new() -> Self {
        let api_key =
            std::env::var("TMDB_API_KEY").unwrap_or_else(|_| String::new());
        let (env_language, env_region) = configured_locale();

        let client = Client::<ReqwestClient>::new(api_key.clone());

        Self {
            client,
            http: reqwest::Client::new(),
            discovery_http: reqwest::Client::builder()
                .retry(reqwest::retry::never())
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .ok(),
            api_key,
            env_language,
            env_region,
        }
    }

    fn confirm_metadata_identity(
        expected: u64,
        actual: u64,
    ) -> Result<(), ProviderError> {
        if expected == 0 || actual != expected {
            return Err(ProviderError::ParseError(
                "TMDB metadata response identity mismatch".into(),
            ));
        }
        Ok(())
    }

    /// Full metadata and explicit successful field coverage, using ingestion's
    /// exact credit mappings. One 15-second operation budget bounds all calls.
    #[cfg(feature = "scan-runtime")]
    pub async fn get_rich_discovery_metadata(
        &self,
        media: Media,
        id: u64,
        language: Option<&str>,
    ) -> Result<serde_json::Value, ProviderError> {
        tokio::time::timeout(std::time::Duration::from_secs(15),
            crate::domain::scan::actors::provider::tmdb::TmdbMetadataActor::fetch_rich_discovery_metadata(self,media,id,language))
            .await.map_err(|_|ProviderError::ApiError("Rich metadata fetch timed out".into()))?
    }

    /// Refresh one explicit episode's appearances; never claims whole-series guest completeness.
    #[cfg(feature = "scan-runtime")]
    pub async fn get_rich_episode_metadata(
        &self,
        series_id: u64,
        season: u16,
        episode: u16,
        language: Option<&str>,
    ) -> Result<serde_json::Value, ProviderError> {
        tokio::time::timeout(std::time::Duration::from_secs(15),
            crate::domain::scan::actors::provider::tmdb::TmdbMetadataActor::fetch_rich_episode_metadata(self,series_id,season,episode,language))
            .await.map_err(|_|ProviderError::ApiError("Rich episode metadata fetch timed out".into()))?
    }

    /// One bounded, fixed-origin lookup for semantic discovery. Scanner/provider
    /// behavior is independent; this client never retries or follows redirects.
    pub async fn get_discovery_metadata(
        &self,
        media: Media,
        id: u64,
        language: Option<&str>,
    ) -> Result<
        crate::api::types::semantic_discovery::DiscoverySupplement,
        ProviderError,
    > {
        let client = self.discovery_http.as_ref().ok_or_else(|| {
            ProviderError::ApiError(
                "Discovery metadata client is unavailable".into(),
            )
        })?;
        let kind = match media {
            Media::Movie => "movie",
            Media::Series => "tv",
        };
        let mut query = vec![("api_key", self.api_key.as_str())];
        if let Some(language) = language.or(self.env_language.as_deref()) {
            query.push(("language", language));
        }
        let mut response = client
            .get(format!("{TMDB_V3_BASE}/{kind}/{id}"))
            .query(&query)
            .send()
            .await
            .map_err(|error| {
                ProviderError::NetworkError(error.without_url())
            })?;
        if !response.status().is_success() {
            return Err(ProviderError::ApiError(format!(
                "Metadata provider returned {}",
                response.status()
            )));
        }
        const LIMIT: usize = 256 * 1024;
        if response
            .content_length()
            .is_some_and(|length| length > LIMIT as u64)
        {
            return Err(ProviderError::ParseError(
                "Metadata response exceeds its byte limit".into(),
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| ProviderError::NetworkError(error.without_url()))?
        {
            if bytes.len().saturating_add(chunk.len()) > LIMIT {
                return Err(ProviderError::ParseError(
                    "Metadata response exceeds its byte limit".into(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        #[derive(Deserialize)]
        struct Genre {
            name: String,
        }
        #[derive(Deserialize)]
        struct Metadata {
            id: u64,
            overview: Option<String>,
            #[serde(default)]
            genres: Vec<Genre>,
        }
        let metadata: Metadata =
            serde_json::from_slice(&bytes).map_err(|_| {
                ProviderError::ParseError(
                    "Invalid discovery metadata response".into(),
                )
            })?;
        Self::confirm_metadata_identity(id, metadata.id)?;
        Ok(crate::api::types::semantic_discovery::DiscoverySupplement {
            summary: metadata
                .overview
                .map(|text| text.chars().take(600).collect()),
            genres: metadata
                .genres
                .into_iter()
                .take(8)
                .map(|genre| genre.name.chars().take(80).collect())
                .collect(),
            source: format!("tmdb:{kind}:{id}"),
        })
    }

    async fn get_tmdb_json<Q, T>(
        &self,
        url: &str,
        query: &Q,
    ) -> Result<T, ProviderError>
    where
        Q: Serialize + ?Sized,
        T: DeserializeOwned,
    {
        let response =
            self.http
                .get(url)
                .query(query)
                .send()
                .await
                .map_err(|error| {
                    ProviderError::NetworkError(error.without_url())
                })?;

        let status = response.status();
        if status.is_success() {
            return response.json::<T>().await.map_err(|error| {
                ProviderError::NetworkError(error.without_url())
            });
        }

        #[derive(Debug, Deserialize)]
        struct TmdbErrorBody {
            #[serde(default)]
            status_message: Option<String>,
        }

        let message = response
            .json::<TmdbErrorBody>()
            .await
            .ok()
            .and_then(|body| body.status_message)
            .unwrap_or_else(|| {
                format!("TMDB request failed with status {}", status)
            });

        match status.as_u16() {
            401 => Err(ProviderError::InvalidApiKey),
            404 => Err(ProviderError::NotFound),
            429 => Err(ProviderError::RateLimited),
            _ => Err(ProviderError::ApiError(message)),
        }
    }

    pub async fn discover_movies_by_year(
        &self,
        year: i32,
        page: u32,
        language: Option<&str>,
        region: Option<&str>,
    ) -> Result<DiscoverPage<DiscoverMovieItem>, ProviderError> {
        let query = DiscoverMovieQuery {
            api_key: &self.api_key,
            sort_by: "popularity.desc",
            include_adult: false,
            include_video: false,
            page: page.max(1),
            primary_release_year: year,
            language: language.or(self.env_language.as_deref()),
            region: region.or(self.env_region.as_deref()),
        };

        self.get_tmdb_json(&format!("{TMDB_V3_BASE}/discover/movie"), &query)
            .await
    }

    pub async fn discover_tv_by_year(
        &self,
        year: i32,
        page: u32,
        language: Option<&str>,
    ) -> Result<DiscoverPage<DiscoverTvItem>, ProviderError> {
        let query = DiscoverTvQuery {
            api_key: &self.api_key,
            sort_by: "popularity.desc",
            include_adult: false,
            page: page.max(1),
            first_air_date_year: year,
            language: language.or(self.env_language.as_deref()),
        };

        self.get_tmdb_json(&format!("{TMDB_V3_BASE}/discover/tv"), &query)
            .await
    }

    /// Fetch a page of popular movies
    pub async fn list_popular_movies(
        &self,
        page: Option<u32>,
        language: Option<&str>,
        region: Option<&str>,
    ) -> Result<PaginatedResult<MovieShort>, ProviderError> {
        let params = Params {
            language: language.or(self.env_language.as_deref()).map(Into::into),
            page,
            region: region.or(self.env_region.as_deref()).map(Into::into),
        };

        let popular_movies_cmd = self.client.list_popular_movies(&params).await;

        popular_movies_cmd.map_err(client_error)
    }

    /// Fetch a  of popular TV shows
    pub async fn list_popular_tvshows(
        &self,
        page: Option<u32>,
        language: Option<&str>,
    ) -> Result<PaginatedResult<TVShowShort>, ProviderError> {
        let params = LanguagePageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
            page,
        };

        let popular_tvshows_cmd =
            self.client.list_popular_tvshows(&params).await;

        popular_tvshows_cmd.map_err(client_error)
    }

    /// Map a known cross-provider ID to the requested TMDB media type.
    pub(crate) async fn find_external_id(
        &self,
        external_id: &str,
        external_source: &str,
        is_series: bool,
    ) -> Result<Option<u64>, ProviderError> {
        #[derive(Deserialize)]
        struct Item {
            id: u64,
        }
        #[derive(Deserialize)]
        struct Results {
            movie_results: Vec<Item>,
            tv_results: Vec<Item>,
        }
        let results: Results = self
            .get_tmdb_json(
                &format!("{TMDB_V3_BASE}/find/{external_id}"),
                &[
                    ("api_key", self.api_key.as_str()),
                    ("external_source", external_source),
                ],
            )
            .await?;
        let mut ids = if is_series {
            results.tv_results
        } else {
            results.movie_results
        };
        ids.sort_unstable_by_key(|item| item.id);
        ids.dedup_by_key(|item| item.id);
        match ids.as_slice() {
            [] => Ok(None),
            [item] if item.id > 0 => Ok(Some(item.id)),
            _ => Err(ProviderError::ParseError(
                "ambiguous TMDB cross-reference".into(),
            )),
        }
    }

    /// Search for movies and return lightweight references
    pub async fn search_movies(
        &self,
        query: &str,
        year: Option<u16>,
        language: Option<&str>,
        region: Option<&str>,
    ) -> Result<PaginatedResult<MovieShort>, ProviderError> {
        let params = MovieSearchParams {
            year,
            language: language.or(self.env_language.as_deref()).map(Into::into),
            region: region.or(self.env_region.as_deref()).map(Into::into),
            ..Default::default()
        };

        let results = self.client.search_movies(query, &params).await;

        results.map_err(client_error)
    }

    /// Search for TV series and return lightweight references
    pub async fn search_series(
        &self,
        query: &str,
        year: Option<u16>,
        language: Option<&str>,
        region: Option<&str>,
    ) -> Result<PaginatedResult<TVShowShort>, ProviderError> {
        let params = SeriesSearchParams {
            first_air_date_year: year,
            language: language.or(self.env_language.as_deref()).map(Into::into),
            region: region.or(self.env_region.as_deref()).map(Into::into),
            ..Default::default()
        };

        let results = self.client.search_tvshows(query, &params).await;

        results.map_err(client_error)
    }

    /// Get full movie details - returns TMDB type directly
    pub async fn get_movie(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<TmdbMovieDetails, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        let details = self.client.get_movie_details(id, &params).await;

        details.map_err(client_error).and_then(|response| {
            Self::confirm_metadata_identity(id, response.inner.id)?;
            Ok(response)
        })
    }

    /// Get regional release dates for a movie (contains certifications)
    pub async fn get_movie_release_dates(
        &self,
        id: u64,
    ) -> Result<EntityResults<Vec<LocatedReleaseDates>>, ProviderError> {
        self.client
            .get_movie_release_dates(id)
            .await
            .map_err(client_error)
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.id)?;
                Ok(response)
            })
    }

    /// Get movie keywords
    pub async fn get_movie_keywords(
        &self,
        id: u64,
    ) -> Result<KeywordsResponse, ProviderError> {
        self.client
            .get_movie_keywords(id)
            .await
            .map_err(client_error)
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.id)?;
                Ok(response)
            })
    }

    /// Get movie videos (trailers, clips, etc.)
    pub async fn get_movie_videos(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<EntityResults<Vec<Video>>, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .get_movie_videos(id, &params)
            .await
            .map_err(client_error)
    }

    /// Get movie translations
    pub async fn get_movie_translations(
        &self,
        id: u64,
    ) -> Result<TranslationResponse, ProviderError> {
        self.client
            .get_movie_translations(id)
            .await
            .map_err(client_error)
    }

    /// Get movie alternative titles
    pub async fn get_movie_alternative_titles(
        &self,
        id: u64,
        country: Option<&str>,
    ) -> Result<MovieAltTitleResponse, ProviderError> {
        let params = CountryParams {
            country: country.or(self.env_region.as_deref()).map(Into::into),
        };

        self.client
            .get_movie_alternative_titles(id, &params)
            .await
            .map_err(client_error)
    }

    /// Get movie recommendations
    pub async fn get_movie_recommendations(
        &self,
        id: u64,
        language: Option<&str>,
        page: Option<u32>,
    ) -> Result<PaginatedResult<MovieShort>, ProviderError> {
        let params = LanguagePageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
            page,
        };

        self.client
            .get_movie_recommendations(id, &params)
            .await
            .map_err(client_error)
    }

    /// Get similar movies
    pub async fn get_movie_similar(
        &self,
        id: u64,
        language: Option<&str>,
        page: Option<u32>,
    ) -> Result<PaginatedResult<MovieShort>, ProviderError> {
        let params = LanguagePageParams {
            language: language.map(|l| l.into()),
            page,
        };

        self.client
            .get_similar_movies(id, &params)
            .await
            .map_err(client_error)
    }

    /// Get movie external IDs
    pub async fn get_movie_external_ids(
        &self,
        id: u64,
    ) -> Result<MovieExternalIds, ProviderError> {
        self.client
            .get_movie_external_ids(id)
            .await
            .map_err(client_error)
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.id)?;
                Ok(response)
            })
    }

    /// Get movie images
    pub async fn get_movie_images(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<GetMovieImagesResponse, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .get_movie_images(id, &params)
            .await
            .map_err(|e| {
                error!("Failed to map movie images for id {}", id);
                client_error(e)
            })
    }

    /// Get movie credits (cast and crew)
    pub async fn get_movie_credits(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<GetMovieCreditsResponse, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .get_movie_credits(id, &params)
            .await
            .map_err(client_error)
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.id)?;
                Ok(response)
            })
    }

    /// Get full TV series details - returns TMDB type directly
    pub async fn get_series(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<tmdb_api::tvshow::TVShow, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .get_tvshow_details(id, &params)
            .await
            .map_err(client_error)
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.inner.id)?;
                Ok(response)
            })
    }

    /// Get TV content ratings (per region)
    pub async fn get_tv_content_ratings(
        &self,
        id: u64,
    ) -> Result<SeriesContentRatingResponse, ProviderError> {
        self.client
            .get_tvshow_content_ratings(id)
            .await
            .map_err(client_error)
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.id)?;
                Ok(response)
            })
    }

    /// Get TV series images
    pub async fn get_series_images(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<GetTVshowImagesResponse, ProviderError> {
        let params = SeriesImageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
            include_image_language: Some(
                format!("{},null", language.unwrap_or("en")).into(),
            ),
        };

        self.client
            .get_tvshow_images(id, &params)
            .await
            .map_err(client_error)
    }

    /// Get TV series credits (cast and crew)
    pub async fn get_series_credits(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<TVShowAggregateCredits, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .get_tvshow_aggregate_credits(id, &params)
            .await
            .map_err(client_error)
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.id)?;
                Ok(response)
            })
    }

    /// Full episode-scoped cast, guest stars, and every crew job.
    pub async fn get_episode_credits(
        &self,
        series_id: u64,
        season_number: u16,
        episode_number: u16,
        language: Option<&str>,
    ) -> Result<EpisodeCredits, ProviderError> {
        let mut query = vec![("api_key", self.api_key.as_str())];
        if let Some(language) = language.or(self.env_language.as_deref()) {
            query.push(("language", language));
        }
        self.get_tmdb_json(&format!("{TMDB_V3_BASE}/tv/{series_id}/season/{season_number}/episode/{episode_number}/credits"), &query).await
    }

    pub async fn get_series_keywords(
        &self,
        id: u64,
    ) -> Result<Vec<ferrex_model::details::Keyword>, ProviderError> {
        #[derive(Deserialize)]
        struct Response {
            id: u64,
            results: Vec<ferrex_model::details::Keyword>,
        }
        let response: Response = self
            .get_tmdb_json(
                &format!("{TMDB_V3_BASE}/tv/{id}/keywords"),
                &[("api_key", self.api_key.as_str())],
            )
            .await?;
        Self::confirm_metadata_identity(id, response.id)?;
        Ok(response.results)
    }

    pub async fn get_series_external_ids(
        &self,
        id: u64,
    ) -> Result<ferrex_model::details::ExternalIds, ProviderError> {
        #[derive(Deserialize)]
        struct Response {
            id: u64,
            #[serde(flatten)]
            ids: ferrex_model::details::ExternalIds,
        }
        let response: Response = self
            .get_tmdb_json(
                &format!("{TMDB_V3_BASE}/tv/{id}/external_ids"),
                &[("api_key", self.api_key.as_str())],
            )
            .await?;
        Self::confirm_metadata_identity(id, response.id)?;
        Ok(response.ids)
    }

    /// Get season details - returns TMDB type directly
    pub async fn get_season(
        &self,
        series_id: u64,
        season_number: u16,
        language: Option<&str>,
    ) -> Result<tmdb_api::tvshow::Season, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .get_tvshow_season_details(series_id, season_number.into(), &params)
            .await
            .map_err(client_error)
    }

    /// Get episode details - returns TMDB type directly
    pub async fn get_episode(
        &self,
        series_id: u64,
        season_number: u16,
        episode_number: u16,
        language: Option<&str>,
    ) -> Result<tmdb_api::tvshow::Episode, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .get_tvshow_episode_details(
                series_id,
                season_number.into(),
                episode_number.into(),
                &params,
            )
            .await
            .map_err(client_error)
            .and_then(|response| {
                if response.inner.id == 0
                    || response.inner.season_number != u64::from(season_number)
                    || response.inner.episode_number
                        != u64::from(episode_number)
                {
                    return Err(ProviderError::ParseError(
                        "TMDB episode response scope mismatch".into(),
                    ));
                }
                Ok(response)
            })
    }

    /// Get all movie genres
    pub async fn get_movie_genres(
        &self,
        language: Option<&str>,
    ) -> Result<GenreResponse, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .list_movie_genres(&params)
            .await
            .map_err(client_error)
    }

    /// Get all TV genres
    pub async fn get_tv_genres(
        &self,
        language: Option<&str>,
    ) -> Result<GenreResponse, ProviderError> {
        let params = LanguageParams {
            language: language.or(self.env_language.as_deref()).map(Into::into),
        };

        self.client
            .list_tvshow_genres(&params)
            .await
            .map_err(client_error)
    }

    /// Build a poster URL from a poster path
    pub fn get_poster_url(&self, path: &str, size: ImageSize) -> String {
        format!("{}/{}{}", TMDB_IMAGE_BASE, size.to_tmdb_param(), path)
    }
}

#[cfg(test)]
mod tests {
    use super::client_error;
    use tmdb_api::error::{Error, ServerOtherBodyError};

    fn server(code: u16) -> Error {
        Error::Server {
            code,
            content: ServerOtherBodyError {
                status_code: 25,
                status_message: "over limit".into(),
            },
        }
    }

    /// The scan dispatcher retries an internal error only when its text
    /// names a transient condition.
    fn as_scan_error(err: Error) -> String {
        format!("TMDB search failed: {}", client_error(err)).to_lowercase()
    }

    #[test]
    fn transient_failures_read_as_retryable() {
        assert!(as_scan_error(server(429)).contains("rate limit"));
        assert!(as_scan_error(server(502)).contains("temporar"));

        let reset = as_scan_error(Error::Request {
            source: Box::new(std::io::Error::other(
                "reset by peer: /3/search/movie?api_key=secret",
            )),
        });
        assert!(reset.contains("connection"));
        assert!(!reset.contains("secret"));
    }

    #[test]
    fn permanent_failures_keep_their_message() {
        let not_found = as_scan_error(server(404));
        assert!(not_found.contains("404"));
        assert!(!not_found.contains("temporar"));
        assert!(!not_found.contains("rate limit"));

        let unreadable = as_scan_error(Error::Response {
            source: Box::new(std::io::Error::other("expected value")),
        });
        assert!(!unreadable.contains("connection"));
    }
}
