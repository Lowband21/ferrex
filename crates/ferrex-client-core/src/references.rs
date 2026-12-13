//! Bounded, authorized resolution for Search, collection members, incoming
//! targets and stored navigation. No cache or playback command can prove a
//! target still exists. Only a matched answer can do so.
use crate::{
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest, FeatureRequestError, id,
    },
    response::{self, ResponseError},
};
use ferrex_api_types::{
    api::{
        routes::v1,
        types::media_references::{
            MEDIA_REFERENCES_LIMIT, MEDIA_REFERENCES_MAX_RESPONSE_BYTES,
            MEDIA_REFERENCES_VERSION as VERSION, MediaReferenceAuthority,
            ResolveMediaReferencesRequest, ResolveMediaReferencesResponse,
        },
    },
    types::{
        EpisodeID, LibraryId, Media, MediaID, MovieID, SeasonID, SeriesID,
    },
};
use std::collections::HashSet;

mod movie;
pub use movie::{ResolvedCredit, ResolvedMovie, ResolvedRelated};

/// The wire kind is part of a media identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    /// Film.
    Movie,
    /// Series.
    Series,
    /// A season of a series.
    Season,
    /// One episode.
    Episode,
}

/// A typed media UUID supplied by a feature or a host.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentId {
    /// Type on the wire.
    pub kind: ContentKind,
    /// Canonical UUID.
    pub media_id: String,
}

impl ContentId {
    pub(crate) fn wire(&self) -> Result<MediaID, FeatureRequestError> {
        let key = id(&self.media_id)?;
        Ok(match self.kind {
            ContentKind::Movie => MediaID::Movie(MovieID(key)),
            ContentKind::Series => MediaID::Series(SeriesID(key)),
            ContentKind::Season => MediaID::Season(SeasonID(key)),
            ContentKind::Episode => MediaID::Episode(EpisodeID(key)),
        })
    }
}

impl From<MediaID> for ContentId {
    fn from(value: MediaID) -> Self {
        let kind = match value {
            MediaID::Movie(_) => ContentKind::Movie,
            MediaID::Series(_) => ContentKind::Series,
            MediaID::Season(_) => ContentKind::Season,
            MediaID::Episode(_) => ContentKind::Episode,
        };
        Self {
            kind,
            media_id: value.as_uuid().to_string(),
        }
    }
}

/// Only the fields needed to open an authorized detail. File names, paths
/// and endpoints from the media record never cross this boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentRoute {
    /// Requested typed identity.
    pub item: ContentId,
    /// Authorized library.
    pub library_id: String,
    /// Required for a season or episode.
    pub series_id: Option<String>,
    /// Required for an episode.
    pub season_id: Option<String>,
}

impl ContentRoute {
    pub(crate) fn checked(
        grant: &FeatureGrant,
        key: MediaID,
        library: LibraryId,
        media: &Media,
    ) -> Result<Self, ResponseError> {
        let (actual, source, series, season) = match media {
            Media::Movie(v) => (MediaID::Movie(v.id), v.library_id, None, None),
            Media::Series(v) => {
                (MediaID::Series(v.id), v.library_id, None, None)
            }
            Media::Season(v) => (
                MediaID::Season(v.id),
                v.library_id,
                Some(v.series_id.0),
                None,
            ),
            Media::Episode(v) => (
                MediaID::Episode(v.id),
                v.library_id,
                Some(v.series_id.0),
                Some(v.season_id.0),
            ),
        };
        if actual != key
            || key.as_uuid().is_nil()
            || library != source
            || library.0.is_nil()
            || series.is_some_and(|v| v.is_nil())
            || season.is_some_and(|v| v.is_nil())
        {
            return Err(ResponseError::Malformed);
        }
        let library_id = library.0.to_string();
        if !grant.permitted_libraries.contains(&library_id) {
            return Err(ResponseError::Forbidden);
        }
        // A movie or episode can eventually launch playback. Never give
        // a route to a row whose embedded file belongs to another item or
        // library, including when a caller only asked for the route.
        let file = match media {
            Media::Movie(v) => Some(&v.file),
            Media::Episode(v) => Some(&v.file),
            Media::Season(_) | Media::Series(_) => None,
        };
        if file.is_some_and(|v| {
            v.id.is_nil() || v.library_id != library || v.media_id != key
        }) {
            return Err(ResponseError::Malformed);
        }
        Ok(Self {
            item: key.into(),
            library_id,
            series_id: series.map(|v| v.to_string()),
            season_id: season.map(|v| v.to_string()),
        })
    }
}

/// One result per input, in order. An absent route deliberately doesn't
/// distinguish denied from deleted or unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentResolution {
    /// Requested identity.
    pub item: ContentId,
    /// Only set for an available item.
    pub route: Option<ContentRoute>,
}

/// One batch, capped at the server's limit of 50. The same validated
/// request is used for encoding and correlating its response.
#[derive(Debug)]
pub struct ReferenceRequest {
    grant: FeatureGrant,
    query: ResolveMediaReferencesRequest,
}

impl ReferenceRequest {
    /// Supply a fresh request UUID and unique items under the current grant.
    pub fn new(
        grant: FeatureGrant,
        request_id: &str,
        items: &[ContentId],
    ) -> Result<Self, FeatureRequestError> {
        grant.validate()?;
        if items.is_empty()
            || items.len() > MEDIA_REFERENCES_LIMIT
            || items.iter().collect::<HashSet<_>>().len() != items.len()
        {
            return Err(FeatureRequestError::Invalid);
        }
        let query = ResolveMediaReferencesRequest {
            schema_version: VERSION,
            request_id: id(request_id)?,
            media_ids: items
                .iter()
                .map(ContentId::wire)
                .collect::<Result<_, _>>()?,
            expected: Some(MediaReferenceAuthority {
                account_id: id(&grant.account_id)?,
                server_id: id(&grant.server_id)?,
                policy_revision: grant.policy_revision,
                corpus_revision: grant.corpus_revision,
            }),
        };
        Ok(Self { grant, query })
    }

    /// A read-only POST, with the binding supplied in the expected stamp.
    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        FeatureRequest::new(
            FeatureMethod::Post,
            v1::media::RESOLVE_REFERENCES,
            MEDIA_REFERENCES_MAX_RESPONSE_BYTES,
        )
        .with_body(&self.query)
    }

    /// A partial, reordered or stale answer cannot establish absence.
    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ContentResolution>, ResponseError> {
        Ok(self
            .checked(status, retry_after, body)?
            .into_iter()
            .map(|(row, _)| row)
            .collect())
    }

    /// Verify the exact local series and the provider identity the user
    /// saw before submitting a channel follow command. A catalog alias is
    /// permitted only in the server's acknowledgement.
    pub fn decode_series(
        &self,
        tmdb: u64,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Option<ContentRoute>, ResponseError> {
        if tmdb == 0
            || !matches!(self.query.media_ids.as_slice(), [MediaID::Series(_)])
        {
            return Err(ResponseError::Malformed);
        }
        let mut rows = self.checked(status, retry_after, body)?;
        match rows.pop().map(|(row, media)| (row.route, media)) {
            Some((Some(route), Some(Media::Series(series))))
                if series.tmdb_id == tmdb =>
            {
                Ok(Some(route))
            }
            Some((None, None)) => Ok(None),
            _ => Err(ResponseError::Malformed),
        }
    }

    fn checked(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<(ContentResolution, Option<Media>)>, ResponseError> {
        let answer: ResolveMediaReferencesResponse = response::decode(
            status,
            retry_after,
            body,
            MEDIA_REFERENCES_MAX_RESPONSE_BYTES,
        )?;
        if answer.schema_version != VERSION
            || answer.request_id != self.query.request_id
            || self.query.expected.as_ref() != Some(&answer.authority)
            || answer.items.len() != self.query.media_ids.len()
        {
            return Err(ResponseError::Malformed);
        }
        answer
            .items
            .into_iter()
            .zip(&self.query.media_ids)
            .map(|(row, key)| {
                if row.media_id != *key {
                    return Err(ResponseError::Malformed);
                }
                let route = match (row.library_id, row.reference.as_ref()) {
                    (None, None) => None,
                    (Some(library), Some(media)) => {
                        Some(ContentRoute::checked(
                            &self.grant,
                            *key,
                            library,
                            media,
                        )?)
                    }
                    _ => return Err(ResponseError::Malformed),
                };
                Ok((
                    ContentResolution {
                        item: (*key).into(),
                        route,
                    },
                    row.reference,
                ))
            })
            .collect()
    }
}
