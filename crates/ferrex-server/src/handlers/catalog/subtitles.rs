//! The same lease, login and corpus as the corresponding video part.
//! There is no public file namespace and no user-provided path resolution.
use super::{delivery::ResourcePath, *};
use crate::handlers::users::auth::middleware::ValidatedAuthSessionContext;
use axum::http::HeaderMap;
use ferrex_core::database::repositories::catalog::{Companions, TextTrack};
use ferrex_model::playback::facts::Label;
use ferrex_transcode::subtitles::{Sidecar, text_label};
use serde::Deserialize;

pub(super) fn routes() -> Router<AppState> {
    let base = route::RESOURCE;
    Router::new()
        .route(&format!("{base}/subtitles"), get(fetch))
        .route(&format!("{base}/subtitles/{{subtitle}}"), get(fetch))
        .route(
            &format!("{}/subtitles", route::PROFILE_FILE),
            get(profile_downloads::subtitles),
        )
        .route(
            &format!("{}/subtitles/{{subtitle}}", route::PROFILE_FILE),
            get(profile_downloads::subtitles),
        )
}

#[derive(Deserialize)]
pub(super) struct Selection {
    subtitle: Option<String>,
}

#[derive(Serialize)]
pub(super) struct OptionInfo {
    id: String,
    number: u32,
    format: &'static str,
    codec: &'static str,
    #[serde(flatten)]
    label: Label,
    external: bool,
}

pub(super) fn choice(track: TextTrack) -> OptionInfo {
    let mut label = text_label(&track.qualifiers);
    if label.title.is_none() {
        label.title =
            Some(format!("{} file", track.format.to_ascii_uppercase()));
    }
    OptionInfo {
        id: track.id,
        number: track.number,
        format: track.format,
        codec: match track.format {
            "srt" => "subrip",
            "vtt" => "webvtt",
            fmt => fmt,
        },
        label,
        external: true,
    }
}

pub(super) async fn load(
    source: &Companions,
    track: TextTrack,
) -> Result<Sidecar, StatusCode> {
    let data = source.bytes(&track).await.ok_or(StatusCode::NOT_FOUND)?;
    let label = text_label(&track.qualifiers);
    tokio::task::spawn_blocking(move || {
        Sidecar::parse(data, track.format, label.language.as_deref())
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .ok_or(StatusCode::UNPROCESSABLE_ENTITY)
}

async fn fetch(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
    Extension(rights): Extension<UserPermissions>,
    Path(path): Path<ResourcePath>,
    Path(selection): Path<Selection>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    require(&rights, permissions::MEDIA_STREAM)?;
    let request = path.request(&headers)?;
    let repo = repository(&state);
    let (_media, source) = repo
        .video_resource(&corpus, &request)
        .await
        .map_err(status)?;
    repo.lease_deadline(&corpus, &request, session.session_id)
        .await
        .map_err(status)?;
    let response = render(source, selection).await?;
    repo.lease_deadline(&corpus, &request, session.session_id)
        .await
        .map_err(status)?;
    Ok(response)
}

pub(super) async fn render(
    source: Companions,
    selection: Selection,
) -> Result<Response, StatusCode> {
    let tracks = source.tracks().await;
    let response = match selection.subtitle {
        Some(id) => {
            let track = tracks
                .into_iter()
                .find(|one| one.id == id)
                .ok_or(StatusCode::NOT_FOUND)?;
            let text = load(&source, track).await?.into_text();
            ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text)
                .into_response()
        }
        None => Json(tracks.into_iter().map(choice).collect::<Vec<_>>())
            .into_response(),
    };
    Ok(response)
}
