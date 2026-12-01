package com.ferrex.android.core.playback

import android.util.AtomicFile
import java.io.File
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** A saved UI place is never a stream URL, ticket, issued viewing or autoplay permit. */
@Serializable
internal data class PlaybackPlace(
    val version: Int = 1,
    val serverUrl: String,
    val accountId: String,
    val route: String,
    val positionMs: Long,
    val paused: Boolean,
    val caller: String? = null,
    val callerFrame: String? = null,
    val loginGeneration: String = "",
    val callerLibraryId: String? = null,
    val title: String? = null,
    val subtitle: String? = null,
    val durationMs: Long? = null,
) {
    fun playbackRoute(): PlaybackRouteContract? = PlaybackRoutePersistence.decode(route)?.takeIf {
        version == 1 && positionMs >= 0 && positionMs <= Long.MAX_VALUE / 1000 &&
            it.mediaType in listOf(com.ferrex.android.core.browse.BrowseMediaType.Movie, com.ferrex.android.core.browse.BrowseMediaType.Episode) &&
            ordinaryPlaybackTarget(it) != null
    }?.copy(startOver = false, startPositionSeconds = positionMs / 1000.0)
}

/** One small bounded slot beside the saved navigation state, durable across recents removal. */
internal class PlaybackPlaceStore(file: File) {
    private val file = AtomicFile(file)
    private val json = Json { ignoreUnknownKeys = true }
    @Synchronized fun read(): PlaybackPlace? = try {
        // AtomicFile.openRead also recovers an interrupted write's backup.
        val bytes = ByteArray(32 * 1024 + 1)
        var count = 0
        file.openRead().use { input ->
            while (count < bytes.size) {
                val read = input.read(bytes, count, bytes.size - count)
                if (read < 0) break
                count += read
            }
        }
        if (count > 32 * 1024) null else json.decodeFromString<PlaybackPlace>(String(bytes, 0, count, Charsets.UTF_8))
            .takeIf { it.serverUrl.isNotBlank() && it.accountId.isNotBlank() && it.loginGeneration.isNotBlank() &&
                it.loginGeneration.length <= 2048 && it.playbackRoute() != null }
    } catch (_: Exception) { null }

    @Synchronized fun write(place: PlaybackPlace?) {
        if (place == null) { file.delete(); return }
        val bytes = json.encodeToString(PlaybackPlace.serializer(), place).toByteArray()
        require(bytes.size <= 32 * 1024)
        file.baseFile.parentFile?.mkdirs()
        val output = file.startWrite()
        try { output.write(bytes); file.finishWrite(output) } catch (error: Exception) { file.failWrite(output); throw error }
    }
}

internal enum class PlaybackEndReason(val code: String) {
    UserClosed("user_closed"), Replaced("replaced"), SignOut("sign_out"), AccountChanged("account_changed"),
    ServerChanged("server_changed"), LibraryPermissionLost("library_permission_lost"),
    PausedResourceRelease("paused_resource_release"), ServiceDestroyed("service_destroyed"),
    ProcessGraphClosed("process_graph_closed"), OwnershipReleased("ownership_released"), AuthorityLost("authority_lost"),
}
