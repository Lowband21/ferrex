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
import com.ferrex.android.core.playback.StoryPreviewExpired
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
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
    val nearInput: Boolean = false,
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
    // One read in flight. The next three steps can be ready while the
    // viewer is deciding, including during the explanation. Backtracking
    // and switching from episode openings to moments reuse the same JPEG.
    private data class Key(val title: Int, val mark: Int)
    private val PlaceCursor.key get() = Key(title, mark)
    private val pictures = linkedMapOf<Key, PlacePicture>()
    private class Read(val cursor: PlaceCursor) {
        var show: PlaceCursor? = null
        var job: Job? = null
    }
    private var warm: Read? = null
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
    // Only offer an episode jump when we know its upper bound. "Play
    // next" at a fresh episode is deliberately outside this search.
    val resumeEpisode: String? get() {
        val cursor = showing?.cursor ?: return null
        if (limit == null || cursor.title == plan.titles.lastIndex || cursor.confirm) return null
        return plan.titles.last().label
    }
    val startingHint: String? get() = when {
        showing?.nearInput == true -> "Near the last time you used the controls. Go earlier if you need to."
        showing?.cursor == plan.first && resumeEpisode != null ->
            "Resume is in $resumeEpisode. We started earlier in case autoplay kept going."
        else -> null
    }
    val nextEpisode get() = showing?.cursor?.let {
        if (it.episodes || it.confirm || next != null || it.title == plan.titles.lastIndex) null
        else PlaceCursor(it.title + 1)
    }

    fun current(): Boolean = !stopped && samePage() && host.current() &&
        root?.current?.invoke() != false && showing?.link?.current?.invoke() != false

    private fun cancelLoad() {
        generation++
        warm?.show = null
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
        pictures.clear()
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
            } catch (expired: StoryPreviewExpired) {
                throw expired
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
        val near = PlaceCursor(index).withAnchor(anchor, row)
        val cursor = near ?: plan.first.takeIf { it.title == index } ?: return null
        return fetch(cursor, title, link, row, nearInput = near != null && cursor.mark > 0)
    }

    private fun limitFor(index: Int) = limit.takeIf { index == plan.titles.lastIndex }

    private suspend fun picture(cursor: PlaceCursor): PlacePicture {
        require(current())
        val title = plan.titles[cursor.title]
        val loaded = pictures.values.lastOrNull { it.cursor.title == cursor.title }
            ?: showing?.takeIf { it.cursor.title == cursor.title }
        val link = loaded?.link ?: requireNotNull(host.connection(title.route))
        val row = loaded?.row ?: link.places(limitFor(cursor.title))
        return fetch(cursor, title, link, row)
    }

    private suspend fun fetch(
        cursor: PlaceCursor,
        title: PlaceTitle,
        link: StoryConnection,
        row: StoryPlaces,
        nearInput: Boolean = false,
    ): PlacePicture {
        require(current() && link.current())
        val bytes = link.still(row.photograph(cursor.mark))
        val image = decodeStill(bytes)
        require(current() && link.current())
        return PlacePicture(cursor, title, link, row, image, nearInput)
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
                if (!current()) close() else if (failure is StoryPreviewExpired) expired() else {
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
                    prepareNext()
                }
            }
        }
    }

    private fun expired() {
        cancelLoad()
        stopScan()
        clearWarm()
        pictures.clear()
        previous = null
        showing = null
        retry = null
        notice = "This video changed or is no longer available. Reopen the title to check access."
    }

    internal fun ready(cursor: PlaceCursor) = pictures[cursor.key]?.link?.current?.invoke() == true

    private fun remember(frame: PlacePicture) {
        pictures.remove(frame.cursor.key)
        pictures[frame.cursor.key] = frame
        while (pictures.size > 7) pictures.remove(pictures.keys.first())
    }

    private fun display(frame: PlacePicture) {
        if (!current() || !frame.link.current()) return close()
        if (showing?.cursor?.let { it.mark != frame.cursor.mark || it.title != frame.cursor.title } == true) {
            previous = showing
        }
        remember(frame)
        showing = frame
        // The last picture stays in scan mode, with the stop target
        // still under the viewer’s finger. There’s no next timer tick.
        prepareNext()
    }

    private fun clearWarm() {
        val old = warm
        warm = null
        old?.job?.cancel()
    }

    private fun prepareNext() {
        if (loading || !current() || notice != null) return
        val frame = showing ?: return
        for (at in frame.cursor.nearby(plan.titles.lastIndex, frame.row.marks.lastIndex)) {
            val found = pictures[at.key]
            if (found == null) {
                if (warm?.cursor?.key == at.key) return
                clearWarm()
                val read = Read(at)
                warm = read
                read.job = scope.launch {
                    try {
                        val image = picture(at)
                        if (warm !== read) return@launch
                        warm = null
                        if (!current() || !image.link.current()) return@launch close()
                        val target = read.show
                        if (target == null) {
                            remember(image)
                            prepareNext()
                        } else {
                            loading = false
                            display(image.move(target))
                        }
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (failure: Exception) {
                        if (warm !== read) return@launch
                        warm = null
                        if (!current()) return@launch close()
                        if (failure is StoryPreviewExpired) return@launch expired()
                        // An unavailable future picture doesn't obscure the current one.
                        read.show?.let { target ->
                            loading = false
                            stopScan()
                            retry = { move(target) }
                            notice = "Couldn’t load that picture. You’re still at the last preview."
                        }
                    }
                }
                return
            }
            if (!found.link.current()) return expired()
        }
        clearWarm()
    }

    fun toggleScan() {
        if (scanning) {
            stopScan()
            if (!starting) cancelLoad()
        } else if (!loading && next != null && current()) {
            scanning = true
            prepareNext()
        }
    }

    private fun stopScan() {
        scanning = false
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
        if (!keepScanning) stopScan()
        retry = null
        notice = null
        val cached = pictures[cursor.key] ?: previous?.takeIf { it.cursor.key == cursor.key }
        if (cached != null) {
            if (!cached.link.current()) return expired()
            display(cached.move(cursor))
            return
        }
        val read = warm
        if (read != null && read.cursor.key == cursor.key) {
            read.show = cursor
            loading = true
            return
        }
        clearWarm()
        request(onRetry = { move(cursor) }) { display(picture(cursor)) }
    }

    fun play() {
        val frame = showing ?: return
        if (loading || !frame.cursor.confirm || !current() || notice != null) return
        clearWarm()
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
