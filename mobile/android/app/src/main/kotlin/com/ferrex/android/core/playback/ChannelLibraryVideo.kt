@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.os.SystemClock
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.channels.ChannelPlaybackContext
import com.ferrex.connectivity.*
import kotlinx.coroutines.*

/** A channel occurrence gets its own local, authorized video. The retained
 * controller continues to own all channel transitions and observations. */
internal class ChannelLibraryTarget private constructor(
    val context: ChannelPlaybackContext.Finite,
    val route: PlaybackRouteContract,
    private val network: CatalogNetwork,
    private val session: CatalogSessionHandle,
    private val detail: CatalogDetail,
) {
    companion object {
        suspend fun resolve(context: ChannelPlaybackContext.Finite, transport: OkHttpLibraryIndexTransport): ChannelLibraryTarget? {
            val ticket = context.ticket
            val id = ticket.media_id
            if (id.kind != "movie" && id.kind != "episode") return null
            val scope = context.binding
            val network = CatalogNetwork(LibraryIndexBinding(scope.route, scope.policyRevision, scope.corpusRevision), transport)
            val grant = network.grant
            val session = (network.send(CatalogRequestHandle.directory(grant)).value as? CatalogValue.Directory)?.session ?: return null
            if (session.libraries(grant).none { it.family == "mixed_video" }) return null
            val detail = (network.send(session.collectionVideo(id.kind, id.id)).value as? CatalogValue.Detail)?.detail ?: return null
            val title = detail.summary
            if (!network.current() || detail.collectionVideo != id.id ||
                session.libraries(grant).none { it.id == title.target.library && it.family == "mixed_video" }) return null
            val route = PlaybackRouteContract(title.target.item, id.id, BrowseMediaType.fromApi(id.kind),
                ticket.resume_position_ms / 1000.0, false, "channel-library-video")
            return ChannelLibraryTarget(context, route, network, session, detail)
        }
    }

    suspend fun prepare(position: Long?): ApiResult<PreparedPlayback> {
        val unavailable = ApiResult.HttpError(409, "This programme needs a fresh playback request")
        return try {
            val grant = network.grant
            val plan = (network.send(session.play(detail, null)).value as? CatalogValue.Opened)?.plan ?: return unavailable
            if (plan.summary(grant).target != detail.summary.target) return unavailable
            val playback = plan.playback(grant)
            val at = position ?: route.initialStartPositionMs
            if (!playback.video || at < 0 || playback.durationMs?.let { at.toULong() >= it } == true) return unavailable
            val tracks = network.textTracks(plan, playback.part)
            val started = SystemClock.elapsedRealtime()
            val probe = network.check(plan, playback.part)
            val until = probe.leaseExpiresMs ?: return unavailable
            val input = CatalogStream(network, plan, playback, true, probe.length, probe.type, until, started, at,
                textTracks = tracks)
            if (!input.current()) { input.stop(); return unavailable }
            ApiResult.Success(PreparedPlayback(route, CatalogDataSource.URI.toString(), at,
                ((until - System.currentTimeMillis()) / 1000L).coerceAtLeast(1L), libraryVideo = ChannelLibraryVideo(input)))
        } catch (error: CancellationException) { throw error }
        catch (_: Exception) { unavailable }
    }
}

/** Carries no usable wire address. The reader and position writer share
 * the same verified grant and deadline as individual library playback. */
class ChannelLibraryVideo internal constructor(private val input: CatalogStream) {
    private val owner = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var stopped = false
    private var ticker: Job? = null

    internal fun source(item: MediaItem) = CatalogDataSource.source(input, item)
    internal fun seek() = input.discontinuity()

    internal fun begin(player: Player, rendered: () -> Boolean, lost: () -> Unit) {
        if (ticker != null || stopped) return
        ticker = owner.launch {
            var checkAfter = 0L
            var saveAfter = SystemClock.elapsedRealtime() + 5_000
            while (isActive && !stopped) {
                delay(250)
                val now = SystemClock.elapsedRealtime()
                if (rendered() && player.isPlaying) input.observe(player.currentPosition)
                try {
                    if (!input.current()) { lost(); return@launch }
                    if (now >= checkAfter) {
                        if (withTimeoutOrNull(3_500) { input.confirm() } != true) { lost(); return@launch }
                        checkAfter = now + 2_000
                    }
                    if (now >= saveAfter) {
                        if (withTimeoutOrNull(2_000) { input.save(false) } != true) { lost(); return@launch }
                        saveAfter = now + 5_000
                    }
                } catch (error: CancellationException) { throw error }
                catch (_: Exception) { lost(); return@launch }
            }
        }
    }

    internal fun retire(position: Long, duration: Long, rendered: Boolean, ended: Boolean = false) {
        if (stopped) return
        stopped = true
        ticker?.cancel()
        if (rendered) {
            input.observe(position)
            if (ended && !isShortChannelEnd(position, duration)) input.finished()
        }
        owner.launch {
            try {
                withTimeoutOrNull(3_500) {
                    if (input.current() && !input.save(true)) input.save(true, retry = true)
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { /* No checkpoint may be moved to another occurrence. */ }
            finally { input.stop(); owner.cancel() }
        }
    }
}
