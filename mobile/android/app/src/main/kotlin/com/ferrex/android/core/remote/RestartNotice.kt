package com.ferrex.android.core.remote

import com.ferrex.remote.core.PartyRestart
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** Says that the server restarted. What plays goes on with what it has loaded, so nobody has to do
 * anything. Without a word, though, a film that stalls or a party that waits looks like a fault. */
internal class RestartNotice(private val scope: CoroutineScope) {
    private val mutable = MutableStateFlow<String?>(null)
    val words = mutable.asStateFlow()
    private val away = MutableStateFlow(false)
    /** The server said so itself, and is not back yet. */
    val ongoing = away.asStateFlow()
    private var timer: Job? = null

    fun begun() {
        away.value = true
        say("The server is restarting…", AWAY_MS)
    }

    /** The server answers. A screen that was in a party hears of that first. */
    fun welcomed(restarted: Boolean, together: Boolean) {
        away.value = false
        if (!restarted) clear()
        else if (!together) say("The server restarted.", BACK_MS)
    }

    fun party(outcome: PartyRestart, music: Boolean) = say(
        when (outcome) {
            PartyRestart.KEPT ->
                if (music) "The server restarted. You are still listening together."
                else "The server restarted. You are still watching together."
            PartyRestart.LOST ->
                if (music) "The server restarted, and that ended group listening."
                else "The server restarted, and that ended the watch party. This screen goes on by itself."
        },
        BACK_MS,
    )

    /** The party no longer waits for the server, and a restart was not the reason. */
    fun settled() {
        if (!away.value) clear()
    }

    /** Another server or account has nothing to do with this one. */
    fun clear() {
        away.value = false
        timer?.cancel()
        timer = null
        mutable.value = null
    }

    private fun say(text: String, forMs: Long) {
        mutable.value = text
        timer?.cancel()
        timer = scope.launch { delay(forMs); mutable.value = null }
    }

    private companion object {
        /** A server is back within a minute or so. After this the page tells by itself that there
         * is no connection. */
        const val AWAY_MS = 120_000L
        const val BACK_MS = 8_000L
    }
}
