//! Playing a file that an origin has.
//!
//! Every app shows the sentence of an answer with status 422 when it asks how
//! to play a title. A player that gets nothing in the middle of it has its app
//! ask again, and that answer names another file, or says what is wrong.

use super::stream_handlers::{
    PlaybackHttpError, RangeRequest, parse_range_header, stream_content_type,
};
use crate::infra::{
    app_state::AppState,
    origins::{GetError, Holder},
};
use axum::{
    Json,
    body::Body,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::types::ApiResponse,
    database::{
        repositories::{
            origins::taken::{self, RemoteFile},
            playbacks::Viewer,
        },
        repository_ports::media_files::PlaybackMediaSource,
    },
};
use ferrex_sources::{SourceError, provider::Part};
use tracing::{error, info};

/// The file of an origin that is behind `source`.
pub(super) async fn find(
    state: &AppState,
    source: &PlaybackMediaSource,
) -> Result<RemoteFile, PlaybackHttpError> {
    let pool = state.postgres().pool().clone();
    let found =
        taken::remote_file(&pool, source.id)
            .await
            .map_err(|error| {
                error!(%error, "cannot find out where a file is");
                PlaybackHttpError::internal()
            })?;
    found.ok_or_else(PlaybackHttpError::media_unavailable)
}

/// What a viewer reads when an origin does not do its part.
pub(super) fn trouble(name: &str, error: &GetError) -> Response {
    let why = match error.code() {
        "source-offline" => {
            format!("This is on {name}, which does not answer right now.")
        }
        "source-busy" => {
            format!(
                "Every stream that {name} allows is in use. Try again later."
            )
        }
        "source-slow-down" => {
            format!("{name} asks for fewer requests. Try again in a while.")
        }
        "source-gone" => format!("{name} no longer has this title."),
        "source-off" | "source-sign-in" | "source-ended" | "source-waiting" => {
            format!(
                "This server has no access to {name} right now. An administrator \
             can look into it."
            )
        }
        "source-not-allowed" => format!(
            "This account may not watch from {name}. An administrator can \
             change that."
        ),
        "source-cannot-seek" => {
            format!("{name} only plays this from the beginning.")
        }
        _ => format!("{name} did not send this title."),
    };
    let status = StatusCode::UNPROCESSABLE_ENTITY;
    let code = [("x-media-error", error.code())];
    let body = Json(ApiResponse::<()>::error(why));
    let mut answer = (status, code, body).into_response();
    let no_store = header::HeaderValue::from_static("private, no-store");
    answer.headers_mut().insert(header::CACHE_CONTROL, no_store);
    answer
}

/// Sends a part of the file, or all of it.
pub(super) async fn deliver(
    state: &AppState,
    source: &PlaybackMediaSource,
    viewer: Viewer,
    headers: &HeaderMap,
    guard: impl FnOnce(Body) -> Body,
) -> Result<Response, PlaybackHttpError> {
    let file = find(state, source).await?;
    match send(state, &file, source, viewer, headers, guard).await {
        Ok(answer) => Ok(answer),
        Err(GetError::Store(error)) => {
            error!(%error, "cannot pass a file on");
            Err(PlaybackHttpError::internal())
        }
        Err(GetError::Vault(error)) => {
            error!(%error, "cannot open the login of a source");
            Err(PlaybackHttpError::internal())
        }
        Err(error) => {
            info!(file = %file.id, origin = %file.origin, reason = error.code(),
                "a source sent nothing");
            Err(PlaybackHttpError::typed(
                StatusCode::SERVICE_UNAVAILABLE,
                "internal",
                "Nothing comes from the source of this title right now.",
            ))
        }
    }
}

async fn send(
    state: &AppState,
    file: &RemoteFile,
    source: &PlaybackMediaSource,
    viewer: Viewer,
    headers: &HeaderMap,
    guard: impl FnOnce(Body) -> Body,
) -> Result<Response, GetError> {
    let holder = Holder::Viewer {
        user: viewer.user_id,
        device: viewer.device_session_id,
        file: source.id,
    };
    let origins = state.origins();
    let range = headers
        .get(header::RANGE)
        // Nobody can say whether it still is the same file, so nobody gets a
        // validator. Whoever has one all the same gets the whole file.
        .filter(|_| !headers.contains_key(header::IF_RANGE))
        .and_then(|range| range.to_str().ok());
    let total = match range {
        Some(_) => origins.size_of(file, holder.clone()).await?,
        None => file.size,
    };
    let answer = |status| {
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, stream_content_type(&source.path))
            .header(header::CACHE_CONTROL, "private, no-store")
    };
    let wanted = range.zip(total);
    let wanted = wanted.map(|(range, size)| parse_range_header(range, size));
    if matches!(wanted, Some(RangeRequest::Unsatisfiable)) {
        let size = total.unwrap_or_default();
        return Ok(answer(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{size}"))
            .header(header::ACCEPT_RANGES, "bytes")
            .body(Body::empty())
            .expect("a range that is not there"));
    }
    let range = match wanted {
        Some(RangeRequest::Satisfiable(range)) => Some(range),
        _ => None,
    };
    let part = match &range {
        Some(range) => Part {
            from: range.start,
            to: Some(range.end),
        },
        None => Part::default(),
    };
    let passing = origins.pass(file, holder, part).await?;
    let mut answer = match (&range, passing.total) {
        // The file is another one since somebody looked at its size.
        (Some(range), Some(size)) if range.end >= size => {
            return Err(SourceError::Gone.into());
        }
        (Some(range), size) => {
            let size = size.map_or("*".to_owned(), |size| size.to_string());
            let range = format!("bytes {}-{}/{size}", range.start, range.end);
            answer(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, range)
        }
        (None, _) => answer(StatusCode::OK),
    };
    let length = match &range {
        Some(range) => Some(range.end - range.start + 1),
        None => passing.total,
    };
    if let Some(length) = length {
        answer = answer.header(header::CONTENT_LENGTH, length);
    }
    if passing.seekable {
        answer = answer.header(header::ACCEPT_RANGES, "bytes");
    }
    let body = guard(Body::from_stream(passing.body));
    Ok(answer.body(body).expect("a part of a file"))
}
