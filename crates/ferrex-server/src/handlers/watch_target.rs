//! Shared typed watch-progress target boundary. Legacy read/mutation routes
//! retain their resolver; progress writes use the repository transaction boundary.
use crate::infra::app_state::AppState;
use axum::http::StatusCode;
use ferrex_model::VideoMediaType;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub(super) struct ResolvedWatchTarget {
    pub(super) logical_media_id: Uuid,
    pub(super) media_type: VideoMediaType,
    pub(super) last_media_uuid: Option<Uuid>,
}

fn parse_media_type_label(label: &str) -> Option<VideoMediaType> {
    match label.to_ascii_lowercase().as_str() {
        "movie" => Some(VideoMediaType::Movie),
        "series" => Some(VideoMediaType::Series),
        "season" => Some(VideoMediaType::Season),
        "episode" => Some(VideoMediaType::Episode),
        _ => None,
    }
}

pub(super) async fn resolve_watch_target(
    state: &AppState,
    media_id: Uuid,
    media_type: Option<VideoMediaType>,
    last_media_uuid: Option<Uuid>,
) -> Result<ResolvedWatchTarget, (StatusCode, String)> {
    let postgres = state.postgres();
    let pool = postgres.pool();

    if let Some(row) = sqlx::query!(
        r#"
        SELECT media_id, media_type::text AS "media_type!"
        FROM media_files
        WHERE id = $1
          AND is_available = TRUE
        "#,
        media_id
    )
    .fetch_optional(pool)
    .await
    .map_err(|e| watch_internal("Failed to resolve playable media id", e))?
    {
        let logical_media_id = row.media_id;
        let resolved_media_type = parse_media_type_label(&row.media_type)
            .ok_or_else(|| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Resolved media file had an unsupported media_type"
                        .to_string(),
                )
            })?;

        if let Some(requested) = media_type
            && requested != resolved_media_type
        {
            return Err((
                StatusCode::BAD_REQUEST,
                format!(
                    "media_type {:?} did not match resolved playback target {:?}",
                    requested, resolved_media_type
                ),
            ));
        }

        return Ok(ResolvedWatchTarget {
            logical_media_id,
            media_type: resolved_media_type,
            last_media_uuid: last_media_uuid.or(Some(media_id)),
        });
    }

    if let Some(media_type) = media_type {
        return Ok(ResolvedWatchTarget {
            logical_media_id: media_id,
            media_type,
            last_media_uuid,
        });
    }

    if sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM movie_references WHERE id = $1) AS "exists!""#,
        media_id
    )
    .fetch_one(pool)
    .await
    .map_err(|e| watch_internal("Failed to resolve movie watch target", e))? {
        return Ok(ResolvedWatchTarget {
            logical_media_id: media_id,
            media_type: VideoMediaType::Movie,
            last_media_uuid,
        });
    }

    if sqlx::query_scalar!(
        r#"SELECT EXISTS(SELECT 1 FROM episode_references WHERE id = $1) AS "exists!""#,
        media_id
    )
    .fetch_one(pool)
    .await
    .map_err(|e| watch_internal("Failed to resolve episode watch target", e))? {
        return Ok(ResolvedWatchTarget {
            logical_media_id: media_id,
            media_type: VideoMediaType::Episode,
            last_media_uuid,
        });
    }

    Err((
        StatusCode::BAD_REQUEST,
        format!(
            "Unable to resolve media {} to a logical movie/episode target",
            media_id
        ),
    ))
}

/// Log `err` and answer 500 with the fixed `context`, so repository and
/// driver error text never reaches the caller.
pub(super) fn watch_internal(
    context: &'static str,
    err: impl std::fmt::Debug,
) -> (StatusCode, String) {
    tracing::error!(error = ?err, "{context}");
    (StatusCode::INTERNAL_SERVER_ERROR, context.to_string())
}

/// Keep private repository failures out of HTTP bodies and hide denied targets.
pub(super) fn progress_write_error(
    error: ferrex_core::error::MediaError,
) -> (StatusCode, String) {
    use ferrex_core::error::MediaError;
    match error {
        MediaError::NotFound(_) => {
            (StatusCode::NOT_FOUND, "Media not found".into())
        }
        MediaError::InvalidMedia(message) => (StatusCode::BAD_REQUEST, message),
        MediaError::Conflict(message)
            if message == "watch_cleanup_alias_limit_exceeded" =>
        {
            (StatusCode::CONFLICT, message)
        }
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Watch progress unavailable".into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::watch_internal;
    use axum::http::StatusCode;
    use ferrex_core::error::MediaError;

    #[test]
    fn watch_internal_keeps_error_text_out_of_the_body() {
        for err in [
            MediaError::Database(sqlx::Error::PoolTimedOut),
            MediaError::Internal(
                "Failed to get watch progress: pool timed out".into(),
            ),
        ] {
            let (status, body) =
                watch_internal("Failed to get watch state", err);
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(body, "Failed to get watch state");
        }
    }
}
