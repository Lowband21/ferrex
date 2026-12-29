package com.ferrex.android.ui.player

import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.detail.StoryReturnPoint
import com.ferrex.android.core.di.AndroidOrdinaryPlaybackRoot
import com.ferrex.android.core.playback.PlayIntentSession
import com.ferrex.android.core.playback.PlaybackPlayerState
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.Readiness

/** One installed viewing owns the action. It hides with the controls
 * and remains available when they come back, including after a long pause. */
internal class StoryReturnTicket(
    private val launch: Long,
    private val chosen: PlaybackRouteContract,
    val previous: StoryReturnPoint,
) {
    private var available = false
    var pending by mutableStateOf(false)
        private set
    var failed by mutableStateOf(false)
        private set

    val position = listOfNotNull(previous.episode, storyTime(previous.at)).joinToString(" · ")

    fun ready() { available = true }

    fun current(id: Long, route: PlaybackRouteContract?, allowed: Boolean) =
        allowed && launch == id && chosen == route

    fun request(): Boolean {
        if (pending || !available) return false
        pending = true
        failed = false
        return true
    }

    fun retry() {
        failed = true
        pending = false
    }
}

class StoryReturnAction internal constructor(
    internal val ticket: StoryReturnTicket,
    internal val activate: () -> Unit,
)

/** Remembered by the host for one account, content grant and title visit.
 * The old start is never saved in a route, preference or process restore. */
internal class StoryReturnSlot {
    private var offer by mutableStateOf<StoryReturnTicket?>(null)

    fun install(launch: Long, route: PlaybackRouteContract, previous: StoryReturnPoint) {
        offer = StoryReturnTicket(launch, route, previous)
    }

    @Composable
    fun present(
        session: PlaybackSessionViewModel?,
        ordinary: AndroidOrdinaryPlaybackRoot?,
        intent: PlayIntentSession,
        authority: () -> Authority,
        readiness: () -> Readiness,
        allowed: () -> Boolean,
    ): StoryReturnAction? {
        val item = offer ?: return null
        fun retire() {
            if (offer === item) offer = null
        }
        DisposableEffect(item) { onDispose { retire() } }
        val eligible by rememberUpdatedState(allowed)
        fun current() = offer === item && session != null &&
            item.current(session.launchId, session.activeRoute, eligible())
        if (session == null || ordinary == null || !current()) {
            SideEffect { retire() }
            return null
        }
        val state by session.state.collectAsState()
        val ready = state is PlaybackPlayerState.Ready
        if (!ready) return null
        SideEffect { item.ready() }

        return StoryReturnAction(item) {
            fun failed() {
                if (current()) item.retry()
            }
            if (current() && item.request()) {
                // Preserve the active player layer and original Details caller.
                // The regular replacement path rechecks the exact episode,
                // file, account and player before installing a new viewing.
                intent.activate(item.previous.route, authority(), readiness(),
                    current = ::current,
                    refuse = { failed() },
                    invalidated = ::failed,
                    launch = { route ->
                        if (current() && (session.host.storyConnection(route) == null ||
                            !ordinary.requestQueue(route, ::current) { failure ->
                                if (failure == null) retire() else failed()
                            })) failed()
                    })
            }
        }
    }
}

@Composable
internal fun StoryReturnButton(action: StoryReturnAction, tv: Boolean, modifier: Modifier = Modifier) {
    val ticket = action.ticket
    val label = when {
        ticket.pending -> "Returning to ${ticket.position}…"
        ticket.failed -> "Couldn’t return. Retry ${ticket.position}"
        else -> "Return to ${ticket.position}"
    }
    val ground = ModernBrowseTheme.Canvas.copy(alpha = 0xEA / 255f)
    Button(
        onClick = action.activate,
        enabled = !ticket.pending,
        colors = ButtonDefaults.buttonColors(containerColor = ground, contentColor = Color.White,
            disabledContainerColor = ground, disabledContentColor = Color.White),
        modifier = modifier.heightIn(min = 48.dp).storyFocus(tv).testTag("place:return"),
    ) {
        Text(if (tv && !ticket.pending) "↑  $label" else label)
    }
}
