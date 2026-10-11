package com.ferrex.android.core.home

import com.ferrex.android.core.browse.MediaRouteArgs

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
)

/** Preview membership is not inferred from row names or from a copied local grouping. */
internal fun HomeRow.destination(): HomeRowDestination? {
    if (kind != HomeRowKind.Collection || hidden || state == HomeRowState.Hidden || state == HomeRowState.Unavailable ||
        source is HomeSource.Unsupported || source is HomeSource.Operational) return null
    val id = collection_id ?: return null
    if (source is HomeSource.Collection && source.collection_id != id) return null
    if (runCatching { homeUuid(id) }.isFailure) return null
    return HomeRowDestination.Collection(id, title)
}
