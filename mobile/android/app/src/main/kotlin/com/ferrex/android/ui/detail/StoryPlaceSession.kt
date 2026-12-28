package com.ferrex.android.ui.detail

import android.graphics.BitmapFactory
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import com.ferrex.android.core.detail.PlaceCursor
import com.ferrex.android.core.detail.PlaceTitle
import com.ferrex.android.core.detail.StoryPlacePlan
import com.ferrex.android.core.detail.StoryReturnPoint
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.StoryConnection
import com.ferrex.android.core.playback.StoryPlace
import com.ferrex.android.core.playback.StoryPlaces
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** Capture the exact visit, account and playback destination. The outer
 * screen still owns admission, ticketing and playback after confirmation. */
internal class StoryPlaceHost(
    val identity: Any,
    val progress: PlaybackResumeProgressProvider?,
    val connection: (PlaybackRouteContract) -> StoryConnection?,
    val current: () -> Boolean,
    val play: (PlaybackRouteContract, StoryReturnPoint?) -> Unit,
)

internal class PlacePicture(
    val cursor: PlaceCursor,
    val title: PlaceTitle,
    val link: StoryConnection,
    val row: StoryPlaces,
    val image: ImageBitmap,
) {
    val mark get() = row.marks[cursor.mark]
    fun move(next: PlaceCursor) = PlacePicture(next, title, link, row, image)
}

private suspend fun decodeStill(bytes: ByteArray): ImageBitmap = withContext(Dispatchers.Default) {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    require(bounds.outMimeType == "image/jpeg" && bounds.outWidth in 1..960 && bounds.outHeight in 1..540)
    requireNotNull(BitmapFactory.decodeByteArray(bytes, 0, bytes.size)).asImageBitmap()
}

/** A silent visit. Only the explicit Play handler can hand a position
 * to the ordinary player. No session, decoder, disk cache or watch writer
 * is created for browsing. All callbacks run on the UI scope. */
internal class StoryPlaceSession(
    val plan: StoryPlacePlan,
    private val host: StoryPlaceHost,
    private val scope: CoroutineScope,
    private val samePage: () -> Boolean,
    private val dismiss: () -> Unit,
) {
    private var stopped = false
    private var root: StoryConnection? = null
    private var job: Job? = null
    private var generation = 0
    private var retry: (() -> Unit)? = null
    private var warm: Pair<PlaceCursor, Deferred<PlacePicture?>>? = null
    private var previous: PlacePicture? = null
    var showing by mutableStateOf<PlacePicture?>(null)
        private set
    var limit by mutableStateOf<Long?>(null)
        private set
    var loading by mutableStateOf(false)
        private set
    var starting by mutableStateOf(false)
        private set
    var scanning by mutableStateOf(false)
        private set
    var notice by mutableStateOf<String?>(null)
        private set
    val canRetry get() = retry != null
    val next get() = showing?.let { it.cursor.step(plan.titles.lastIndex, it.row.marks.lastIndex) }
    val nextEpisode get() = showing?.cursor?.let {
        if (it.episodes || it.confirm || next != null || it.title == plan.titles.lastIndex) null
        else PlaceCursor(it.title + 1)
    }

    fun current(): Boolean = !stopped && samePage() && host.current() &&
        root?.current?.invoke() != false && showing?.link?.current?.invoke() != false

    private fun cancelLoad() {
        generation++
        job?.cancel()
        job = null
        loading = false
        starting = false
    }

    fun dispose() {
        stopped = true
        cancelLoad()
        scanning = false
        clearWarm()
        root = null
        previous = null
        showing = null
        retry = null
    }

    fun close() {
        if (stopped) return
        dispose()
        dismiss()
    }

    fun begin() {
        if (loading || !current()) return
        request(onRetry = ::begin) {
            val link = requireNotNull(host.connection(plan.target))
            root = link
            val anchor = coroutineScope {
                val hint = if (!plan.returning) null else async {
                    try {
                        withTimeoutOrNull(900L) { link.anchor() }
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Exception) { null }
                }
                limit = try {
                    plan.limit(host.progress)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    throw ResumeUnavailable()
                }
                hint?.await()
            }
            require(current())
            val index = plan.anchorIndex(anchor, limit)
            val first = if (index == null) null else try {
                anchored(index, requireNotNull(anchor))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) { null }
            display(first ?: picture(plan.first))
        }
    }

    private class ResumeUnavailable : Exception()

    // An old or replaced file must not set the starting position.
    private suspend fun anchored(index: Int, anchor: StoryPlace): PlacePicture? {
        val title = plan.titles[index]
        val link = host.connection(title.route) ?: return null
        val row = link.places(limitFor(index))
        val cursor = PlaceCursor(index).withAnchor(anchor, row)
            ?: plan.first.takeIf { it.title == index } ?: return null
        return fetch(cursor, title, link, row)
    }

    private fun limitFor(index: Int) = limit.takeIf { index == plan.titles.lastIndex }

    private suspend fun picture(cursor: PlaceCursor): PlacePicture {
        require(current())
        val title = plan.titles[cursor.title]
        val loaded = showing?.takeIf { it.cursor.title == cursor.title }
        val link = loaded?.link ?: requireNotNull(host.connection(title.route))
        val row = loaded?.row ?: link.places(limitFor(cursor.title))
        return fetch(cursor, title, link, row)
    }

    private suspend fun fetch(cursor: PlaceCursor, title: PlaceTitle, link: StoryConnection, row: StoryPlaces): PlacePicture {
        require(current() && link.current())
        val bytes = link.still(row.photograph(cursor.mark))
        val image = decodeStill(bytes)
        require(current() && link.current())
        return PlacePicture(cursor, title, link, row, image)
    }

    private fun request(onRetry: (() -> Unit)? = null, play: Boolean = false, work: suspend () -> Unit) {
        cancelLoad()
        val op = generation
        loading = true
        starting = play
        retry = null
        notice = null
        job = scope.launch {
            try {
                work()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                if (op != generation) return@launch
                if (!current()) close() else {
                    stopScan()
                    retry = onRetry
                    notice = when {
                        play -> "Couldn’t verify this position. Reopen Find my place and try again."
                        failure is ResumeUnavailable -> "Couldn’t check where you stopped. Try again when Resume is available."
                        else -> "Couldn’t load this moment. Your playback hasn’t moved."
                    }
                }
            } finally {
                if (generation == op) {
                    loading = false
                    starting = false
                }
            }
        }
    }

    private fun display(frame: PlacePicture) {
        if (!current() || !frame.link.current()) return close()
        if (showing?.cursor?.let { it.mark != frame.cursor.mark || it.title != frame.cursor.title } == true) {
            previous = showing
        }
        showing = frame
        if (next == null) stopScan()
        else if (scanning) warmNext()
    }

    private fun clearWarm() {
        warm?.second?.cancel()
        warm = null
    }

    // Keep at most one future still, only while the viewer is scanning.
    private fun warmNext() {
        val cursor = next ?: return
        clearWarm()
        warm = cursor to scope.async {
            try { picture(cursor) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { null }
        }
    }

    fun toggleScan() {
        if (scanning) {
            stopScan()
            if (!starting) cancelLoad()
        } else if (!loading && next != null && current()) {
            scanning = true
            warmNext()
        }
    }

    private fun stopScan() {
        scanning = false
        clearWarm()
    }

    fun advance() {
        if (!loading && scanning) next?.let { move(it, keepScanning = true) }
    }

    fun retry() { if (!loading && current()) retry?.invoke() }

    fun stopAtNew() {
        if (starting || !current()) return
        // A slow network cannot advance the visible position while the
        // viewer is deciding. Release always refers to the picture shown.
        val cursor = showing?.cursor ?: return
        if (cursor.confirm) return
        cancelLoad()
        // At the beginning of an episode, only step across the boundary
        // when the immediately preceding picture was actually shown.
        val prior = previous?.takeIf {
            !cursor.episodes && cursor.mark == 0 && !it.cursor.episodes &&
                it.cursor.title + 1 == cursor.title && it.cursor.mark == it.row.marks.lastIndex
        }
        move(prior?.cursor?.copy(confirm = true, backedUp = true) ?: cursor.newHere())
    }

    fun move(cursor: PlaceCursor, keepScanning: Boolean = false) {
        if (loading || !current() || cursor == showing?.cursor && notice == null) return
        val pending = warm?.takeIf { it.first == cursor }?.second
        if (pending != null) warm = null
        if (!keepScanning) stopScan()
        retry = null
        notice = null
        val cached = listOfNotNull(showing, previous).firstOrNull {
            it.cursor.title == cursor.title && it.cursor.mark == cursor.mark && it.link.current()
        }
        if (cached != null) {
            pending?.cancel()
            display(cached.move(cursor))
            return
        }
        request(onRetry = { move(cursor) }) {
            display(pending?.await() ?: picture(cursor))
        }
        // A rapid release can cancel the step before its first instruction.
        if (pending != null) job?.invokeOnCompletion { pending.cancel() }
    }

    fun play() {
        val frame = showing ?: return
        if (loading || !frame.cursor.confirm || !current() || notice != null) return
        val point = frame.row.point(frame.cursor.mark)
        request(play = true) {
            frame.link.recover(point)
            if (!current() || showing !== frame) return@request close()
            val route = frame.title.starting(point.at)
            val prior = plan.returnPoint(limit, route)
            close()
            host.play(route, prior)
        }
    }
}
