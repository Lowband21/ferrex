#[cfg(feature = "database")]
mod person;
#[cfg(feature = "database")]
pub(crate) use person::PersonDetails;

use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError, RwLock},
    time::{Duration, Instant},
};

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

    /// TheTVDB has no key, or refuses it.
    #[error("This order of the episodes needs a key for TheTVDB")]
    OrderNeedsKey,

    #[error("Network error: {0}")]
    NetworkError(#[from] reqwest::Error),

    #[error("Parse error: {0}")]
    ParseError(String),
}

/// The client's own messages ("internal server error with code 429",
/// "couldn't execute request") name no transient condition, so the scan
/// dispatcher dead-lettered jobs that hit a rate limit, a server error or a
/// dropped connection. The request source is never shown: its URL carries the
/// API key. A refused key is called by its name, so that people are told to
/// look at it. Other statuses keep their message, which callers match for 404.
fn client_error(err: tmdb_api::error::Error) -> ProviderError {
    use tmdb_api::error::Error;

    match err {
        Error::Server {
            code: 401 | 403, ..
        } => ProviderError::InvalidApiKey,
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
        alternative_titles::Response as MovieAltTitleResponse,
        credits::GetMovieCreditsResponse, external_ids::MovieExternalIds,
        images::GetMovieImagesResponse, keywords::Response as KeywordsResponse,
        popular::Params, search::Params as MovieSearchParams,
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

/// What someone chose for metadata. A region never implies a language, and an
/// absent language keeps the provider's own default.
#[derive(Clone, Default)]
pub struct MetadataChoice {
    pub api_key: Option<String>,
    pub language: Option<String>,
    pub region: Option<String>,
    /// For episode orders that only TheTVDB has.
    pub tvdb_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogEpisode {
    pub id: u64,
    pub season_number: u16,
    pub episode_number: u16,
    #[serde(default, deserialize_with = "catalog_air_date")]
    pub air_date: Option<chrono::NaiveDate>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub overview: Option<String>,
}

fn catalog_air_date<'de, D>(
    decoder: D,
) -> std::result::Result<Option<chrono::NaiveDate>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let date = Option::<String>::deserialize(decoder)?;
    date.filter(|value| !value.is_empty())
        .map(|value| {
            chrono::NaiveDate::parse_from_str(&value, "%Y-%m-%d")
                .map_err(serde::de::Error::custom)
        })
        .transpose()
}

// The upstream details types require a string production code and a valid
// date. TMDb sends a null code and, for undated episodes, an empty date.
fn normalize_episode_details(episode: &mut serde_json::Value) {
    if let Some(fields) = episode.as_object_mut() {
        if fields
            .get("production_code")
            .is_none_or(serde_json::Value::is_null)
        {
            fields.insert("production_code".into(), "".into());
        }
        if fields.get("air_date").and_then(serde_json::Value::as_str)
            == Some("")
        {
            fields.insert("air_date".into(), serde_json::Value::Null);
        }
    }
}

fn decode_tv_details<T: DeserializeOwned>(
    body: serde_json::Value,
) -> Result<T, ProviderError> {
    serde_json::from_value(body)
        .map_err(|error| ProviderError::ParseError(error.to_string()))
}

#[derive(Deserialize)]
struct IndexedSeason {
    season_number: u16,
    episodes: Vec<CatalogEpisode>,
}

impl IndexedSeason {
    fn scoped(self, number: u16) -> Result<Vec<CatalogEpisode>, ProviderError> {
        if self.season_number != number
            || self.episodes.iter().any(|episode| {
                episode.id == 0 || episode.season_number != number
            })
        {
            return Err(ProviderError::ParseError(
                "TMDB season episode index scope mismatch".into(),
            ));
        }
        Ok(self.episodes)
    }
}

type EpisodeIndex = std::sync::Arc<Vec<CatalogEpisode>>;
type AlternateIndex =
    std::sync::Arc<std::collections::HashMap<(u16, u16), CatalogEpisode>>;

pub struct TmdbApiProvider {
    http: reqwest::Client,
    discovery_http: Option<reqwest::Client>,
    episode_indexes: tokio::sync::Mutex<
        std::collections::HashMap<u64, (std::time::Instant, EpisodeIndex)>,
    >,
    alternate_indexes: tokio::sync::Mutex<
        std::collections::HashMap<
            (u64, String),
            (std::time::Instant, AlternateIndex),
        >,
    >,
    access: RwLock<Arc<Access>>,
}

/// For so long nobody asks again with a key that TMDB has refused.
const REFUSAL_COUNTS: Duration = Duration::from_secs(5 * 60);

/// Whether TMDB accepts a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Trust {
    /// Nobody has asked with it yet.
    Unknown,
    /// It was not refused the last time.
    Fine,
    Refused(Instant),
}

/// How to ask TMDB, and in which language. It can change while requests are
/// under way; each of them keeps what it started with.
struct Access {
    generation: uuid::Uuid,
    client: Client<ReqwestClient>,
    /// Where TMDB is.
    address: String,
    api_key: String,
    language: Option<String>,
    region: Option<String>,
    tvdb_token: Option<String>,
    trust: Mutex<Trust>,
    /// Belongs to whoever finds out whether the key is accepted.
    first: tokio::sync::Mutex<()>,
    #[cfg(feature = "database")]
    profiles: person::Profiles,
}

impl Access {
    fn new(choice: MetadataChoice, address: String) -> Self {
        let api_key = choice.api_key.unwrap_or_default();
        let usual = Client::<ReqwestClient>::new(api_key.clone());
        let client = if address == TMDB_V3_BASE {
            usual
        } else {
            let elsewhere = Client::<ReqwestClient>::builder()
                .with_api_key(api_key.clone())
                .with_base_url(address.clone())
                .build();
            // A key is all that could be missing.
            elsewhere.unwrap_or(usual)
        };
        Self {
            generation: uuid::Uuid::new_v4(),
            client,
            address,
            api_key,
            language: choice.language,
            region: choice.region,
            tvdb_token: choice.tvdb_token,
            trust: Mutex::new(Trust::Unknown),
            first: tokio::sync::Mutex::new(()),
            #[cfg(feature = "database")]
            profiles: person::Profiles::new(),
        }
    }

    fn trust(&self) -> Trust {
        *self.trust.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_trust(&self, trust: Trust) {
        *self.trust.lock().unwrap_or_else(PoisonError::into_inner) = trust;
    }

    /// Leave to ask. Until it is known that TMDB accepts the key, the
    /// questions go one after the other. So it hears a refused key once, and
    /// not from every file of a scan.
    async fn turn(
        &self,
    ) -> Result<Option<tokio::sync::MutexGuard<'_, ()>>, ProviderError> {
        if self.trust() == Trust::Fine {
            return Ok(None);
        }
        let first = self.first.lock().await;
        match self.trust() {
            Trust::Refused(at) if at.elapsed() < REFUSAL_COUNTS => {
                Err(ProviderError::InvalidApiKey)
            }
            // Somebody else has found out in the meantime.
            Trust::Fine => Ok(None),
            _ => Ok(Some(first)),
        }
    }

    /// Waits for an answer of TMDB, unless it has just refused the key.
    async fn hear<T>(
        &self,
        answer: impl Future<Output = Result<T, ProviderError>>,
    ) -> Result<T, ProviderError> {
        let turn = self.turn().await?;
        let answer = answer.await;
        self.set_trust(match answer {
            Err(ProviderError::InvalidApiKey) => Trust::Refused(Instant::now()),
            _ => Trust::Fine,
        });
        drop(turn);
        answer
    }

    /// The same for a question that the client library asks.
    async fn ask<T>(
        &self,
        question: impl Future<Output = Result<T, tmdb_api::error::Error>>,
    ) -> Result<T, ProviderError> {
        self.hear(async { question.await.map_err(client_error) })
            .await
    }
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
    /// A scan may reuse answers only from the same credential, language
    /// and region. This token contains no settings or credential material.
    pub fn catalog_generation(&self) -> uuid::Uuid {
        self.access().generation
    }

    /// Whether there is a key at all.
    pub fn is_configured(&self) -> bool {
        !self.access().api_key.trim().is_empty()
    }

    /// Without a key. Use [`Self::with`] to ask for anything.
    pub fn new() -> Self {
        Self::with(MetadataChoice::default())
    }

    pub fn with(choice: MetadataChoice) -> Self {
        Self {
            http: reqwest::Client::new(),
            discovery_http: reqwest::Client::builder()
                .retry(reqwest::retry::never())
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(5))
                .build()
                .ok(),
            episode_indexes: Default::default(),
            alternate_indexes: Default::default(),
            access: RwLock::new(Arc::new(Access::new(
                choice,
                TMDB_V3_BASE.into(),
            ))),
        }
    }

    /// Uses another key, language or region from now on.
    pub fn choose(&self, choice: MetadataChoice) {
        let address = self.access().address.clone();
        self.ask_with(Access::new(choice, address));
    }

    /// Asks a server at another address in the place of TMDB from now on, also
    /// after somebody chose another key. Tests do that, since nobody should
    /// need the internet to try something.
    pub fn ask_at(&self, address: &str) {
        let now = self.access();
        let choice = MetadataChoice {
            api_key: Some(now.api_key.clone()),
            language: now.language.clone(),
            region: now.region.clone(),
            tvdb_token: now.tvdb_token.clone(),
        };
        self.ask_with(Access::new(choice, address.into()));
    }

    fn ask_with(&self, access: Access) {
        *self.access.write().unwrap_or_else(PoisonError::into_inner) =
            Arc::new(access);
    }

    /// The language and region that requests are made in.
    pub fn locale(&self) -> (Option<String>, Option<String>) {
        let access = self.access();
        (access.language.clone(), access.region.clone())
    }

    fn access(&self) -> Arc<Access> {
        let access = self.access.read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&access)
    }

    /// Asks TMDB whether it accepts this key, also if it was refused just now.
    pub async fn try_key(&self, key: &str) -> Result<(), ProviderError> {
        let access = self.access();
        let answer = self.ask_about(key, &access.address).await;
        if key == access.api_key {
            match answer {
                Ok(()) => access.set_trust(Trust::Fine),
                Err(ProviderError::InvalidApiKey) => {
                    access.set_trust(Trust::Refused(Instant::now()));
                }
                Err(_) => {}
            }
        }
        answer
    }

    async fn ask_about(
        &self,
        key: &str,
        address: &str,
    ) -> Result<(), ProviderError> {
        let answer = self
            .http
            .get(format!("{address}/authentication"))
            .query(&[("api_key", key)])
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            // The address in the error would carry the key into the log.
            .map_err(reqwest::Error::without_url)?;
        match answer.status().as_u16() {
            200 => Ok(()),
            401 | 403 => Err(ProviderError::InvalidApiKey),
            429 => Err(ProviderError::RateLimited),
            code => Err(ProviderError::ApiError(format!(
                "TMDB answered with HTTP {code}"
            ))),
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
        let access = self.access();
        let answer =
            self.fetch_discovery_metadata(&access, media, id, language);
        access.hear(answer).await
    }

    /// Overrides for person metadata are set only by the server's test harness.
    /// Use the bounded client without redirects, and never echo a keyed URL.
    async fn bounded_metadata(
        &self,
        url: String,
        query: &[(&str, &str)],
    ) -> Result<Vec<u8>, ProviderError> {
        let client = self.discovery_http.as_ref().ok_or_else(|| {
            ProviderError::ApiError(
                "Discovery metadata client is unavailable".into(),
            )
        })?;
        let mut response =
            client.get(url).query(query).send().await.map_err(|error| {
                ProviderError::NetworkError(error.without_url())
            })?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ProviderError::InvalidApiKey);
        }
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
        Ok(bytes)
    }

    async fn fetch_discovery_metadata(
        &self,
        access: &Access,
        media: Media,
        id: u64,
        language: Option<&str>,
    ) -> Result<
        crate::api::types::semantic_discovery::DiscoverySupplement,
        ProviderError,
    > {
        let kind = match media {
            Media::Movie => "movie",
            Media::Series => "tv",
        };
        let mut query = vec![("api_key", access.api_key.as_str())];
        if let Some(language) = language.or(access.language.as_deref()) {
            query.push(("language", language));
        }
        let bytes = self
            .bounded_metadata(format!("{TMDB_V3_BASE}/{kind}/{id}"), &query)
            .await?;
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
        access: &Access,
        url: &str,
        query: &Q,
    ) -> Result<T, ProviderError>
    where
        Q: Serialize + ?Sized,
        T: DeserializeOwned,
    {
        let answer = self.fetch_tmdb_json(&access.address, url, query);
        access.hear(answer).await
    }

    async fn fetch_tmdb_json<Q, T>(
        &self,
        address: &str,
        url: &str,
        query: &Q,
    ) -> Result<T, ProviderError>
    where
        Q: Serialize + ?Sized,
        T: DeserializeOwned,
    {
        let url = match url.strip_prefix(TMDB_V3_BASE) {
            Some(path) => format!("{address}{path}"),
            None => url.to_owned(),
        };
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
            code if code >= 500 => Err(ProviderError::ApiError(format!(
                "TMDB temporarily unavailable (HTTP {code})"
            ))),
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
        let access = self.access();
        let query = DiscoverMovieQuery {
            api_key: &access.api_key,
            sort_by: "popularity.desc",
            include_adult: false,
            include_video: false,
            page: page.max(1),
            primary_release_year: year,
            language: language.or(access.language.as_deref()),
            region: region.or(access.region.as_deref()),
        };

        self.get_tmdb_json(
            &access,
            &format!("{TMDB_V3_BASE}/discover/movie"),
            &query,
        )
        .await
    }

    pub async fn discover_tv_by_year(
        &self,
        year: i32,
        page: u32,
        language: Option<&str>,
    ) -> Result<DiscoverPage<DiscoverTvItem>, ProviderError> {
        let access = self.access();
        let query = DiscoverTvQuery {
            api_key: &access.api_key,
            sort_by: "popularity.desc",
            include_adult: false,
            page: page.max(1),
            first_air_date_year: year,
            language: language.or(access.language.as_deref()),
        };

        self.get_tmdb_json(
            &access,
            &format!("{TMDB_V3_BASE}/discover/tv"),
            &query,
        )
        .await
    }

    /// Fetch a page of popular movies
    pub async fn list_popular_movies(
        &self,
        page: Option<u32>,
        language: Option<&str>,
        region: Option<&str>,
    ) -> Result<PaginatedResult<MovieShort>, ProviderError> {
        let access = self.access();
        let params = Params {
            language: language.or(access.language.as_deref()).map(Into::into),
            page,
            region: region.or(access.region.as_deref()).map(Into::into),
        };

        access.ask(access.client.list_popular_movies(&params)).await
    }

    /// Fetch a  of popular TV shows
    pub async fn list_popular_tvshows(
        &self,
        page: Option<u32>,
        language: Option<&str>,
    ) -> Result<PaginatedResult<TVShowShort>, ProviderError> {
        let access = self.access();
        let params = LanguagePageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
            page,
        };

        access
            .ask(access.client.list_popular_tvshows(&params))
            .await
    }

    /// Map a known cross-provider ID to the requested TMDB media type.
    pub(crate) async fn find_external_id(
        &self,
        external_id: &str,
        external_source: &str,
        is_series: bool,
    ) -> Result<Option<u64>, ProviderError> {
        let access = self.access();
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
                &access,
                &format!("{TMDB_V3_BASE}/find/{external_id}"),
                &[
                    ("api_key", access.api_key.as_str()),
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
        let access = self.access();
        let params = MovieSearchParams {
            year,
            language: language.or(access.language.as_deref()).map(Into::into),
            region: region.or(access.region.as_deref()).map(Into::into),
            ..Default::default()
        };

        access
            .ask(access.client.search_movies(query, &params))
            .await
    }

    /// Search for TV series and return lightweight references
    pub async fn search_series(
        &self,
        query: &str,
        year: Option<u16>,
        language: Option<&str>,
        region: Option<&str>,
    ) -> Result<PaginatedResult<TVShowShort>, ProviderError> {
        let access = self.access();
        let params = SeriesSearchParams {
            first_air_date_year: year,
            language: language.or(access.language.as_deref()).map(Into::into),
            region: region.or(access.region.as_deref()).map(Into::into),
            ..Default::default()
        };

        access
            .ask(access.client.search_tvshows(query, &params))
            .await
    }

    /// Get full movie details - returns TMDB type directly
    pub async fn get_movie(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<TmdbMovieDetails, ProviderError> {
        let access = self.access();
        let params = LanguageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
        };

        access
            .ask(access.client.get_movie_details(id, &params))
            .await
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.inner.id)?;
                Ok(response)
            })
    }

    /// Get regional release dates for a movie (contains certifications)
    pub async fn get_movie_release_dates(
        &self,
        id: u64,
    ) -> Result<EntityResults<Vec<LocatedReleaseDates>>, ProviderError> {
        let access = self.access();
        access
            .ask(access.client.get_movie_release_dates(id))
            .await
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
        let access = self.access();
        access
            .ask(access.client.get_movie_keywords(id))
            .await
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
        let access = self.access();
        let params = LanguageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
        };

        access
            .ask(access.client.get_movie_videos(id, &params))
            .await
    }

    /// Get movie translations
    pub async fn get_movie_translations(
        &self,
        id: u64,
    ) -> Result<TranslationResponse, ProviderError> {
        let access = self.access();
        access.ask(access.client.get_movie_translations(id)).await
    }

    /// Get movie alternative titles
    pub async fn get_movie_alternative_titles(
        &self,
        id: u64,
        country: Option<&str>,
    ) -> Result<MovieAltTitleResponse, ProviderError> {
        let access = self.access();
        #[derive(Deserialize)]
        struct ScopedTitles {
            id: u64,
            #[serde(flatten)]
            aliases: MovieAltTitleResponse,
        }

        let mut params = vec![("api_key", access.api_key.as_str())];
        if let Some(country) = country.or(access.region.as_deref()) {
            params.push(("country", country));
        }
        let response: ScopedTitles = self
            .get_tmdb_json(
                &access,
                &format!("{TMDB_V3_BASE}/movie/{id}/alternative_titles"),
                &params,
            )
            .await?;
        Self::confirm_metadata_identity(id, response.id)?;
        Ok(response.aliases)
    }

    /// Get movie recommendations
    pub async fn get_movie_recommendations(
        &self,
        id: u64,
        language: Option<&str>,
        page: Option<u32>,
    ) -> Result<PaginatedResult<MovieShort>, ProviderError> {
        let access = self.access();
        let params = LanguagePageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
            page,
        };

        access
            .ask(access.client.get_movie_recommendations(id, &params))
            .await
    }

    /// Get similar movies
    pub async fn get_movie_similar(
        &self,
        id: u64,
        language: Option<&str>,
        page: Option<u32>,
    ) -> Result<PaginatedResult<MovieShort>, ProviderError> {
        let access = self.access();
        let params = LanguagePageParams {
            language: language.map(|l| l.into()),
            page,
        };

        access
            .ask(access.client.get_similar_movies(id, &params))
            .await
    }

    /// Get movie external IDs
    pub async fn get_movie_external_ids(
        &self,
        id: u64,
    ) -> Result<MovieExternalIds, ProviderError> {
        let access = self.access();
        access
            .ask(access.client.get_movie_external_ids(id))
            .await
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
        let access = self.access();
        let params = LanguageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
        };

        access
            .ask(access.client.get_movie_images(id, &params))
            .await
            .inspect_err(|error| {
                error!(id, %error, "the pictures of a movie are missing");
            })
    }

    /// Get movie credits (cast and crew)
    pub async fn get_movie_credits(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<GetMovieCreditsResponse, ProviderError> {
        let access = self.access();
        let params = LanguageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
        };

        access
            .ask(access.client.get_movie_credits(id, &params))
            .await
            .and_then(|response| {
                Self::confirm_metadata_identity(id, response.id)?;
                Ok(response)
            })
    }

    async fn tv_details_json(
        &self,
        path: &str,
        language: Option<&str>,
    ) -> Result<serde_json::Value, ProviderError> {
        let access = self.access();
        let mut params = vec![("api_key", access.api_key.as_str())];
        if let Some(language) = language.or(access.language.as_deref()) {
            params.push(("language", language));
        }
        self.get_tmdb_json(&access, &format!("{TMDB_V3_BASE}{path}"), &params)
            .await
    }

    /// The details of a title, and in the same answer what other endpoints
    /// say about it.
    #[cfg(feature = "scan-runtime")]
    pub(crate) async fn title_with<T: DeserializeOwned>(
        &self,
        path: &str,
        also: &str,
    ) -> Result<T, ProviderError> {
        let access = self.access();
        let mut params = vec![
            ("api_key", access.api_key.as_str()),
            ("append_to_response", also),
        ];
        if let Some(language) = access.language.as_deref() {
            params.push(("language", language));
        }
        self.get_tmdb_json(&access, &format!("{TMDB_V3_BASE}{path}"), &params)
            .await
    }

    /// Get full TV series details - returns TMDB type directly
    pub async fn get_series(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<tmdb_api::tvshow::TVShow, ProviderError> {
        let mut body =
            self.tv_details_json(&format!("/tv/{id}"), language).await?;
        for field in ["last_episode_to_air", "next_episode_to_air"] {
            if let Some(episode) = body.get_mut(field) {
                normalize_episode_details(episode);
            }
        }
        let show: tmdb_api::tvshow::TVShow = decode_tv_details(body)?;
        Self::confirm_metadata_identity(id, show.inner.id)?;
        Ok(show)
    }

    /// Get TV content ratings (per region)
    pub async fn get_tv_content_ratings(
        &self,
        id: u64,
    ) -> Result<SeriesContentRatingResponse, ProviderError> {
        let access = self.access();
        access
            .ask(access.client.get_tvshow_content_ratings(id))
            .await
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
        let access = self.access();
        let params = SeriesImageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
            include_image_language: Some(
                format!("{},null", language.unwrap_or("en")).into(),
            ),
        };

        access
            .ask(access.client.get_tvshow_images(id, &params))
            .await
    }

    /// Get TV series credits (cast and crew)
    pub async fn get_series_credits(
        &self,
        id: u64,
        language: Option<&str>,
    ) -> Result<TVShowAggregateCredits, ProviderError> {
        let access = self.access();
        let params = LanguageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
        };

        access
            .ask(access.client.get_tvshow_aggregate_credits(id, &params))
            .await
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
        let access = self.access();
        let mut query = vec![("api_key", access.api_key.as_str())];
        if let Some(language) = language.or(access.language.as_deref()) {
            query.push(("language", language));
        }
        self.get_tmdb_json(&access, &format!("{TMDB_V3_BASE}/tv/{series_id}/season/{season_number}/episode/{episode_number}/credits"), &query).await
    }

    pub async fn get_series_keywords(
        &self,
        id: u64,
    ) -> Result<Vec<ferrex_model::details::Keyword>, ProviderError> {
        let access = self.access();
        #[derive(Deserialize)]
        struct Response {
            id: u64,
            results: Vec<ferrex_model::details::Keyword>,
        }
        let response: Response = self
            .get_tmdb_json(
                &access,
                &format!("{TMDB_V3_BASE}/tv/{id}/keywords"),
                &[("api_key", access.api_key.as_str())],
            )
            .await?;
        Self::confirm_metadata_identity(id, response.id)?;
        Ok(response.results)
    }

    pub async fn get_series_external_ids(
        &self,
        id: u64,
    ) -> Result<ferrex_model::details::ExternalIds, ProviderError> {
        let access = self.access();
        #[derive(Deserialize)]
        struct Response {
            id: u64,
            #[serde(flatten)]
            ids: ferrex_model::details::ExternalIds,
        }
        let response: Response = self
            .get_tmdb_json(
                &access,
                &format!("{TMDB_V3_BASE}/tv/{id}/external_ids"),
                &[("api_key", access.api_key.as_str())],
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
        let mut body = self
            .tv_details_json(
                &format!("/tv/{series_id}/season/{season_number}"),
                language,
            )
            .await?;
        if let Some(episodes) = body
            .get_mut("episodes")
            .and_then(|value| value.as_array_mut())
        {
            for episode in episodes {
                normalize_episode_details(episode);
            }
        }
        let season: tmdb_api::tvshow::Season = decode_tv_details(body)?;
        if season.inner.season_number != u64::from(season_number) {
            return Err(ProviderError::ParseError(
                "TMDB season response scope mismatch".into(),
            ));
        }
        Ok(season)
    }

    /// Build a complete aired index for exact-date lookups. Cache successful
    /// lookups only, and keep each response scoped to the requested show.
    pub async fn get_episode_index(
        &self,
        series_id: u64,
    ) -> Result<EpisodeIndex, ProviderError> {
        let access = self.access();
        use std::time::{Duration, Instant};
        const TTL: Duration = Duration::from_secs(30 * 60);
        let mut cache = self.episode_indexes.lock().await;
        if let Some((created, index)) = cache.get(&series_id)
            && created.elapsed() < TTL
        {
            return Ok(index.clone());
        }
        #[derive(Deserialize)]
        struct SeasonNumber {
            season_number: u16,
        }
        #[derive(Deserialize)]
        struct Show {
            id: u64,
            seasons: Vec<SeasonNumber>,
        }
        let params = [("api_key", access.api_key.as_str())];
        let show: Show = self
            .get_tmdb_json(
                &access,
                &format!("{TMDB_V3_BASE}/tv/{series_id}"),
                &params,
            )
            .await?;
        Self::confirm_metadata_identity(series_id, show.id)?;
        let mut entries = Vec::new();
        for season in show.seasons {
            let number = season.season_number;
            let season: IndexedSeason = self
                .get_tmdb_json(
                    &access,
                    &format!("{TMDB_V3_BASE}/tv/{series_id}/season/{number}"),
                    &params,
                )
                .await?;
            // Routine matching caches one small index across all seasons.
            // A plot is needed only for an explicitly reviewed release.
            entries.extend(season.scoped(number)?.into_iter().map(
                |mut episode| {
                    episode.overview = None;
                    episode
                },
            ));
        }
        let entries = std::sync::Arc::new(entries);
        cache.retain(|_, (created, _)| created.elapsed() < TTL);
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(series_id, (Instant::now(), entries.clone()));
        Ok(entries)
    }

    /// Names for an explicit order picker. Matching still fetches and checks
    /// group membership on this series before it accepts any coordinates.
    pub async fn review_orders(
        &self,
        series_id: u64,
    ) -> Result<Vec<(String, String, Option<u32>)>, ProviderError> {
        #[derive(Deserialize)]
        struct Entry {
            id: String,
            name: Option<String>,
            episode_count: Option<u32>,
        }
        #[derive(Deserialize)]
        struct List {
            results: Vec<Entry>,
        }
        let body = self
            .tv_details_json(&format!("/tv/{series_id}/episode_groups"), None)
            .await?;
        Ok(decode_tv_details::<List>(body)?
            .results
            .into_iter()
            .filter_map(|o| Some((o.id, o.name?, o.episode_count)))
            .collect())
    }

    /// A review of one season should not fetch every season in a long show.
    pub async fn review_season(
        &self,
        series_id: u64,
        season_number: u16,
    ) -> Result<Vec<CatalogEpisode>, ProviderError> {
        let body = self
            .tv_details_json(
                &format!("/tv/{series_id}/season/{season_number}"),
                None,
            )
            .await?;
        decode_tv_details::<IndexedSeason>(body)?.scoped(season_number)
    }

    /// Map one-based local group and episode positions to the aired entries
    /// supplied by TMDB. Only groups advertised by the resolved show qualify.
    pub async fn get_alternate_episode_index(
        &self,
        series_id: u64,
        group_id: &str,
    ) -> Result<AlternateIndex, ProviderError> {
        let access = self.access();
        use std::time::{Duration, Instant};
        const TTL: Duration = Duration::from_secs(30 * 60);
        let key = (series_id, group_id.to_owned());
        let mut cache = self.alternate_indexes.lock().await;
        if let Some((created, index)) = cache.get(&key)
            && created.elapsed() < TTL
        {
            return Ok(index.clone());
        }
        #[derive(Deserialize)]
        struct ListedGroup {
            id: String,
        }
        #[derive(Deserialize)]
        struct ShowGroups {
            results: Vec<ListedGroup>,
        }
        #[derive(Deserialize)]
        struct OrderedEpisode {
            order: u16,
            #[serde(flatten)]
            episode: CatalogEpisode,
        }
        #[derive(Deserialize)]
        struct Group {
            order: u16,
            episodes: Vec<OrderedEpisode>,
        }
        #[derive(Deserialize)]
        struct Details {
            id: String,
            groups: Vec<Group>,
        }
        let params = [("api_key", access.api_key.as_str())];
        let groups: ShowGroups = self
            .get_tmdb_json(
                &access,
                &format!("{TMDB_V3_BASE}/tv/{series_id}/episode_groups"),
                &params,
            )
            .await?;
        if !groups.results.iter().any(|group| group.id == group_id) {
            return Err(ProviderError::NotFound);
        }
        let details: Details = self
            .get_tmdb_json(
                &access,
                &format!("{TMDB_V3_BASE}/tv/episode_group/{group_id}"),
                &params,
            )
            .await?;
        if details.id != group_id {
            return Err(ProviderError::ParseError(
                "TMDB episode group scope mismatch".into(),
            ));
        }
        let mut groups = details.groups;
        groups.sort_by_key(|group| group.order);
        if groups
            .windows(2)
            .any(|group| group[0].order == group[1].order)
        {
            return Err(ProviderError::ParseError(
                "ambiguous TMDB episode group position".into(),
            ));
        }
        let mut entries = std::collections::HashMap::new();
        for (group_position, mut group) in groups.into_iter().enumerate() {
            let season = u16::try_from(group_position + 1).map_err(|_| {
                ProviderError::ParseError(
                    "invalid TMDB episode group position".into(),
                )
            })?;
            group.episodes.sort_by_key(|item| item.order);
            if group
                .episodes
                .windows(2)
                .any(|item| item[0].order == item[1].order)
            {
                return Err(ProviderError::ParseError(
                    "ambiguous TMDB group episode position".into(),
                ));
            }
            for (position, item) in group.episodes.into_iter().enumerate() {
                let number = u16::try_from(position + 1).map_err(|_| {
                    ProviderError::ParseError(
                        "invalid TMDB group episode position".into(),
                    )
                })?;
                if item.episode.id == 0 {
                    return Err(ProviderError::ParseError(
                        "invalid TMDB group episode identity".into(),
                    ));
                }
                let mut episode = item.episode;
                episode.overview = episode.overview.as_deref().and_then(
                    crate::api::types::catalog::AnimeTags::synopsis_text,
                );
                entries.insert((season, number), episode);
            }
        }
        let entries = std::sync::Arc::new(entries);
        cache.retain(|_, (created, _)| created.elapsed() < TTL);
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(key, (Instant::now(), entries.clone()));
        Ok(entries)
    }

    pub async fn find_episode_external_id(
        &self,
        series_id: u64,
        external_id: &str,
        source: &str,
    ) -> Result<CatalogEpisode, ProviderError> {
        let access = self.access();
        #[derive(Deserialize)]
        struct Match {
            show_id: u64,
            #[serde(flatten)]
            episode: CatalogEpisode,
        }
        #[derive(Deserialize)]
        struct Results {
            tv_episode_results: Vec<Match>,
        }
        if !external_id.bytes().all(|b| b.is_ascii_alphanumeric())
            || !matches!(source, "imdb_id" | "tvdb_id")
        {
            return Err(ProviderError::ParseError(
                "invalid external episode ID".into(),
            ));
        }
        let response: Results = self
            .get_tmdb_json(
                &access,
                &format!("{TMDB_V3_BASE}/find/{external_id}"),
                &[
                    ("api_key", access.api_key.as_str()),
                    ("external_source", source),
                ],
            )
            .await?;
        let mut matches = response
            .tv_episode_results
            .into_iter()
            .filter(|item| item.show_id == series_id && item.episode.id > 0);
        let first = matches.next().ok_or(ProviderError::NotFound)?;
        if matches.next().is_some() {
            return Err(ProviderError::ParseError(
                "ambiguous external episode ID".into(),
            ));
        }
        Ok(first.episode)
    }

    /// TheTVDB's order-specific episode list. The configured token is sent
    /// only to the fixed TVDB API endpoint.
    pub async fn get_tvdb_episodes(
        &self,
        tvdb_series_id: u32,
        order: &str,
        filters: &[(&str, String)],
    ) -> Result<Vec<CatalogEpisode>, ProviderError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Episode {
            id: u64,
            series_id: u32,
            season_number: u16,
            number: u16,
            absolute_number: Option<u16>,
            aired: Option<String>,
            name: Option<String>,
        }
        #[derive(Deserialize)]
        struct Data {
            episodes: Vec<Episode>,
        }
        #[derive(Deserialize)]
        struct Links {
            next: Option<String>,
        }
        #[derive(Deserialize)]
        struct Response {
            data: Data,
            links: Option<Links>,
        }
        if !order.bytes().all(|byte| byte.is_ascii_lowercase()) {
            return Err(ProviderError::ParseError(
                "invalid TVDB episode order".into(),
            ));
        }
        let access = self.access();
        let token = access
            .tvdb_token
            .as_deref()
            .ok_or(ProviderError::OrderNeedsKey)?;
        let mut result = Vec::new();
        let endpoint = format!(
            "https://api4.thetvdb.com/v4/series/{tvdb_series_id}/episodes/{order}"
        );
        for page in 0..256 {
            let response = self
                .http
                .get(&endpoint)
                .bearer_auth(&token)
                .query(filters)
                .query(&[("page", page)])
                .timeout(std::time::Duration::from_secs(15))
                .send()
                .await
                .map_err(|error| {
                    ProviderError::NetworkError(error.without_url())
                })?;
            if !response.status().is_success() {
                return Err(match response.status().as_u16() {
                    401 | 403 => ProviderError::OrderNeedsKey,
                    404 => ProviderError::NotFound,
                    429 => ProviderError::RateLimited,
                    status => ProviderError::ApiError(format!(
                        "TVDB episode lookup HTTP {status}"
                    )),
                });
            }
            let response: Response =
                response.json().await.map_err(|error| {
                    ProviderError::NetworkError(error.without_url())
                })?;
            for episode in response.data.episodes {
                if episode.series_id != tvdb_series_id || episode.id == 0 {
                    return Err(ProviderError::ParseError(
                        "TVDB episode scope mismatch".into(),
                    ));
                }
                result.push(CatalogEpisode {
                    id: episode.id,
                    season_number: episode.season_number,
                    episode_number: if order == "absolute" {
                        episode.absolute_number.unwrap_or(episode.number)
                    } else {
                        episode.number
                    },
                    air_date: episode.aired.as_deref().and_then(|date| {
                        chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
                    }),
                    name: episode.name.unwrap_or_default(),
                    overview: None,
                });
            }
            if response.links.and_then(|links| links.next).is_none() {
                return Ok(result);
            }
        }
        Err(ProviderError::ApiError(
            "TVDB episode results exceed page limit".into(),
        ))
    }

    /// Get episode details - returns TMDB type directly
    pub async fn get_episode(
        &self,
        series_id: u64,
        season_number: u16,
        episode_number: u16,
        language: Option<&str>,
    ) -> Result<tmdb_api::tvshow::Episode, ProviderError> {
        let mut body = self
            .tv_details_json(
                &format!("/tv/{series_id}/season/{season_number}/episode/{episode_number}"),
                language,
            )
            .await?;
        normalize_episode_details(&mut body);
        let episode: tmdb_api::tvshow::Episode = decode_tv_details(body)?;
        if episode.inner.id == 0
            || episode.inner.season_number != u64::from(season_number)
            || episode.inner.episode_number != u64::from(episode_number)
        {
            return Err(ProviderError::ParseError(
                "TMDB episode response scope mismatch".into(),
            ));
        }
        Ok(episode)
    }

    /// Get all movie genres
    pub async fn get_movie_genres(
        &self,
        language: Option<&str>,
    ) -> Result<GenreResponse, ProviderError> {
        let access = self.access();
        let params = LanguageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
        };

        access.ask(access.client.list_movie_genres(&params)).await
    }

    /// Get all TV genres
    pub async fn get_tv_genres(
        &self,
        language: Option<&str>,
    ) -> Result<GenreResponse, ProviderError> {
        let access = self.access();
        let params = LanguageParams {
            language: language.or(access.language.as_deref()).map(Into::into),
        };

        access.ask(access.client.list_tvshow_genres(&params)).await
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
    fn a_refused_key_is_called_by_its_name() {
        assert!(as_scan_error(server(401)).contains("api key"));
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
