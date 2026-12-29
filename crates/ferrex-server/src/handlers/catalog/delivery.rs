use super::*;
use crate::handlers::{
    stream::{playback_cookie::bounded_body, stream_handlers::FileDelivery},
    users::auth::middleware::ValidatedAuthSessionContext,
};
use axum::http::HeaderMap;
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct ResourcePath {
    library: Uuid,
    item: Uuid,
    edition: Uuid,
    rendition: Uuid,
    part: Uuid,
    manifest_revision: i64,
    asset_revision: i64,
    #[serde(default)]
    kbps: Option<u16>,
}

impl ResourcePath {
    pub(super) fn request(
        &self,
        headers: &HeaderMap,
    ) -> Result<ResourceRequest, StatusCode> {
        let mut tokens = headers.get_all(LEASE_HEADER).iter();
        let lease_id = tokens
            .next()
            .and_then(|value| value.to_str().ok())
            .and_then(|s| Uuid::parse_str(s).ok())
            .filter(|_| tokens.next().is_none())
            .ok_or(StatusCode::NOT_FOUND)?;
        Ok(ResourceRequest {
            lease_id,
            target: ItemRef {
                library: LibraryId(self.library),
                item: ItemId(self.item),
            },
            edition: EditionId(self.edition),
            rendition: RenditionId(self.rendition),
            part: PartId(self.part),
            manifest_revision: self.manifest_revision,
            asset_revision: self.asset_revision,
        })
    }
}

pub(super) async fn resource(
    State(state): State<AppState>,
    Extension(conversions): Extension<super::audio::Conversions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
    Path(path): Path<ResourcePath>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let request = path.request(&headers)?;
    let repo = repository(&state);
    let resource = repo.resource(&corpus, &request).await.map_err(status)?;
    let deadline = repo
        .lease_deadline(&corpus, &request, session.session_id)
        .await
        .map_err(status)?;
    let (resource, deadline) = if path.kbps.is_some() || resource.cue.is_some()
    {
        if !catalog_features(state.config()).music
            || !resource.music
            || !resource.media_type.starts_with("audio/")
        {
            return Err(StatusCode::NOT_FOUND);
        }
        let converted = conversions
            .prepare(&state, &request, path.kbps, resource)
            .await?;
        // Cold conversion can outlive a grant or a library change.
        let fresh = repo
            .lease_deadline(&corpus, &request, session.session_id)
            .await
            .map_err(status)?;
        (converted, fresh)
    } else {
        (resource, deadline)
    };
    let content_type = if resource.media_type.starts_with("audio/")
        || resource.media_type.starts_with("video/")
    {
        &resource.media_type
    } else {
        "application/octet-stream"
    };
    let guard = move |body| {
        bounded_body(
            body,
            deadline,
            std::time::Duration::from_secs(5),
            move || {
                let (repo, corpus, request) =
                    (repo.clone(), corpus.clone(), request.clone());
                async move {
                    repo.lease_deadline(&corpus, &request, session.session_id)
                        .await
                        .ok()
                }
            },
        )
    };
    let delivery = FileDelivery {
        media_id: path.part,
        file: resource.file,
        content_type,
        expected_size: resource.byte_len,
    };
    delivery
        .respond(&state, &headers, guard)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[derive(Deserialize)]
pub(super) struct ImagePath {
    library: Uuid,
    item: Uuid,
    slot: ArtSlot,
    revision: i64,
}

pub(super) async fn artwork(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(path): Path<ImagePath>,
) -> Result<Response, StatusCode> {
    let request = ArtworkRequest {
        target: ItemRef {
            library: LibraryId(path.library),
            item: ItemId(path.item),
        },
        slot: path.slot,
        revision: path.revision,
    };
    let bytes = repository(&state)
        .artwork(&corpus, &request)
        .await
        .map_err(status)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}
