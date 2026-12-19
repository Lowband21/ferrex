//! A cold movie detail needs only one authorized reference. Keep paths,
//! endpoints, raw provider records and extra credits out of the bridge.
use super::{ContentRoute, ReferenceRequest};
use crate::{ResponseError, WINDOW_MAX, feature::present};
use ferrex_api_types::types::{
    Media, MediaID, MovieReference, details::RelatedMediaRef,
};
use uuid::Uuid;

/// A cast or crew credit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCredit {
    /// Person, credit, provider or display identity.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Character or job.
    pub role: Option<String>,
    /// Area of work.
    pub department: Option<String>,
    /// Authorized image key.
    pub profile: Option<String>,
}

/// A label supplied by a provider. This does not establish a local route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRelated {
    /// Positive TMDB number if representable.
    pub tmdb_id: Option<i64>,
    /// Provider-supplied title.
    pub title: Option<String>,
}

/// One verified movie and its playable file. The ordinary reference batch
/// does not materialize these details. Playback still needs its own ticket.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedMovie {
    /// Verified route including library.
    pub route: ContentRoute,
    /// Library title.
    pub title: String,
    /// Positive TMDB number if representable.
    pub tmdb_id: Option<i64>,
    /// Short description.
    pub tagline: Option<String>,
    /// Longer description.
    pub overview: Option<String>,
    /// Provider date.
    pub release_date: Option<String>,
    /// Minutes.
    pub runtime_minutes: Option<u32>,
    /// Age guidance.
    pub content_rating: Option<String>,
    /// Mean score.
    pub vote_average: Option<f32>,
    /// Ordered genres.
    pub genres: Vec<String>,
    /// Release status.
    pub status: Option<String>,
    /// Poster image key.
    pub poster: Option<String>,
    /// Backdrop image key.
    pub backdrop: Option<String>,
    /// Cast in server order.
    pub cast: Vec<ResolvedCredit>,
    /// Crew in server order.
    pub crew: Vec<ResolvedCredit>,
    /// Suggested titles.
    pub recommendations: Vec<ResolvedRelated>,
    /// Similar titles.
    pub similar: Vec<ResolvedRelated>,
    /// Verified file, distinct from the movie.
    pub file_id: String,
    /// Leaf name only.
    pub file_name: Option<String>,
    /// FFmpeg video name.
    pub video_codec: Option<String>,
    /// FFmpeg audio name.
    pub audio_codec: Option<String>,
    /// Color transfer.
    pub color_transfer: Option<String>,
    /// Positive duration.
    pub duration_seconds: Option<f64>,
}

fn clean(raw: Option<String>) -> Option<String> {
    raw.map(|v| v.trim().to_owned()).filter(|s| !s.is_empty())
}

fn positive(value: u64) -> Option<i64> {
    i64::try_from(value).ok().filter(|v| *v > 0)
}

pub(super) fn image(key: Option<Uuid>) -> Option<String> {
    key.filter(|id| !id.is_nil()).map(|id| id.to_string())
}

fn credit(
    person: Option<Uuid>,
    credit: Option<String>,
    provider: u64,
    name: &str,
) -> String {
    image(person).or_else(|| clean(credit)).unwrap_or_else(|| {
        if provider == 0 {
            name.trim().to_owned()
        } else {
            format!("tmdb:{provider}")
        }
    })
}

fn related(rows: Vec<RelatedMediaRef>) -> Vec<ResolvedRelated> {
    rows.into_iter()
        .take(WINDOW_MAX)
        .map(|r| ResolvedRelated {
            tmdb_id: positive(r.tmdb_id),
            title: clean(r.title),
        })
        .collect()
}

impl ResolvedMovie {
    fn project(
        route: ContentRoute,
        movie: MovieReference,
    ) -> Result<Self, ResponseError> {
        let file = movie.file;
        if !present(movie.title.as_ref(), 4096) {
            return Err(ResponseError::Malformed);
        }
        let details = movie.details;
        let metadata = file.media_file_metadata;
        let cast = details
            .cast
            .into_iter()
            .take(WINDOW_MAX)
            .map(|r| ResolvedCredit {
                id: credit(r.person_id, r.credit_id, r.id, &r.name),
                name: clean(Some(r.name))
                    .unwrap_or_else(|| "Unknown cast member".into()),
                role: clean(Some(r.character)),
                department: clean(r.known_for_department),
                profile: image(r.image_id),
            })
            .collect();
        let crew = details
            .crew
            .into_iter()
            .take(WINDOW_MAX)
            .map(|r| ResolvedCredit {
                id: credit(r.person_id, r.credit_id, r.id, &r.name),
                name: clean(Some(r.name))
                    .unwrap_or_else(|| "Unknown crew member".into()),
                role: clean(Some(r.job)).or_else(|| Some("Crew".into())),
                department: clean(Some(r.department))
                    .or_else(|| Some("Crew".into())),
                profile: image(r.profile_iid),
            })
            .collect();
        Ok(Self {
            route,
            title: movie.title.to_string(),
            tmdb_id: positive(movie.tmdb_id),
            tagline: clean(details.tagline),
            overview: clean(details.overview),
            release_date: clean(details.release_date),
            runtime_minutes: details.runtime.filter(|v| *v > 0),
            content_rating: clean(details.content_rating),
            vote_average: details
                .vote_average
                .filter(|v| v.is_finite() && *v > 0.0),
            status: clean(details.status),
            genres: details
                .genres
                .into_iter()
                .take(WINDOW_MAX)
                .filter_map(|g| clean(Some(g.name)))
                .collect(),
            cast,
            crew,
            recommendations: related(details.recommendations),
            similar: related(details.similar),
            poster: image(details.primary_poster_iid),
            backdrop: image(details.primary_backdrop_iid),
            file_id: file.id.to_string(),
            file_name: clean(Some(file.filename))
                .filter(|name| !name.contains(['/', '\\', '\0'])),
            duration_seconds: metadata
                .as_ref()
                .and_then(|m| m.duration)
                .filter(|d| d.is_finite() && *d > 0.0),
            video_codec: clean(
                metadata.as_ref().and_then(|m| m.video_codec.clone()),
            ),
            audio_codec: clean(
                metadata.as_ref().and_then(|m| m.audio_codec.clone()),
            ),
            color_transfer: clean(metadata.and_then(|m| m.color_transfer)),
        })
    }
}

impl ReferenceRequest {
    /// Decode a single movie, checking the same request, grant and parentage
    /// as a route-only batch. None means definitively unavailable.
    pub fn decode_movie(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Option<ResolvedMovie>, ResponseError> {
        if !matches!(self.query.media_ids.as_slice(), [MediaID::Movie(_)]) {
            return Err(ResponseError::Malformed);
        }
        Ok(self.decode_movies(status, retry_after, body)?.pop())
    }

    /// Authorized engineering browse. Omit explicitly unavailable movies.
    /// A malformed row invalidates the batch. One file cannot name two
    /// different logical movies in the device's playback selector.
    pub fn decode_movies(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ResolvedMovie>, ResponseError> {
        if !self
            .query
            .media_ids
            .iter()
            .all(|id| matches!(id, MediaID::Movie(_)))
        {
            return Err(ResponseError::Malformed);
        }
        let mut movies = Vec::new();
        let mut files = std::collections::HashSet::new();
        for (row, media) in self.checked(status, retry_after, body)? {
            match (row.route, media) {
                (Some(route), Some(Media::Movie(movie)))
                    if files.insert(movie.file.id) =>
                {
                    movies.push(ResolvedMovie::project(route, *movie)?);
                }
                (None, None) => (),
                _ => return Err(ResponseError::Malformed),
            }
        }
        Ok(movies)
    }
}
