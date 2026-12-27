package com.ferrex.android.ui.components

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import coil.network.HttpException
import com.ferrex.android.core.api.RequestFenced
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution.Ready
import com.ferrex.android.core.image.ImageResolutionController
import com.ferrex.android.core.image.imageClockMillis
import com.ferrex.android.core.image.imageRetryAfterMillis
import com.ferrex.android.core.library.ServerCacheScope
import java.io.IOException
import kotlin.random.Random
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal val LocalImageDelivery = staticCompositionLocalOf<ImageDeliveryRetries?> { null }

/**
 * One owner per visible image window. Only failed, still-mounted occurrences
 * participate. Successful siblings keep their painter, loader and cache keys.
 * All transitions run on the composition's dispatcher.
 */
internal class ImageDeliveryRetries(
    private val scope: ServerCacheScope,
    private val controller: ImageResolutionController,
    private val jobs: CoroutineScope,
    private val now: () -> Long = ::imageClockMillis,
) {
    private val waiting = mutableMapOf<ImageRequestKey, MutableSet<Display>>()
    private val timers = mutableMapOf<ImageRequestKey, Job>()
    private val retrying = mutableMapOf<ImageRequestKey, Display>()

    inner class Display(private val ready: Ready) {
        val key get() = ready.key
        var attempt by mutableIntStateOf(0)
            private set
        var failed by mutableStateOf(false)
            private set
        private var retired = false
        private var accessRequired = false
        private var retryIndex = 0
        private var notBefore = 0L
        var due: Long? = null
            private set

        private fun current() = !retired && controller.current(ready) && ContentAccessAuthority.isCurrent(scope)

        fun accepts(request: Int) = !retired && request == attempt

        fun success(request: Int) {
            if (!accepts(request)) return
            finish()
            if (!failed) return
            failed = false
            due = null
            if (waiting[key]?.remove(this) == true) schedule(key)
        }

        fun error(request: Int, cause: Throwable) {
            if (!accepts(request) || failed) return
            finish()
            if (cause is CancellationException || cause is RequestFenced || !current()) return
            failed = true
            val response = (cause as? HttpException)?.response
            when (response?.code ?: 0) {
                401 -> accessRequired = true
                403 -> return
                404, 410 -> return controller.checkToken(ready)
                408, 425, 429, in 500..599 -> Unit
                0 -> if (cause !is IOException) return controller.checkToken(ready)
                else -> return
            }
            val advice = imageRetryAfterMillis(response?.header("Retry-After"))
            notBefore = now() + advice
            // A burst of failures must not fan back out at precisely the same instant.
            val wait = RETRY_MS.getOrNull(retryIndex)
            due = if (accessRequired || wait == null) null else maxOf(notBefore, now() + wait + Random.nextLong(150))
            waiting.getOrPut(key) { mutableSetOf() }.add(this)
            schedule(key)
        }

        fun wake(restored: Boolean) {
            if (restored) retryIndex = 0
            if (restored || !accessRequired) due = notBefore
        }

        fun restart() {
            if (!current()) return
            retrying[key] = this
            failed = false
            accessRequired = false
            due = null
            retryIndex++
            attempt++
        }

        private fun finish() {
            if (retrying[key] === this) {
                retrying.remove(key)
                schedule(key)
            }
        }

        fun dispose() {
            retired = true
            finish()
            if (waiting[key]?.remove(this) == true) schedule(key)
        }
    }

    fun wake(restored: Boolean) {
        for (key in waiting.keys.toList()) {
            waiting[key]?.forEach { it.wake(restored) }
            schedule(key)
        }
    }

    private fun schedule(key: ImageRequestKey) {
        timers.remove(key)?.cancel()
        val displays = waiting[key] ?: return
        if (displays.isEmpty()) {
            waiting.remove(key)
            return
        }
        // Let one occurrence fill Coil's immutable cache before waking a
        // second card for the same key. Other keys keep their own deadlines.
        if (key in retrying) return
        val next = displays.mapNotNull { it.due }.minOrNull() ?: return
        timers[key] = jobs.launch {
            delay((next - now()).coerceAtLeast(1L))
            timers.remove(key)
            val at = now()
            displays.firstOrNull { (it.due ?: Long.MAX_VALUE) <= at }?.let { display ->
                displays.remove(display)
                display.restart()
            }
            schedule(key)
        }
    }

    fun close() {
        timers.values.forEach { it.cancel() }
        timers.clear()
        waiting.clear()
        retrying.clear()
    }

    private companion object {
        val RETRY_MS = longArrayOf(350, 1200, 3500)
    }
}
