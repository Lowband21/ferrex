package com.ferrex.android.core.home

import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.playback.PlaybackRouteContract

/** Read-only destination derived from a real Home row, never from its display title. */
internal sealed interface HomeRowDestination {
    /** Legacy/authored directory case only; admitted production rows never emit this as See all. */
    data object Collections : HomeRowDestination
    data class Collection(val collectionId: String, val title: String) : HomeRowDestination
}

/** Roots own admission/navigation; a null callback means the action is unavailable. */
internal data class HomePresentationActions(
    val onDetails: (rowKey: String, itemKey: String) -> Unit,
    val onPlay: ((rowKey: String, itemKey: String) -> Unit)? = null,
    val onOpenRow: ((rowKey: String) -> Unit)? = null,
    val onManage: (() -> Unit)? = null,
    val onSave: ((rowKey: String, itemKey: String, target: MediaRouteArgs, title: String) -> Unit)? = null,
    val onConnections: ((rowKey: String, itemKey: String, target: MediaRouteArgs) -> Unit)? = null,
)

/** Ephemeral action capture. It is never persisted or treated as a playback credential. */
internal data class HomePlayCapture(
    val serverUrl: String,
    val accountId: String,
    val sessionKey: String,
    val grantEpoch: Long,
    val serverId: String,
    val authority: HomeAuthority,
    val layoutRevision: Long,
    val catalogRevision: String,
    val rowKey: String,
    val itemKey: String,
    val collectionId: String?,
    val definitionRevision: String?,
    val route: MediaRouteArgs,
    val playback: HomePlayback?,
    val startSeconds: Double? = null,
) {
    /** Keep the authorized target, file and caller. Only Home's direct
     * position can seed this Resume, even after a global watch refresh. */
    fun start(contract: PlaybackRouteContract): PlaybackRouteContract {
        if (startSeconds == null || contract.logicalMediaId != route.mediaId || contract.mediaType != route.mediaType) return contract
        return contract.copy(startPositionSeconds = startSeconds, startOver = false)
    }
}

/** Preview membership is not inferred from row names or from a copied local grouping. */
internal fun HomeRow.destination(): HomeRowDestination? {
    if (kind != HomeRowKind.Collection || hidden || state == HomeRowState.Hidden || state == HomeRowState.Unavailable ||
        source is HomeSource.Unsupported || source is HomeSource.Operational) return null
    val id = collection_id ?: return null
    if (source is HomeSource.Collection && source.collection_id != id) return null
    if (runCatching { homeUuid(id) }.isFailure) return null
    return HomeRowDestination.Collection(id, title)
}
