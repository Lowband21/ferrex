//! Read-only desktop entry descriptors and Home display summaries.
use super::*;

pub async fn standard_desktop_capabilities(
    Query(query): Query<StandardDesktopChannelsQueryV1>,
) -> Result<
    Json<ApiResponse<StandardDesktopChannelsCapabilityV1>>,
    ChannelTransportError,
> {
    if query.version != STANDARD_DESKTOP_CHANNELS_VERSION {
        return Err(AppError::conflict(
            "channel_standard_desktop_upgrade_required",
        )
        .into());
    }
    // Use the actual primary producer so this leaf cannot promote M2 by itself.
    let primary = super::capabilities().await.0.data.ok_or_else(|| {
        AppError::internal("Channel capabilities unavailable")
    })?;
    let mut presets = Vec::new();
    if let Some(personal) = primary.personal_channels.filter(|personal| {
        personal.version == PERSONAL_CHANNELS_VERSION
            && personal
                .source_orders
                .contains(&SourceOrder::ShuffledRounds)
            && personal
                .turn_lengths
                .iter()
                .any(|length| length == "one_item")
            && personal.max_sources > 0
            && personal.max_turn_items > 0
    }) {
        if personal.follow
            && personal.identified_ordinary_viewings
            && personal
                .progress_policies
                .contains(&ChannelProgressPolicy::Ordinary)
            && personal.caught_up.contains(&CaughtUpBehavior::Wait)
            && personal
                .collection_processing
                .contains(&CollectionProcessing::AfterEpisode)
        {
            presets.push(PresetDescriptorV1 {
                preset: ChannelPresetV1::Following,
                source_order: SourceOrder::ShuffledRounds,
                turn_length: TurnLength::OneItem,
                source_defaults: PresetSourceDefaultsV1 {
                    progress_policy: ChannelProgressPolicy::Ordinary,
                    independent_start: None,
                    caught_up: CaughtUpBehavior::Wait,
                    collection_processing: CollectionProcessing::AfterEpisode,
                },
            });
        }
        if personal
            .progress_policies
            .contains(&ChannelProgressPolicy::Independent)
            && personal
                .independent_start
                .contains(&IndependentStart::Beginning)
            && personal
                .independent_start
                .contains(&IndependentStart::FromOrdinary)
            && personal.caught_up.contains(&CaughtUpBehavior::Repeat)
            && personal
                .collection_processing
                .contains(&CollectionProcessing::AfterTurn)
            && primary.collection_source.is_some_and(|source| {
                source.version == COLLECTION_SOURCE_VERSION
            })
        {
            presets.push(PresetDescriptorV1 {
                preset: ChannelPresetV1::FavoriteReruns,
                source_order: SourceOrder::ShuffledRounds,
                turn_length: TurnLength::OneItem,
                source_defaults: PresetSourceDefaultsV1 {
                    progress_policy: ChannelProgressPolicy::Independent,
                    independent_start: Some(IndependentStart::Beginning),
                    caught_up: CaughtUpBehavior::Repeat,
                    collection_processing: CollectionProcessing::AfterTurn,
                },
            });
        }
    }
    Ok(Json(ApiResponse::success(
        StandardDesktopChannelsCapabilityV1 {
            version: STANDARD_DESKTOP_CHANNELS_VERSION,
            presets,
            home_summaries_version: Some(HOME_CHANNEL_SUMMARIES_VERSION),
            independent_selection_version: None,
            recent_activity_version: None,
        },
    )))
}

pub async fn home_summaries(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Query(negotiation): Query<ChannelNegotiation>,
    Json(request): Json<HomeChannelSummariesRequestV1>,
) -> Result<Json<ApiResponse<HomeChannelSummariesV1>>, ChannelTransportError> {
    validate_negotiation(negotiation)?;
    Ok(Json(ApiResponse::success(
        repo(&state)
            .home_channel_summaries(user.id, request, negotiation)
            .await?,
    )))
}
