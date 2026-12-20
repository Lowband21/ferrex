package com.ferrex.android.core.channels

/** A starting point supplies editable settings. The owner must still choose
 * sources, independent initialization and a confirmed preview. */
internal fun StandardDesktopChannelsCapabilityV1?.reruns(capabilities: ChannelCapabilities?): ChannelPresetDescriptorV1? {
    if (this?.version != 1 || capabilities?.personalSupported != true) return null
    val personal = capabilities.personal_channels ?: return null
    return presets.singleOrNull { it.preset == ChannelPresetV1.FavoriteReruns }?.takeIf {
        it.source_order == SourceOrder.ShuffledRounds && it.source_order in personal.source_orders &&
            it.turn_length == TurnLength.OneItem && it.turn_length.wireKind in personal.turn_lengths &&
            it.source_defaults == ChannelPresetSourceDefaultsV1(ProgressPolicy.Independent,
                IndependentStart.Beginning, CaughtUp.Repeat, CollectionProcessing.AfterTurn) &&
            CaughtUp.Repeat in personal.caught_up && CollectionProcessing.AfterTurn in personal.collection_processing
    }
}

internal fun newPersonalDraft(capabilities: ChannelCapabilities?, reruns: ChannelPresetDescriptorV1? = null): ChannelAuthoringDraft.Personal? {
    if (capabilities?.personalSupported != true) return null
    val personal = capabilities.personal_channels ?: return null
    val order = reruns?.source_order ?: SourceOrder.ShuffledRounds.takeIf { it in personal.source_orders }
        ?: personal.source_orders.firstOrNull() ?: return null
    val length = reruns?.turn_length ?: when {
        "one_item" in personal.turn_lengths -> TurnLength.OneItem
        "episode_count" in personal.turn_lengths -> TurnLength.EpisodeCount(minOf(2, personal.max_turn_items))
        "approximate_time" in personal.turn_lengths -> TurnLength.ApproximateTime(2_700_000L)
        else -> return null
    }
    return ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = PersonalChannelDraft(
        if (reruns == null) "" else "Favorite reruns", order, length, emptyList())))
}

internal fun ChannelAuthoringChoices.newSource(defaults: ChannelPresetSourceDefaultsV1?): ChannelSourceSettings? {
    val progress = defaults?.progress_policy?.takeIf { it in this.progress } ?: ProgressPolicy.Ordinary.takeIf { it in this.progress }
        ?: progress.firstOrNull() ?: return null
    val processing = defaults?.collection_processing?.takeIf { it in this.processing } ?: CollectionProcessing.AfterTurn.takeIf { it in this.processing }
        ?: processing.firstOrNull() ?: return null
    val caughtUp = defaults?.caught_up?.takeIf { it in this.caughtUp && (it != CaughtUp.Repeat || progress == ProgressPolicy.Independent) }
        ?: CaughtUp.Wait.takeIf { it in this.caughtUp } ?: caughtUp.firstOrNull() ?: return null
    return ChannelSourceSettings(processing, progress, startingPoint = null, caughtUp = caughtUp)
}
