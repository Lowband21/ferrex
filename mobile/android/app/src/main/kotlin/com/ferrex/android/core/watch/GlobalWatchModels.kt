package com.ferrex.android.core.watch

import com.ferrex.android.core.companion.wire.CanonicalMediaKey
import com.ferrex.android.core.companion.wire.MediaId
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.home.HomeScope
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

internal val globalWatchJson = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false; classDiscriminator = "kind" }
internal val manualWatchStrictJson = Json { encodeDefaults = true; explicitNulls = false; classDiscriminator = "kind" }

/** Content scope fences presentation/IO. Account scope alone namespaces server-owned manual receipts. */
internal data class GlobalWatchBinding(val route: RouteRestoreBinding, val policyRevision: Long, val corpusRevision: Long) {
    val scope get() = HomeScope(route.identity.serverUrl, route.identity.serverId, route.identity.accountId)
    fun validate() { scope.validate(); require(policyRevision >= 0 && corpusRevision >= 0) }
}
@Serializable internal data class GlobalWatchQuery(val version: Int = 2, @SerialName("media_ids") val mediaIds: List<MediaId>) {
    fun validate() { require(version == 2 && mediaIds.size in 1..50 && mediaIds.distinct().size == mediaIds.size); mediaIds.forEach { require(it.playable) } }
}
/** Global status/count only. Never a completed-first ordinary progress or Resume projection. */
@Serializable internal data class GlobalWatchItem(@SerialName("media_id") val mediaId: MediaId,
    @SerialName("canonical_media_key") val canonicalMediaKey: CanonicalMediaKey,
    @SerialName("is_watched") val isWatched: Boolean, @SerialName("completion_count") val completionCount: Long,
    val revision: Long, @SerialName("last_completed_at") val lastCompletedAt: Long?) {
    fun validate() {
        require(mediaId.playable && completionCount >= 0 && revision >= 0); canonicalMediaKey.validate()
        require((mediaId.kind == MediaId.Kind.Movie) == (canonicalMediaKey is CanonicalMediaKey.Movie))
    }
}
@Serializable internal data class GlobalWatchResponse(val version: Int, val items: List<GlobalWatchItem>,
    @SerialName("watch_revision") val watchRevision: Long) {
    fun validateFor(query: GlobalWatchQuery) {
        query.validate(); require(version == 2 && watchRevision >= 0 && items.size == query.mediaIds.size)
        items.forEach(GlobalWatchItem::validate)
        require(items.map { it.mediaId }.toSet() == query.mediaIds.toSet())
    }
}
@Serializable internal sealed class ManualWatchCommand {
    @Serializable @SerialName("mark_watched") data class MarkWatched(@SerialName("media_id") val mediaId: MediaId,
        @SerialName("expected_revision") val expectedRevision: Long) : ManualWatchCommand()
    @Serializable @SerialName("mark_unwatched") data class MarkUnwatched(@SerialName("media_id") val mediaId: MediaId,
        @SerialName("expected_revision") val expectedRevision: Long) : ManualWatchCommand()
    @Serializable @SerialName("undo") data class Undo(@SerialName("action_id") val actionId: WireUuid) : ManualWatchCommand()
}
@Serializable internal data class ManualWatchRequest(val version: Int = 1, @SerialName("command_id") val commandId: WireUuid,
    val command: ManualWatchCommand) {
    fun validate() {
        require(version == 1)
        when (val c = command) {
            is ManualWatchCommand.MarkWatched -> require(c.mediaId.playable && c.expectedRevision >= 0)
            is ManualWatchCommand.MarkUnwatched -> require(c.mediaId.playable && c.expectedRevision >= 0)
            is ManualWatchCommand.Undo -> Unit
        }
    }
}
@Serializable internal data class ManualWatchReceipt(@SerialName("command_id") val commandId: WireUuid,
    @SerialName("action_id") val actionId: WireUuid, @SerialName("undone_action_id") val undoneActionId: WireUuid?,
    val items: List<GlobalWatchItem>, @SerialName("ordinary_watch_revision") val ordinaryWatchRevision: Long,
    @SerialName("count_delta") val countDelta: Long, val committed: Boolean) {
    fun validateFor(request: ManualWatchRequest, target: GlobalWatchItem) {
        request.validate(); target.validate(); require(commandId == request.commandId && committed && ordinaryWatchRevision >= 0 && items.size == 1)
        val result = items.single().also(GlobalWatchItem::validate)
        require(result.mediaId == target.mediaId && result.canonicalMediaKey == target.canonicalMediaKey && result.revision >= target.revision)
        when (val c = request.command) {
            is ManualWatchCommand.MarkWatched -> require(c.mediaId == target.mediaId && undoneActionId == null && countDelta == 1L && result.isWatched)
            is ManualWatchCommand.MarkUnwatched -> require(c.mediaId == target.mediaId && undoneActionId == null && countDelta == 0L && !result.isWatched)
            is ManualWatchCommand.Undo -> require(undoneActionId == c.actionId && countDelta in -1L..0L)
        }
    }
}
