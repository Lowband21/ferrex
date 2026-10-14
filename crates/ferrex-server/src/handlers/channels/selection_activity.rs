//! Versioned settings/history seam. Capability activation is separately owned.
use super::*;
use axum::extract::rejection::{JsonRejection, QueryRejection};

fn query<T>(
    value: Result<Query<T>, QueryRejection>,
) -> Result<T, ChannelTransportError> {
    value
        .map(|Query(value)| value)
        .map_err(|_| AppError::bad_request("channel_request_invalid").into())
}
fn validate(
    query: &SelectionActivityQueryV1,
    activity: bool,
) -> Result<ChannelNegotiation, ChannelTransportError> {
    if query.version != Some(1) {
        return Err(AppError::conflict(if activity {
            "channel_activity_upgrade_required"
        } else {
            "channel_independent_selection_upgrade_required"
        })
        .into());
    }
    if query.personal_channels_version != Some(PERSONAL_CHANNELS_VERSION) {
        return Err(
            AppError::conflict("channel_personal_upgrade_required").into()
        );
    }
    if query.collection_source_version != Some(COLLECTION_SOURCE_VERSION) {
        return Err(
            AppError::conflict("channel_source_upgrade_required").into()
        );
    }
    let limit = query.limit.unwrap_or(if activity { 20 } else { 50 });
    if limit == 0 || limit > if activity { 50 } else { 100 } {
        return Err(AppError::bad_request("channel_request_invalid").into());
    }
    Ok(ChannelNegotiation {
        personal_channels_version: query.personal_channels_version,
        collection_source_version: query.collection_source_version,
    })
}
async fn available(activity: bool) -> Result<(), ChannelTransportError> {
    let primary = super::capabilities().await.0.data.ok_or_else(|| {
        AppError::internal("Channel capabilities unavailable")
    })?;
    let descriptor = super::standard_desktop_capabilities(Query(
        StandardDesktopChannelsQueryV1 { version: 1 },
    ))
    .await?
    .0
    .data
    .ok_or_else(|| AppError::internal("Channel capabilities unavailable"))?;
    let supported = primary.personal_channels.is_some_and(|personal| {
        personal.version == PERSONAL_CHANNELS_VERSION
            && (activity
                || personal
                    .progress_policies
                    .contains(&ChannelProgressPolicy::Independent))
    }) && if activity {
        descriptor.recent_activity_version == Some(1)
    } else {
        descriptor.independent_selection_version == Some(1)
    };
    if !supported {
        return Err(AppError::conflict(if activity {
            "channel_activity_unavailable"
        } else {
            "channel_independent_selection_unavailable"
        })
        .into());
    }
    Ok(())
}
pub async fn independent_selections(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    raw: Result<Query<SelectionActivityQueryV1>, QueryRejection>,
) -> Result<Json<ApiResponse<IndependentSelectionsV1>>, ChannelTransportError> {
    let query = query(raw)?;
    validate(&query, false)?;
    available(false).await?;
    Ok(Json(ApiResponse::success(
        repo(&state)
            .independent_selections(user.id, id, query)
            .await?,
    )))
}
pub async fn selection_preview(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    raw: Result<Query<SelectionPreviewQueryV1>, QueryRejection>,
    body: Result<Json<SelectionAwarePersonalPreviewRequestV1>, JsonRejection>,
) -> Result<
    Json<ApiResponse<SelectionAwarePersonalPreviewV1>>,
    ChannelTransportError,
> {
    let query = query(raw)?;
    let request = body
        .map(|Json(request)| request)
        .map_err(|_| AppError::bad_request("channel_request_invalid"))?;
    if request.version != 1 {
        return Err(AppError::conflict(
            "channel_independent_selection_upgrade_required",
        )
        .into());
    }
    let negotiation = validate(
        &SelectionActivityQueryV1 {
            version: query.version,
            personal_channels_version: query.personal_channels_version,
            collection_source_version: query.collection_source_version,
            ..Default::default()
        },
        false,
    )?;
    available(false).await?;
    Ok(Json(ApiResponse::success(
        repo(&state)
            .selection_preview(user.id, request, negotiation)
            .await?,
    )))
}
pub async fn activity(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<Uuid>,
    raw: Result<Query<SelectionActivityQueryV1>, QueryRejection>,
) -> Result<Json<ApiResponse<ChannelActivityPageV1>>, ChannelTransportError> {
    let query = query(raw)?;
    validate(&query, true)?;
    available(true).await?;
    Ok(Json(ApiResponse::success(
        repo(&state).channel_activity(user.id, id, query).await?,
    )))
}
