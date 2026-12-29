package com.ferrex.android.tv.ui.channels

import com.ferrex.android.core.channels.*

/** Root dispatches on its retained main scope; the shared feature chooses the command/retry. */
internal data class TvChannelPlaybackActions(
    val play: ((TvChannelPlaybackIntent) -> Boolean)? = null,
    val nextTurn: ((TvChannelPlaybackIntent) -> Boolean)? = null,
    val details: ((TvChannelItemIntent) -> Unit)? = null,
    val startUpdated: ((UpdatedChannelLineup) -> Boolean)? = null,
    val playOption: ((ChannelFeatureFence, ChannelPlayChoice) -> Boolean)? = null,
)

/** Foundation injects the feature using runtimeBinding.controller, never a second controller. */
internal data class TvChannelFeatureBindings(
    val feature: ChannelFeatureAdapter,
    val playLocal: ((ChannelFeatureFence) -> Boolean)? = null,
    val nextTurn: ((ChannelFeatureFence) -> Boolean)? = null,
    val details: ((TvChannelItemIntent) -> Unit)? = null,
    val startUpdated: ((UpdatedChannelLineup) -> Boolean)? = null,
    val captureHomePlay: com.ferrex.android.ui.home.HomeChannelLocalPlayFactory? = null,
    val retryRecovery: ((ChannelFeatureFence, ChannelPendingRecord, ChannelSourceAction?, () -> Boolean) -> Boolean)? = null,
    val playOption: ((ChannelFeatureFence, ChannelPlayChoice) -> Boolean)? = null,
)

/** Fenced UI intents retain the owner's explicit finite/personal reads, never executable permits. */
internal sealed interface TvChannelPlaybackIntent {
    val fence: ChannelFeatureFence
    data class Finite(override val fence: ChannelFeatureFence, val board: ChannelBoardReadModel.Finite) : TvChannelPlaybackIntent
    data class Personal(override val fence: ChannelFeatureFence, val board: ChannelBoardReadModel.Personal) : TvChannelPlaybackIntent
}

internal sealed interface TvChannelItemIntent {
    val fence: ChannelFeatureFence
    val turnKey: String
    val item: ChannelItemPresentation
    data class Finite(override val fence: ChannelFeatureFence, override val turnKey: String,
        override val item: ChannelItemPresentation) : TvChannelItemIntent
    data class Personal(override val fence: ChannelFeatureFence, override val turnKey: String,
        override val item: ChannelItemPresentation) : TvChannelItemIntent
}

internal data class TvChannelPresentation(
    val state: ChannelFeatureState,
    val model: ChannelFeatureReadModel,
    val actions: TvChannelActions,
    val playBound: Boolean,
    val nextTurnBound: Boolean,
    val detailsBound: Boolean,
    val savedAdvanceBound: Boolean = false,
    val management: TvChannelManagement? = null,
) {
    val board get() = model.board
}

/** TV adds visible-visit fences; the owner read model retains capability/runtime/recovery rules. */
internal class TvChannelActions internal constructor(
    private val captured: ChannelFeatureState,
    private val capturedModel: ChannelFeatureReadModel,
    private val admitted: () -> ChannelFeatureState,
    private val snapshot: () -> ChannelFeatureReadModel,
    private val viewCurrent: () -> Boolean,
    private val openChannel: (ChannelFeatureFence, String) -> Boolean,
    private val reloadChannel: (ChannelFeatureFence) -> Boolean,
    private val retryOperation: (ChannelFeatureFence) -> Boolean,
    private val refreshFuture: () -> Unit,
    private val playback: TvChannelPlaybackActions,
) {
    private fun current(): ChannelFeatureReadModel? {
        if (!viewCurrent() || capturedModel.fence == null) return null
        return snapshot().takeIf { it.fence == capturedModel.fence }
    }

    private fun currentPlayback(): ChannelFeatureReadModel? = current()?.takeIf {
        val state = admitted()
        state.selected === captured.selected && state.session === captured.session && state.mode === captured.mode
    }

    fun open(channelId: String): Boolean {
        val model = current() ?: return false
        val fence = model.fence ?: return false
        if (fence.scene.surface != ChannelSurface.Directory || model.directory?.items?.none { it.id == channelId } != false) return false
        return openChannel(fence, channelId)
    }

    /** Reload is read-only and never clears the original pending journal. */
    fun reload(): Boolean = current()?.fence?.let(reloadChannel) ?: false

    fun retryPending(): Boolean {
        val model = current() ?: return false
        val operation = capturedModel.recovery ?: return false
        if (model.recovery != operation) return false
        return model.fence?.let(retryOperation) ?: false
    }

    fun refreshForecast(): Boolean {
        val model = current() ?: return false
        if (model.fence?.scene?.surface != ChannelSurface.TurnBoard || model.board !is ChannelBoardReadModel.Personal) return false
        refreshFuture()
        return true
    }

    fun play(): Boolean {
        val model = currentPlayback() ?: return false
        val board = model.board ?: return false
        if (board.localPlay.action == null || board.localPlay.action != capturedModel.board?.localPlay?.action) return false
        return playback.play?.invoke(model.playbackIntent() ?: return false) ?: false
    }

    fun playOption(choice: ChannelPlayChoice): Boolean {
        val model = currentPlayback() ?: return false
        val board = model.board ?: return false
        if (choice == ChannelPlayChoice.Play || !model.samePlaybackAs(capturedModel) ||
            board.localPlay.action == null || !board.playChoices.allows(choice)) return false
        return playback.playOption?.invoke(model.fence ?: return false, choice) == true
    }

    fun startUpdated(choice: UpdatedChannelLineup): Boolean {
        val current = currentPlayback()?.board as? ChannelBoardReadModel.Finite ?: return false
        if (current.updated != choice || (capturedModel.board as? ChannelBoardReadModel.Finite)?.updated != choice) return false
        return playback.startUpdated?.invoke(choice) == true
    }

    fun nextTurn(): Boolean {
        val model = currentPlayback() ?: return false
        if (!capturedModel.ownedPlayback || !model.ownedPlayback || model.board?.canNextTurn != true) return false
        return playback.nextTurn?.invoke(model.playbackIntent() ?: return false) ?: false
    }

    /** A guide action for a saved cursor is separate from the live player's Next. */
    fun advanceSaved(): Boolean {
        val model = currentPlayback() ?: return false
        if (capturedModel.ownedPlayback || model.ownedPlayback || model.board?.canNextTurn != true) return false
        return playback.nextTurn?.invoke(model.playbackIntent() ?: return false) ?: false
    }

    fun details(itemKey: String, turnKey: String? = null): Boolean {
        val model = current() ?: return false
        val displayed = capturedModel.board?.board?.inspectableTurn(turnKey) ?: return false
        val active = model.board ?: return false
        val current = active.board.inspectableTurn(turnKey) ?: return false
        val item = displayed.items.firstOrNull { it.key == itemKey } ?: return false
        if (current.key != displayed.key || current.items.none { it.canOpen(item) }) return false
        val fence = model.fence ?: return false
        val intent = when (active) {
            is ChannelBoardReadModel.Finite -> TvChannelItemIntent.Finite(fence, current.key, item)
            is ChannelBoardReadModel.Personal -> TvChannelItemIntent.Personal(fence, current.key, item)
        }
        val open = playback.details ?: return false
        open(intent)
        return true
    }
}

/** Row identity survives metadata enrichment. Expired programme previews cannot open details. */
internal fun ChannelBoardPresentation.inspectableTurn(turnKey: String?): ChannelTurnPresentation? =
    if (turnKey == null || turnKey == current?.key) current
    else if (forecastStale) null else future.singleOrNull { it.key == turnKey }

internal fun tvChannelPresentation(bindings: TvChannelFeatureBindings, viewCurrent: () -> Boolean): TvChannelPresentation {
    val feature = bindings.feature
    val play: ((TvChannelPlaybackIntent) -> Boolean)? = bindings.playLocal?.let { dispatch -> { intent -> dispatch(intent.fence) } }
    val next: ((TvChannelPlaybackIntent) -> Boolean)? = bindings.nextTurn?.let { dispatch -> { intent -> dispatch(intent.fence) } }
    val model = feature.snapshot()
    val pending = model.recovery
    val original = feature.controller.sourceRecovery()?.takeIf { it.record == pending }
    fun recoveryCurrent() = viewCurrent() && feature.snapshot().let { it.fence == model.fence && it.recovery == pending } &&
        feature.controller.sourceRecovery()?.record == original?.record
    return tvChannelPresentation(feature.controller::admittedState, feature::snapshot,
        TvChannelPlaybackActions(play, next, bindings.details, bindings.startUpdated, bindings.playOption), viewCurrent, feature::open, feature::reload,
        retryPending = { fence ->
            pending != null && recoveryCurrent() && (bindings.retryRecovery?.invoke(fence, pending, original, ::recoveryCurrent)
                ?: (pending.source == null && feature.retryRecovery(fence)))
        }, refreshForecast = feature.controller::refreshForecast, rendered = model)
        .copy(management = TvChannelManagement(feature, model, viewCurrent))
}

/** Focused view-admission seam, with owner read models supplied unchanged. */
internal fun tvChannelPresentation(
    admitted: () -> ChannelFeatureState,
    snapshot: () -> ChannelFeatureReadModel,
    playback: TvChannelPlaybackActions,
    viewCurrent: () -> Boolean,
    open: (ChannelFeatureFence, String) -> Boolean,
    reload: (ChannelFeatureFence) -> Boolean,
    retryPending: (ChannelFeatureFence) -> Boolean,
    refreshForecast: () -> Unit,
    rendered: ChannelFeatureReadModel = snapshot(),
): TvChannelPresentation {
    val state = admitted()
    val model = rendered
    return TvChannelPresentation(state, model, TvChannelActions(state, model, admitted, snapshot,
        viewCurrent, open, reload, retryPending, refreshForecast, playback),
        playback.play != null && model.board?.localPlay?.action != null,
        playback.nextTurn != null && model.ownedPlayback, playback.details != null,
        playback.nextTurn != null && !model.ownedPlayback && model.board?.canNextTurn == true)
}

private fun ChannelFeatureReadModel.playbackIntent(): TvChannelPlaybackIntent? {
    val fence = fence ?: return null
    return when (val board = board) {
        is ChannelBoardReadModel.Finite -> TvChannelPlaybackIntent.Finite(fence, board)
        is ChannelBoardReadModel.Personal -> TvChannelPlaybackIntent.Personal(fence, board)
        null -> null
    }
}
