//! Authorized hydration shared by navigation and feature consumers.
use ferrex_client_core::{
    ResponseError,
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::{
        ContentId, ContentKind, ContentResolution, ContentRoute,
        ProgrammeReference, ReferenceRequest, ResolvedCredit, ResolvedMovie,
        ResolvedRelated,
    },
};
use std::sync::Arc;

#[uniffi::remote(Enum)]
pub enum ContentKind {
    Movie,
    Series,
    Season,
    Episode,
}

#[uniffi::remote(Record)]
pub struct ContentId {
    pub kind: ContentKind,
    pub media_id: String,
}

#[uniffi::remote(Record)]
pub struct ContentRoute {
    pub item: ContentId,
    pub library_id: String,
    pub series_id: Option<String>,
    pub season_id: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ContentResolution {
    pub item: ContentId,
    pub route: Option<ContentRoute>,
}

#[uniffi::remote(Record)]
pub struct ProgrammeReference {
    pub route: ContentRoute,
    pub tmdb_series_id: Option<u64>,
    pub series_title: Option<String>,
    pub season_number: Option<u16>,
    pub episode_number: Option<u16>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub still: Option<String>,
}

/// A bounded reference request tied to its verified authority.
#[derive(Debug, uniffi::Object)]
pub struct ReferenceRequestHandle(ReferenceRequest);

#[uniffi::export]
impl ReferenceRequestHandle {
    #[uniffi::constructor]
    pub fn new(
        grant: FeatureGrant,
        request_id: String,
        items: Vec<ContentId>,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        Ok(Arc::new(Self(ReferenceRequest::new(
            grant,
            &request_id,
            &items,
        )?)))
    }

    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.request()
    }

    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ContentResolution>, ResponseError> {
        self.0.decode(status, retry_after.as_deref(), &body)
    }

    pub fn decode_programmes(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ProgrammeReference>, ResponseError> {
        self.0
            .decode_programmes(status, retry_after.as_deref(), &body)
    }

    pub fn decode_series(
        &self,
        tmdb: u64,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Option<ContentRoute>, ResponseError> {
        self.0
            .decode_series(tmdb, status, retry_after.as_deref(), &body)
    }

    pub fn decode_movie(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Option<ResolvedMovie>, ResponseError> {
        self.0.decode_movie(status, retry_after.as_deref(), &body)
    }

    pub fn decode_movies(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ResolvedMovie>, ResponseError> {
        self.0.decode_movies(status, retry_after.as_deref(), &body)
    }
}

#[uniffi::remote(Record)]
pub struct ResolvedCredit {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    pub department: Option<String>,
    pub profile: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ResolvedRelated {
    pub tmdb_id: Option<i64>,
    pub title: Option<String>,
}

#[uniffi::remote(Record)]
pub struct ResolvedMovie {
    pub route: ContentRoute,
    pub title: String,
    pub tmdb_id: Option<i64>,
    pub tagline: Option<String>,
    pub overview: Option<String>,
    pub release_date: Option<String>,
    pub runtime_minutes: Option<u32>,
    pub content_rating: Option<String>,
    pub vote_average: Option<f32>,
    pub genres: Vec<String>,
    pub status: Option<String>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub cast: Vec<ResolvedCredit>,
    pub crew: Vec<ResolvedCredit>,
    pub recommendations: Vec<ResolvedRelated>,
    pub similar: Vec<ResolvedRelated>,
    pub file_id: String,
    pub file_name: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub color_transfer: Option<String>,
    pub duration_seconds: Option<f64>,
}
