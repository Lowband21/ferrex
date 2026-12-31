use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::Utc;
use ferrex_core::api::types::ApiResponse;
use ferrex_core::database::repositories::playbacks::Viewer;
use ferrex_core::database::repository_ports::media_files::PlaybackMediaSource;
use ferrex_core::domain::content_access::AuthorizedCorpus;
use ferrex_core::domain::{
    users::auth::domain::{
        services::AuthenticationError, value_objects::SessionScope,
    },
    users::rbac::UserPermissions,
    users::user::User,
    watch::{WatchProgressInput, WatchProgressValidation},
};
use ferrex_core::error::MediaError;
use ferrex_model::{
    VideoMediaType,
    playback::{defaults::PlaybackDefaults, device::SubtitleFormat},
};
use ferrex_settings::{Settings, catalog::metadata};
use futures_util::StreamExt;
use serde::Deserialize;
use serde::Serialize;
use std::io::ErrorKind;

use tracing::{debug, error, warn};
use uuid::Uuid;

use super::media_body::media_stream_body;
use crate::{
    handlers::watch_target::progress_write_error, infra::app_state::AppState,
};

const MEDIA_ERROR_HEADER: HeaderName = HeaderName::from_static("x-media-error");
const CACHE_CONTROL_PRIVATE_NO_STORE: HeaderValue =
    HeaderValue::from_static("private, no-store");

/// Identify the generation of the open file, even after a same-sized
/// replacement between scans. No path, inode or timestamps go on the wire.
/// Without a file identity and high-resolution change times, omit the
/// validator so interrupted reads cannot be joined across generations.
#[cfg(unix)]
fn file_etag(
    media_id: Uuid,
    metadata: &std::fs::Metadata,
) -> Option<HeaderValue> {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::MetadataExt;

    if !metadata.is_file()
        || metadata.ino() == 0
        || (metadata.ctime_nsec() == 0 && metadata.mtime_nsec() == 0)
    {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(media_id.as_bytes());
    hash.update(metadata.dev().to_le_bytes());
    hash.update(metadata.ino().to_le_bytes());
    hash.update(metadata.len().to_le_bytes());
    hash.update(metadata.mtime().to_le_bytes());
    hash.update(metadata.mtime_nsec().to_le_bytes());
    hash.update(metadata.ctime().to_le_bytes());
    hash.update(metadata.ctime_nsec().to_le_bytes());
    HeaderValue::from_str(&format!("\"{:x}\"", hash.finalize())).ok()
}

#[cfg(not(unix))]
fn file_etag(_: Uuid, _: &std::fs::Metadata) -> Option<HeaderValue> {
    None
}

/// Only an exact, single strong tag can satisfy If-Range. We do not issue
/// Last-Modified, so dates and weak validators fall back to the full body.
fn range_allowed(headers: &HeaderMap, tag: Option<&HeaderValue>) -> bool {
    let mut conditions = headers.get_all(header::IF_RANGE).iter();
    let Some(condition) = conditions.next() else {
        return true;
    };
    conditions.next().is_none() && tag == Some(condition)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackHttpError {
    status: StatusCode,
    media_error: Option<&'static str>,
    message: &'static str,
}

impl PlaybackHttpError {
    pub(super) const fn typed(
        status: StatusCode,
        media_error: &'static str,
        message: &'static str,
    ) -> Self {
        Self {
            status,
            media_error: Some(media_error),
            message,
        }
    }

    pub(super) const fn plain(
        status: StatusCode,
        message: &'static str,
    ) -> Self {
        Self {
            status,
            media_error: None,
            message,
        }
    }

    const fn missing_token() -> Self {
        Self::plain(StatusCode::UNAUTHORIZED, "Missing token")
    }

    const fn invalid_token() -> Self {
        Self::plain(StatusCode::UNAUTHORIZED, "Invalid token")
    }

    pub(super) const fn media_not_found() -> Self {
        Self::typed(
            StatusCode::NOT_FOUND,
            "media-not-found",
            "Media not found.",
        )
    }

    pub(super) const fn media_unavailable() -> Self {
        Self::typed(
            StatusCode::GONE,
            "media-unavailable",
            "This media file is no longer available in the library.",
        )
    }

    const fn library_offline() -> Self {
        Self::typed(
            StatusCode::SERVICE_UNAVAILABLE,
            "library-offline",
            "The media library root is offline.",
        )
    }

    const fn file_missing() -> Self {
        Self::typed(
            StatusCode::NOT_FOUND,
            "file-missing",
            "The media file is missing on disk.",
        )
    }

    const fn file_inaccessible() -> Self {
        Self::typed(
            StatusCode::FORBIDDEN,
            "file-inaccessible",
            "The media file exists but is not accessible.",
        )
    }

    pub(super) const fn internal() -> Self {
        Self::typed(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Ferrex could not prepare playback for this media.",
        )
    }

    pub(super) fn from_open_error(error: &std::io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::file_missing(),
            ErrorKind::PermissionDenied => Self::file_inaccessible(),
            _ => Self::typed(
                StatusCode::SERVICE_UNAVAILABLE,
                "file-inaccessible",
                "The media file could not be opened for streaming.",
            ),
        }
    }
}

impl IntoResponse for PlaybackHttpError {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            Json(ApiResponse::<()>::error(self.message.to_string())),
        )
            .into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, CACHE_CONTROL_PRIVATE_NO_STORE);
        if let Some(media_error) = self.media_error {
            response.headers_mut().insert(
                MEDIA_ERROR_HEADER,
                HeaderValue::from_static(media_error),
            );
        }
        response
    }
}

/// Same split as the auth middleware: a database failure is a server error,
/// not an expired sign-in.
fn stream_auth_error(err: AuthenticationError) -> PlaybackHttpError {
    match err {
        AuthenticationError::InvalidCredentials
        | AuthenticationError::SecondFactorRequired
        | AuthenticationError::InvalidPin
        | AuthenticationError::TooManyFailedAttempts
        | AuthenticationError::DeviceNotFound
        | AuthenticationError::DeviceNotTrusted
        | AuthenticationError::SessionExpired
        | AuthenticationError::UserNotFound => {
            PlaybackHttpError::invalid_token()
        }
        AuthenticationError::DatabaseError(err) => {
            error!(?err, "failed to validate stream session");
            PlaybackHttpError::internal()
        }
    }
}

fn stream_corpus_error(err: MediaError) -> PlaybackHttpError {
    match err {
        MediaError::NotFound(_) => PlaybackHttpError::invalid_token(),
        err => {
            error!(?err, "failed to resolve stream content access");
            PlaybackHttpError::internal()
        }
    }
}

pub(super) async fn load_playback_source(
    state: &AppState,
    media_id: Uuid,
) -> Result<PlaybackMediaSource, PlaybackHttpError> {
    state
        .unit_of_work()
        .media_files_read
        .get_playback_source_by_id(&media_id)
        .await
        .map_err(|err| {
            error!(?err, %media_id, "failed to load playback media source");
            PlaybackHttpError::internal()
        })?
        .ok_or_else(PlaybackHttpError::media_not_found)
}

/// Whether the availability probe's stat counts the file as present.
///
/// `PermissionDenied` means a directory above the file is not searchable by
/// the server user, so the file may well be on disk: it is not missing. The
/// stream's `open()` then answers 403 `file-inaccessible`, as it already does
/// for an unreadable file. The probe must not answer that itself, because it
/// also gates the ticket, and clients read a 403 there as an access refusal.
fn probe_treats_as_present(probe: &std::io::Result<bool>) -> bool {
    match probe {
        Ok(present) => *present,
        Err(err) => err.kind() == ErrorKind::PermissionDenied,
    }
}

pub(super) async fn ensure_playback_source_available(
    state: &AppState,
    source: &PlaybackMediaSource,
) -> Result<(), PlaybackHttpError> {
    if !source.is_available {
        warn!(media_id = %source.id, "playback requested unavailable media file");
        return Err(PlaybackHttpError::media_unavailable());
    }

    if crate::infra::origins::is_remote(&source.path) {
        return Ok(());
    }

    // tokio::fs runs the stat on the blocking pool: a hung network mount
    // (the offline case this reports) must not stall a runtime worker.
    let probe = tokio::fs::try_exists(&source.path).await;
    if let Err(err) = &probe
        && err.kind() == ErrorKind::PermissionDenied
    {
        warn!(media_id = %source.id, path = ?source.path, "playback file is not accessible to the server");
    }
    if !probe_treats_as_present(&probe) {
        warn!(media_id = %source.id, path = ?source.path, "playback file not found on disk");
        if let Some(media_root) = state.config().media.root.as_ref()
            && !tokio::fs::try_exists(media_root).await.unwrap_or(false)
        {
            warn!(media_root = ?media_root, "media library root is offline");
            return Err(PlaybackHttpError::library_offline());
        }

        return Err(PlaybackHttpError::file_missing());
    }

    Ok(())
}

/// Content-Type for a media file, from its extension.
///
/// The scanner indexes extensions case-insensitively (`Movie.MKV`), so the
/// lookup lowercases too; otherwise those files go out as octet-stream.
pub(crate) fn stream_content_type(path: &std::path::Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("mp4") => "video/mp4",
        Some("mkv") => "video/x-matroska",
        Some("avi") => "video/x-msvideo",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("flv") => "video/x-flv",
        Some("wmv") => "video/x-ms-wmv",
        Some("m4v") => "video/x-m4v",
        Some("mpg") | Some("mpeg") => "video/mpeg",
        Some("3gp") => "video/3gpp",
        Some("ogv") => "video/ogg",
        Some("ts") => "video/mp2t",
        Some("mts") | Some("m2ts") => "video/mp2t",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Deserialize)]
pub struct ProgressReport {
    pub position: f32,
    pub duration: f32,
}

/// Stream media with automatic progress tracking.
#[derive(Deserialize)]
pub struct StreamAuthQuery {
    #[serde(default)]
    transcode_session: Option<Uuid>,
    #[serde(default)]
    asset: Option<String>,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    format: Option<SubtitleFormat>,
    #[serde(default)]
    access_token: Option<String>,
}

pub async fn stream_with_progress_handler(
    State(state): State<AppState>,
    Path(media_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<StreamAuthQuery>,
) -> Result<Response, PlaybackHttpError> {
    debug!("stream request");
    debug!("Requested media ID: {}", media_id);

    // An explicitly supplied credential never falls back to another authority.
    let (token, from_cookie) = super::playback_cookie::stream_credential(
        &headers,
        query.access_token.as_deref(),
    )
    .map_err(|_| PlaybackHttpError::invalid_token())?
    .ok_or_else(PlaybackHttpError::missing_token)?;
    let validated = state
        .auth_service()
        .validate_session_token(token)
        .await
        .map_err(stream_auth_error)?;
    if validated.playback_media_id.is_some_and(|id| id != media_id)
        || (from_cookie && validated.playback_media_id != Some(media_id))
    {
        return Err(PlaybackHttpError::invalid_token());
    }
    // Only somebody who may play gets a ticket. A login has to show it here.
    if validated.scope == SessionScope::Full || validated.pin_authenticated {
        let permissions = state
            .unit_of_work()
            .rbac
            .get_user_permissions(validated.user_id)
            .await
            .map_err(|_| PlaybackHttpError::internal())?;
        super::playback::may_play(&permissions)?;
    }
    let corpus = state
        .unit_of_work()
        .content_access
        .resolve_corpus(validated.user_id)
        .await
        .map_err(stream_corpus_error)?;
    if !state
        .unit_of_work()
        .content_access
        .ensure_file_access(&corpus, media_id)
        .await
        .map_err(|_| PlaybackHttpError::internal())?
    {
        return Err(PlaybackHttpError::media_not_found());
    }

    let guard = |body| {
        if validated.playback_media_id.is_some() {
            super::playback_cookie::guard_body(
                body,
                state.clone(),
                token.to_owned(),
                media_id,
                validated.expires_at,
            )
        } else {
            body
        }
    };
    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let viewer = Viewer {
        user_id: validated.user_id,
        device_session_id: validated.device_session_id,
        media_file_id: media_id,
    };
    // Another file of the title can play in the place of this one.
    let plays = state.playbacks().plays(viewer).await.map_err(|error| {
        error!(%media_id, %error, "nobody knows which file plays");
        PlaybackHttpError::internal()
    })?;
    if let Some(name) = query.subtitle {
        let format = query.format.unwrap_or(SubtitleFormat::WebVtt);
        let response =
            super::playback::subtitles(&state, plays, name, format, range)
                .await?;
        let (parts, body) = response.into_parts();
        return Ok(Response::from_parts(parts, guard(body)));
    }
    if let Some(session) = query.transcode_session {
        let user = validated.user_id;
        let name = query.asset.as_deref().unwrap_or("main.m3u8");
        let response = super::playback::asset(
            &state, user, media_id, session, name, range,
        )
        .await?;
        let (parts, body) = response.into_parts();
        return Ok(Response::from_parts(parts, guard(body)));
    }

    let media_file = load_playback_source(&state, plays).await?;
    debug!(
        "Found playback source: {:?} (path: {:?})",
        media_file.filename, media_file.path
    );
    if let Err(gone) =
        ensure_playback_source_available(&state, &media_file).await
    {
        let user = validated.user_id;
        if !super::playback::has_others(&state, user, plays).await? {
            return Err(gone);
        }
        // Apps ask how to play the title after this one, and then something
        // else steps in.
        return Err(PlaybackHttpError::typed(
            StatusCode::SERVICE_UNAVAILABLE,
            "internal",
            "The file that played is not there any more.",
        ));
    }

    let content_type = stream_content_type(&media_file.path);
    debug!("Content-Type: {}", content_type);

    let loading = state.playbacks().loads(viewer);
    let loading = loading.ok_or(PlaybackHttpError::typed(
        StatusCode::FORBIDDEN,
        "stopped",
        super::playback::STOPPED,
    ))?;
    // They watch for as long as they read the answer.
    let counted = |body| {
        let stop = loading.stop().cancelled_owned();
        let body = guard(body).into_data_stream().take_until(stop);
        let body = body.map(move |part| {
            let _ = &loading;
            part
        });
        axum::body::Body::from_stream(body)
    };
    if crate::infra::origins::is_remote(&media_file.path) {
        return super::remote::deliver(
            &state,
            &media_file,
            viewer,
            &headers,
            counted,
        )
        .await;
    }
    let file = tokio::fs::File::open(&media_file.path).await.map_err(|e| {
        warn!("Failed to open file {:?}: {}", media_file.path, e);
        PlaybackHttpError::from_open_error(&e)
    })?;
    FileDelivery {
        media_id,
        file,
        content_type,
        expected_size: media_file.size,
    }
    .respond(&state, &headers, counted)
    .await
}

/// The caller authorizes and opens one descriptor. Content length, range
/// validation, ETag and shutdown use that same descriptor for every family.
pub(crate) struct FileDelivery<'a> {
    pub media_id: Uuid,
    pub file: tokio::fs::File,
    pub content_type: &'a str,
    pub expected_size: u64,
}
impl FileDelivery<'_> {
    pub async fn respond(
        self,
        state: &AppState,
        headers: &HeaderMap,
        guard: impl FnOnce(axum::body::Body) -> axum::body::Body,
    ) -> Result<Response, PlaybackHttpError> {
        let Self {
            media_id,
            file,
            content_type,
            expected_size,
        } = self;
        // Size the response from the handle that supplies the body: the scanned
        // size is stale once a file is replaced in place or still being written.
        let metadata = file
            .metadata()
            .await
            .map_err(|e| PlaybackHttpError::from_open_error(&e))?;
        let file_size = metadata.len();
        let tag = file_etag(media_id, &metadata);
        if file_size != expected_size {
            debug!(%media_id, scanned = expected_size, actual = file_size,
            "media file size changed since the last scan");
        }

        let range_request = headers
            .get(header::RANGE)
            .filter(|_| range_allowed(headers, tag.as_ref()))
            .and_then(|value| value.to_str().ok())
            .map_or(RangeRequest::Ignored, |range_str| {
                parse_range_header(range_str, file_size)
            });

        if range_request == RangeRequest::Unsatisfiable {
            debug!("Unsatisfiable range request for {} bytes", file_size);
            return Ok(Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{file_size}"))
                .header(header::ACCEPT_RANGES, "bytes")
                .header("Cache-Control", "private, no-store")
                .body(axum::body::Body::empty())
                .expect("failed to build RANGE_NOT_SATISFIABLE response"));
        }

        let mut builder = Response::builder()
            .header(header::CONTENT_TYPE, content_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, CACHE_CONTROL_PRIVATE_NO_STORE)
            .header(header::CONNECTION, "keep-alive");
        if let Some(tag) = tag {
            builder = builder.header(header::ETAG, tag);
        }
        if let RangeRequest::Satisfiable(range) = range_request {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};

            debug!(
                "Range request: {}-{}/{}",
                range.start, range.end, file_size
            );
            let mut file = file;
            if let Err(e) =
                file.seek(std::io::SeekFrom::Start(range.start)).await
            {
                warn!("Failed to seek in file: {}", e);
                return Err(PlaybackHttpError::internal());
            }

            let content_length = range.end - range.start + 1;
            let limited_file = file.take(content_length);
            let body = media_stream_body(
                limited_file,
                state.context().shutdown_token(),
                media_id,
                range.start,
                content_length,
            );

            return Ok(builder
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_LENGTH, content_length.to_string())
                .header(
                    header::CONTENT_RANGE,
                    format!(
                        "bytes {}-{}/{}",
                        range.start, range.end, file_size
                    ),
                )
                .body(guard(body))
                .expect("failed to build PARTIAL_CONTENT response"));
        }

        // Bounded as well, so a file that grows mid-stream cannot overrun the
        // declared Content-Length.
        let body = media_stream_body(
            tokio::io::AsyncReadExt::take(file, file_size),
            state.context().shutdown_token(),
            media_id,
            0,
            file_size,
        );
        Ok(builder
            .status(StatusCode::OK)
            .header(header::CONTENT_LENGTH, file_size.to_string())
            .body(guard(body))
            .expect("failed to build OK response"))
    }
}

/// HLS assets and direct files implement the same single-range semantics.
pub(super) fn asset_bytes_response(
    bytes: axum::body::Bytes,
    content_type: &'static str,
    range: Option<&str>,
) -> Response {
    let size = bytes.len() as u64;
    let selected = range.map_or(RangeRequest::Ignored, |value| {
        parse_range_header(value, size)
    });
    let builder = Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, CACHE_CONTROL_PRIVATE_NO_STORE)
        .header(header::ACCEPT_RANGES, "bytes");
    match selected {
        RangeRequest::Unsatisfiable => builder
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{size}"))
            .body(axum::body::Body::empty()),
        RangeRequest::Satisfiable(range) => {
            let bytes = bytes.slice(range.start as usize..=range.end as usize);
            builder
                .status(StatusCode::PARTIAL_CONTENT)
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {}-{}/{size}", range.start, range.end),
                )
                .header(header::CONTENT_LENGTH, bytes.len())
                .body(axum::body::Body::from(bytes))
        }
        RangeRequest::Ignored => builder
            .header(header::CONTENT_LENGTH, size)
            .body(axum::body::Body::from(bytes)),
    }
    .expect("valid static media headers")
}

#[derive(Serialize)]
pub struct PlaybackTicketResponse {
    pub access_token: String,
    pub expires_in: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cookie_name: Option<&'static str>,
    pub playback_defaults: PlaybackDefaults,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_sequence:
        Option<ferrex_core::api::types::catalog::EpisodeSequence>,
}

/// Issue a short-lived playback token suitable for query-string embedding.
///
/// Tickets intentionally reuse persisted `SessionScope::Playback` sessions
/// rather than a media-bound token table so expiry, revocation, and device
/// binding stay on the existing auth path. The general auth middleware rejects
/// playback-scoped sessions for account/admin APIs; only this stream endpoint
/// accepts them for media delivery.
///
/// With `transport=cookie_v1` the credential is a native, media- and
/// login-bound grant with a five-minute window. Requesting it again with the
/// same login while it is live returns the same `access_token` with a new
/// `expires_in`, so a player keeps its cookie; after it lapses, is revoked or
/// the login rotates, the response carries a new value.
pub async fn playback_ticket_handler(
    State(state): State<AppState>,
    Extension(permissions): Extension<UserPermissions>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(user): Extension<User>,
    Extension(auth): Extension<
        crate::handlers::users::auth::middleware::ValidatedAuthSessionContext,
    >,
    Path(media_id): Path<Uuid>,
    Query(options): Query<super::playback_cookie::TicketOptions>,
    headers: HeaderMap,
) -> Result<Response, PlaybackHttpError> {
    super::playback::may_play(&permissions)?;
    if !state
        .unit_of_work()
        .content_access
        .ensure_file_access(&corpus, media_id)
        .await
        .map_err(|_| PlaybackHttpError::internal())?
    {
        return Err(PlaybackHttpError::media_not_found());
    }

    let media_file = load_playback_source(&state, media_id).await?;
    if let Err(gone) =
        ensure_playback_source_available(&state, &media_file).await
        && !super::playback::has_others(&state, user.id, media_id).await?
    {
        return Err(gone);
    }

    let episode_sequence = crate::handlers::catalog::repository(&state)
        .playback_sequence(&corpus, media_id)
        .await
        .map_err(|error| match error {
            MediaError::NotFound(_) => PlaybackHttpError::media_not_found(),
            _ => PlaybackHttpError::internal(),
        })?;
    let native = options.transport.is_some();
    let (access_token, expires_at) = if native {
        // The login token keys the grant, so asking again with the same login
        // renews the grant the player already holds instead of replacing it.
        let login = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or_else(PlaybackHttpError::invalid_token)?;
        let credential = state
            .auth_service()
            .issue_playback_credential(
                user.id,
                auth.session_id,
                login,
                media_id,
            )
            .await
            .map_err(stream_auth_error)?;
        (credential.value, credential.expires_at)
    } else {
        // Preserve the existing Android/desktop ticket lifetime and rotation behavior.
        let token = state
            .auth_service()
            .issue_playback_ticket(
                user.id,
                auth.session_id,
                chrono::Duration::hours(6),
            )
            .await
            .map_err(stream_auth_error)?;
        (token.as_str().to_owned(), token.expires_at())
    };
    let expires_in = (expires_at - Utc::now()).num_seconds().max(0);
    let body = PlaybackTicketResponse {
        access_token,
        expires_in,
        transport: native.then_some("cookie_v1"),
        cookie_name: native.then_some(super::playback_cookie::COOKIE_NAME),
        playback_defaults: playback_defaults(&user, &state.settings()),
        episode_sequence,
    };

    let mut response = axum::Json(ApiResponse::success(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, CACHE_CONTROL_PRIVATE_NO_STORE);
    Ok(response)
}

/// What this account hears and reads unless it says otherwise.
pub(super) fn playback_defaults(
    user: &User,
    settings: &Settings,
) -> PlaybackDefaults {
    let subtitles = &user.preferences.subtitle_preferences;
    PlaybackDefaults {
        language: settings.get(&metadata::LANGUAGE),
        region: settings.get(&metadata::REGION),
        subtitle_mode: subtitles.effective_mode(),
    }
}

/// Report playback progress during streaming
pub async fn report_progress_handler(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(_user): Extension<User>,
    Path((media_type, media_id)): Path<(VideoMediaType, Uuid)>,
    Json(progress): Json<ProgressReport>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .unit_of_work()
        .watch_status
        .update_watch_progress_authorized(
            &corpus,
            &WatchProgressInput {
                media_id,
                media_type: Some(media_type),
                position: progress.position,
                duration: progress.duration,
                last_media_uuid: None,
                validation: WatchProgressValidation::ExistingStreaming,
            },
        )
        .await
        .map_err(progress_write_error)?;

    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ByteRange {
    pub(super) start: u64,
    pub(super) end: u64,
}

/// How a `Range` header applies to a file of a known size.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RangeRequest {
    /// Serve these bytes with 206.
    Satisfiable(ByteRange),
    /// A valid single range that selects no byte of the file: answer 416.
    Unsatisfiable,
    /// Not a single byte range this handler serves: send the full body.
    Ignored,
}

pub(super) fn parse_range_header(
    range_str: &str,
    file_size: u64,
) -> RangeRequest {
    if !range_str.starts_with("bytes=") {
        return RangeRequest::Ignored;
    }

    let range_part = &range_str[6..];
    let parts: Vec<&str> = range_part.split('-').collect();
    if parts.len() != 2 || range_part.contains(',') {
        return RangeRequest::Ignored;
    }

    if parts[0].is_empty() {
        // Suffix form `bytes=-N`: the last N bytes; N is a length, not an end.
        let Ok(suffix_len) = parts[1].parse::<u64>() else {
            return RangeRequest::Ignored;
        };
        if file_size == 0 {
            return RangeRequest::Ignored;
        }
        if suffix_len == 0 {
            return RangeRequest::Unsatisfiable;
        }
        return RangeRequest::Satisfiable(ByteRange {
            start: file_size.saturating_sub(suffix_len),
            end: file_size - 1,
        });
    }

    let Ok(start) = parts[0].parse::<u64>() else {
        return RangeRequest::Ignored;
    };

    // An open end (`bytes=N-`) runs to the end of the file.
    let end = if parts[1].is_empty() {
        u64::MAX
    } else if let Ok(end) = parts[1].parse::<u64>() {
        end
    } else {
        return RangeRequest::Ignored;
    };

    if start > end || file_size == 0 {
        return RangeRequest::Ignored;
    }
    if start >= file_size {
        return RangeRequest::Unsatisfiable;
    }
    RangeRequest::Satisfiable(ByteRange {
        start,
        end: end.min(file_size - 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(header: &str, file_size: u64) -> Option<(u64, u64)> {
        match parse_range_header(header, file_size) {
            RangeRequest::Satisfiable(r) => Some((r.start, r.end)),
            _ => None,
        }
    }

    #[test]
    fn stream_auth_database_failures_are_server_errors() {
        let db = stream_auth_error(AuthenticationError::DatabaseError(
            anyhow::anyhow!("pool timed out"),
        ));
        assert_eq!(db.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(db.media_error, Some("internal"));
        for err in [
            AuthenticationError::SessionExpired,
            AuthenticationError::InvalidCredentials,
        ] {
            assert_eq!(
                stream_auth_error(err),
                PlaybackHttpError::invalid_token()
            );
        }

        assert_eq!(
            stream_corpus_error(MediaError::NotFound("user".into())),
            PlaybackHttpError::invalid_token()
        );
        assert_eq!(
            stream_corpus_error(MediaError::Internal("pool".into())).status,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn permission_denied_probe_is_left_to_the_stream_open() {
        use std::io::Error;

        assert!(probe_treats_as_present(&Ok(true)));
        assert!(probe_treats_as_present(&Err(Error::from(
            ErrorKind::PermissionDenied
        ))));
        assert!(!probe_treats_as_present(&Ok(false)));
        assert!(!probe_treats_as_present(&Err(Error::from(
            ErrorKind::NotFound
        ))));
        assert!(!probe_treats_as_present(&Err(Error::other("io"))));

        // The stream's open() is what reports the fault to the client.
        let denied = PlaybackHttpError::from_open_error(&Error::from(
            ErrorKind::PermissionDenied,
        ));
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        assert_eq!(denied.media_error, Some("file-inaccessible"));
    }

    #[test]
    fn content_type_ignores_extension_case() {
        let content_type =
            |path: &str| stream_content_type(std::path::Path::new(path));
        assert_eq!(content_type("/m/Movie.MKV"), "video/x-matroska");
        assert_eq!(content_type("/m/Clip.Mp4"), "video/mp4");
        assert_eq!(content_type("/m/a.M2TS"), "video/mp2t");
        assert_eq!(content_type("/m/a.mkv"), "video/x-matroska");
        assert_eq!(content_type("/m/payload.bin"), "application/octet-stream");
        assert_eq!(content_type("/m/noext"), "application/octet-stream");
    }

    #[test]
    fn suffix_range_selects_the_last_bytes() {
        assert_eq!(range("bytes=-4", 10), Some((6, 9)));
        assert_eq!(range("bytes=-6", 10), Some((4, 9)));
        assert_eq!(range("bytes=-500", 100), Some((0, 99)));
    }

    #[test]
    fn bounded_range_is_unchanged() {
        assert_eq!(range("bytes=2-5", 10), Some((2, 5)));
        assert_eq!(range("bytes=9-", 10), Some((9, 9)));
    }

    #[test]
    fn range_selecting_no_byte_is_unsatisfiable() {
        for header in ["bytes=10-", "bytes=20-25", "bytes=-0"] {
            assert_eq!(
                parse_range_header(header, 10),
                RangeRequest::Unsatisfiable,
                "{header}"
            );
        }
    }

    #[test]
    fn invalid_or_multi_ranges_are_ignored() {
        for (header, file_size) in [
            ("bytes=5-2", 10),
            ("bytes=0-1,4-5", 10),
            ("bytes=0-1,4", 10),
            ("items=0-1", 10),
            ("bytes=-4", 0),
            ("bytes=0-", 0),
        ] {
            assert_eq!(
                parse_range_header(header, file_size),
                RangeRequest::Ignored,
                "{header} on {file_size} bytes"
            );
        }
    }
}
