package com.ferrex.android.core.remote

import com.ferrex.remote.core.PartyRestart
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

/** Says what playback waits for while the server is away. Most of the time that is nothing: what
 * plays goes on with what it has loaded, and nobody needs to hear of a restart. But a film that
 * stalls or a title that does not begin looks like a fault without a word. */
internal class RestartNotice(
    private val scope: CoroutineScope,
    /** Playback here has stopped, or cannot begin. A viewer who paused it waits for nothing. */
    stands: Flow<Boolean>,
    /** It does so for want of an answer from the server. */
    waits: Flow<Boolean>,
) {
    private val mutable = MutableStateFlow<String?>(null)
    val words = mutable.asStateFlow()
    private val away = MutableStateFlow(false)
    /** The server said so itself, and is not back yet. */
    val ongoing = away.asStateFlow()
    private var absence: Job? = null
    private var waiting: String? = null
    private var loss: String? = null
    private var timer: Job? = null

    init {
        scope.launch {
            combine(away, stands, waits) { away, stands, waits ->
                when {
                    !stands && !waits -> null
                    away -> "The server is restarting…"
                    waits -> "Waiting for the server…"
                    else -> null
                }
            }.distinctUntilChanged().collectLatest { reason ->
                if (reason != null && waiting == null) delay(SHORT_MS)
                waiting = reason
                show()
            }
        }
    }

    fun begun() {
        away.value = true
        absence?.cancel()
        absence = scope.launch { delay(AWAY_MS); away.value = false }
    }

    fun welcomed() {
        absence?.cancel()
        away.value = false
    }

    /** A party that goes on needs no word. One that ended does. */
    fun party(outcome: PartyRestart, music: Boolean) {
        if (outcome == PartyRestart.KEPT) return
        loss = if (music) "The server restarted, and that ended group listening."
            else "The server restarted, and that ended the watch party. This screen goes on by itself."
        show()
        timer?.cancel()
        timer = scope.launch { delay(LOSS_MS); loss = null; show() }
    }

    /** Another server or account has nothing to do with this one. */
    fun clear() {
        welcomed()
        timer?.cancel()
        loss = null
        show()
    }

    private fun show() { mutable.value = loss ?: waiting }

    private companion object {
        /** Something plays again after a shorter stop than this before anyone wonders. */
        const val SHORT_MS = 1_000L
        /** A server is back within a minute or so. After this the page tells by itself that there
         * is no connection. */
        const val AWAY_MS = 120_000L
        const val LOSS_MS = 8_000L
    }
}
