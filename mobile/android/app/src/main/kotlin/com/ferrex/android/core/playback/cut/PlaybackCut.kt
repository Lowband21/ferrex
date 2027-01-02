package com.ferrex.android.core.playback.cut

import android.graphics.Bitmap
import android.os.SystemClock
import android.view.KeyEvent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.Player
import com.ferrex.android.core.playback.EpisodeSequence
import com.ferrex.android.core.playback.NativePlaybackEnd
import com.ferrex.android.core.playback.PlaybackContextKind
import com.ferrex.android.core.playback.PlaybackControl
import com.ferrex.android.core.playback.PlaybackPlayerState
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackSessionHost
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** What the screen shows where a title has ended. */
internal enum class CutStage {
    /** The film has the screen to itself. */
    Film,
    /** The picture is gone, and nothing has taken its place. */
    Black,
    /** What comes next takes its time to open. */
    Opening,
    /** The end of one episode on one side, the next one on the other. */
    Between,
    /** Nothing follows. It stays dark until somebody asks for a picture. */
    Rest,
    /** One picture of a title with nothing after it. */
    LookBack,
}

/** A moment that this screen has shown, with its picture. */
internal class CutMoment(val atMs: Long, val lengthMs: Long, val picture: Bitmap)

/** A title that ran to its end on this screen, and what is left of it here. */
internal class CutEnding(
    val launch: Long,
    val route: PlaybackRouteContract,
    val about: EndedTitle,
    val durationMs: Long,
    val moments: List<CutMoment>,
    val tracks: ChosenTracks,
    /** Whether the viewer who saw it is still signed in here. */
    val sameLogin: () -> Boolean,
    /** The viewer's own order of the series, which came with this episode. */
    val order: EpisodeSequence? = null,
    /** The title's own file has played. The moments of another one are elsewhere in it. */
    val own: Boolean = true,
) {
    val next get() = about.following as? Following.Episode

    /** Something may follow, and nobody could say what. */
    val lost get() = about.following == Following.Unknown

    /** The same end, now that more is known of what follows. */
    fun knowing(about: EndedTitle) = CutEnding(launch, route, about, durationMs, moments, tracks, sameLogin, order, own)
}

/**
 * The pause between two episodes, also after the next one has begun, and the rest after a film.
 *
 * It belongs to a visit to the local player and holds only pictures and places. What plays, what comes next and what is
 * saved stay with the host, its queue and their writers: this asks them for the same things as the ordinary controls. It is
 * gone as soon as the viewer leaves, another title starts, or the login changes. All of it lives on the main thread.
 */
internal class PlaybackCut(
    private val host: PlaybackSessionHost,
    private val scope: CoroutineScope,
    private val clock: () -> Long = SystemClock::elapsedRealtime,
) {
    /** Whether something follows, and why. */
    private enum class Way { Waits, ByItself, Asked }

    var stage by mutableStateOf(CutStage.Film)
        private set
    var ending by mutableStateOf<CutEnding?>(null)
        private set

    /** Which of [CutEnding.moments] is on the left. */
    var chosen by mutableIntStateOf(0)
        private set
    var replay by mutableStateOf<CutReplay?>(null)
        private set

    /** The next episode stands still beside the last one, here. Null before it has begun. */
    var heldAtMs by mutableStateOf<Long?>(null)
        private set

    /** The frame it stands on is black. */
    var heldDark by mutableStateOf(false)
        private set

    /** The way back shows over the opening by itself for a moment. Later it comes with the controls. */
    var offered by mutableStateOf(false)
        private set

    /** What did not work. The pictures and the ways out stay. */
    var problem by mutableStateOf<String?>(null)
        private set

    /** Somebody is asking what the next episode is. */
    var looking by mutableStateOf(false)
        private set

    /** The episode after which the viewer wants to stop, this once. */
    private var stopAfter by mutableStateOf<String?>(null)
    val stopsHere get() = stopAfter != null && stopAfter == host.activeRoute?.logicalMediaId

    /** Counts the times that the focus has to move: [towardsPast] to the picture on the left, else to the first choice. */
    var visits by mutableLongStateOf(0)
        private set
    var towardsPast by mutableStateOf(false)
        private set

    /** What plays now came out of a cut, so its controls wait until somebody asks for them. */
    var quiet by mutableStateOf(false)
        private set

    private var way by mutableStateOf(Way.Waits)

    /** What somebody asked for while the host still had the ended player. */
    private var wanted: PlaybackRouteContract? = null

    /** What the queue or this has asked the host's owner to start. */
    private var expected: PlaybackRouteContract? = null

    /** Why the queue did not go on. */
    private var failure: String? = null

    /** A start that nobody has answered yet. */
    private var begun: PlaybackRouteContract? = null

    /** The launch that goes on from [ending]. */
    private var following by mutableStateOf<Long?>(null)

    /** The host has let go of the ended player, or of one that was still opening. */
    private var released by mutableStateOf(false)

    private var sitting: Sitting? = null
    private var watched: (() -> Boolean)? = null
    private var frames: FrameSource? = null
    private var timer: Job? = null
    private var arrival: Job? = null
    private var probe: Job? = null
    private var heldMoves = false
    private var hint: Job? = null
    private var leaving: Job? = null
    private var hiddenAtMs: Long? = null
    private var search: Job? = null

    /** When the screen changed under the viewer's hand. */
    private var changedAtMs: Long? = null

    /** Nobody can have seen the choices that are here now. Whoever presses already means what was here before. */
    val unseen get() = changedAtMs?.let { clock() - it < UNSEEN_MS } == true

    /** It has the screen. What is below keeps quiet and takes no input. */
    val covers get() = stage != CutStage.Film

    /** Nothing plays or waits to play any more. Only the visit is still there. */
    val resting get() = covers && released

    val moment get() = ending?.moments?.getOrNull(chosen)
    val hasEarlier get() = chosen > 0
    val hasLater get() = ending?.let { chosen < it.moments.lastIndex } == true

    /** Something is on its way, and can still be stopped. */
    val opens get() = way != Way.Waits && (stage == CutStage.Opening || stage == CutStage.Black)

    // ---- The screen that shows the player.

    /**
     * [screen] tells whether somebody looks at the player: in front, and larger than a picture in a corner. Both belong to
     * the surface that is there now. The answer lets go of them.
     */
    fun watch(screen: () -> Boolean, frames: FrameSource): () -> Unit {
        watched = screen
        this.frames = frames
        return {
            if (watched === screen) {
                watched = null
                this.frames = null
            }
        }
    }

    /** The pictures of what plays, also while its screen is made anew. */
    fun sitting(launch: Long): Sitting = sitting?.takeIf { it.launch == launch } ?: Sitting(launch).also { sitting = it }

    /** Only an ordinary title, played here for whoever sits here. A channel, a party or another device goes on in its own way. */
    private fun admitted(launch: Long) = watched?.invoke() == true && host.uiVisible && !host.remoteControlSelected &&
        host.context?.kind == PlaybackContextKind.Ordinary && !host.sharedPlayback() && host.partyEndedLaunch != launch &&
        host.activeRoute?.channelOccurrence == null

    // ---- A title ends.

    /** The host has reported the end. Whether the next episode follows is still up to its queue. */
    fun ended(end: NativePlaybackEnd) {
        val stops = stopsHere
        clear()
        // The queue has to know it even where nobody looks.
        if (stops) stopAfter = end.route.logicalMediaId
        val about = if (admitted(end.launch)) host.queueBinding?.ending(end.route) else null
        val seen = sitting(end.launch).apply { over = true }
        val next = about?.following as? Following.Episode
        // Whoever pressed Next before the end has chosen already, and can still think better of it.
        val asked = host.queueBinding?.asked
        // Nothing here could tell of any other title that is on its way.
        if (about == null || asked != null && asked.logicalMediaId != next?.route?.logicalMediaId) return
        seen.runs.observe(end.positionMs, clock(), host.partySpeed())
        val duration = end.durationMs.takeIf { it > 0 } ?: end.positionMs
        val moments = seen.reel.moments(seen.runs, duration).map { CutMoment(it.atMs, excerptMs(it.atMs, duration), it.picture) }
        val order = host.episodeSequence(end.route)
        ending = CutEnding(end.launch, end.route, about, duration, moments,
            ChosenTracks(host.trackIntent, host.player?.trackSelectionParameters, order?.dialogue), host.login(), order, host.playsOwnFile)
        chosen = moments.lastIndex.coerceAtLeast(0)
        way = if (asked != null) Way.Asked else if (next != null && !next.waits && !stops) Way.ByItself else Way.Waits
        wanted = asked
        expected = asked
        stage = CutStage.Black
        // Somebody may still be winding forward.
        changedAtMs = clock()
        after(if (next == null && ending?.lost == false) FILM_BLACK_MS else EPISODE_BLACK_MS) {
            if (stage == CutStage.Black) if (opens) {
                stage = CutStage.Opening
                visit(false)
            } else settle()
        }
        lookUp()
    }

    /**
     * Asks once more which episode is next. The end was settled without an answer, so one that comes now only fills in the
     * empty side: it waits for Play, however soon it is there.
     */
    fun lookUp() {
        val over = ending?.takeIf { it.lost && !looking } ?: return
        looking = true
        problem = null
        search = scope.launch {
            val found = withTimeoutOrNull(LOOKUP_MS) { read(over) }
            looking = false
            if (ending !== over || found == null || found.following == Following.Unknown) return@launch
            ending = over.knowing(found)
            if (stage == CutStage.Rest) settle()
        }
    }

    /**
     * The queue of the ended player can be reading the same library, and gives up when that player goes. Whoever joined it
     * hears of that as if they had been cancelled themselves, and reads once more.
     */
    private suspend fun read(over: CutEnding): EndedTitle? {
        repeat(2) {
            try { return host.queueBinding?.lookUp(over.route, over.order) }
            catch (_: CancellationException) { currentCoroutineContext().ensureActive() }
            catch (_: Exception) { return null }
        }
        return null
    }

    /**
     * Somebody wound the title back before its end was confirmed. It runs again, and needs the screen for itself. The host
     * takes only one end of a viewing, so this does not come back.
     */
    fun resumed(launch: Long) { if (ending?.launch == launch) clear() }

    /**
     * The queue asks once the end is confirmed, with the [next] it would start now. Null leaves the decision with it. Its
     * list can have changed since the end: nobody is taken to another episode than the one they asked for or were told of.
     */
    fun goesOn(launch: Long, next: PlaybackRouteContract?): Boolean? {
        val over = ending?.takeIf { it.launch == launch } ?: return if (stopsHere) false else null
        if (way == Way.Waits) return false
        val told = if (way == Way.Asked) wanted else over.next?.route
        if (next != null && next == told) return true
        val now = host.queueBinding?.ending(over.route)
        val follows = (now?.following as? Following.Episode)?.takeIf { it.route == next }
        // From another file, perhaps, and still the same episode.
        val same = follows != null && next?.logicalMediaId == told?.logicalMediaId
        if (way == Way.Asked) {
            // Any other one is not what they asked for. They get theirs from here, once the queue has let go.
            if (same) {
                ending = over.knowing(now)
                wanted = next
            }
            return same
        }
        if (now != null) ending = over.knowing(now)
        // As long as it is black, nobody was told anything.
        if (follows != null && !follows.waits && (same || stage == CutStage.Black)) return true
        way = Way.Waits
        if (stage != CutStage.Black) settle()
        lookUp()
        return false
    }

    /** The queue starts [route] for what ended. Until it is there, [mayFollow] is asked again. */
    fun advancing(launch: Long, route: PlaybackRouteContract) { if (ending?.launch == launch) expected = route }

    fun mayFollow(launch: Long) = ending?.launch != launch || way != Way.Waits

    /** Whether the visit goes on without the player of [launch]. */
    fun outlives(launch: Long) = covers && (ending?.launch == launch || following == launch)

    /** The queue could not go on, or not confirm the end. */
    fun failed(message: String) { if (ending != null && following == null) failure = message }

    /** The host has let go of [launch]. [kept]: it only gave the player back, and the same episode can go on later. */
    fun finished(launch: Long, outlived: Boolean, replaced: Boolean, kept: Boolean = false) {
        // Its pictures were for its end, and that is not coming any more.
        if (sitting?.launch == launch) sitting = null
        // Another one of the same evening is about to take its place.
        if (!outlived && replaced && ending?.launch == launch && expected != null) return
        if (!outlived) {
            val stop = stopAfter.takeIf { kept || replaced }
            if (ending != null || stopAfter != null) clear()
            stopAfter = stop
            return
        }
        released = true
        following = null
        if (!host.uiVisible) forgetLater()
        val asks = wanted
        if (way == Way.Asked && asks != null && expected == null) return begin(asks)
        val came = way != Way.Waits
        way = Way.Waits
        expected = null
        wanted = null
        if (came) settle()
        problem = failure ?: problem
        failure = null
    }

    /** The host has a new player. Only the one that was expected belongs to what ended. */
    fun launched(launch: Long, route: PlaybackRouteContract) {
        if (stopAfter != route.logicalMediaId) stopAfter = null
        quiet = false
        sitting = null
        if (ending == null) return
        if (expected != route || way == Way.Waits) return clear()
        following = launch
        released = false
        arrival?.cancel()
        arrival = scope.launch {
            while (host.launchId == launch && following == launch) {
                val state = host.state.value
                if (state is PlaybackPlayerState.Ready && host.ordinaryRenderingObserved) return@launch arrived(route)
                // The ordinary player says what is wrong, and what can be done about it.
                if (state is PlaybackPlayerState.Error || state is PlaybackPlayerState.SessionInvalidated ||
                    host.feedback.value.let { it.panel || it.retry || it.signOut }) return@launch reveal()
                delay(FRAME_MS)
            }
        }
    }

    private fun arrived(route: PlaybackRouteContract) {
        val byItself = way == Way.ByItself
        way = Way.Waits
        expected = null
        wanted = null
        reveal()
        quiet = true
        // Whoever watches the same film again has nothing to go back to.
        if (route != ending?.next?.route) return clear().also { quiet = true }
        if (!byItself) return
        offered = true
        hint?.cancel()
        hint = scope.launch {
            delay(OFFER_MS)
            offered = false
        }
    }

    /** Back to the film, or to what the ordinary player has to say. */
    private fun reveal() {
        timer?.cancel()
        replay?.close()
        replay = null
        problem = null
        letGo()
        stage = CutStage.Film
    }

    /** What stays on the screen when nothing opens. */
    private fun settle(past: Boolean = false) {
        timer?.cancel()
        letGo()
        val picture = past && moment != null
        stage = when {
            ending?.next != null -> CutStage.Between
            picture -> CutStage.LookBack
            else -> CutStage.Rest
        }
        visit(picture)
    }

    /** [expected]: the viewer has just asked for exactly this, and may go on as fast as they like. */
    private fun visit(past: Boolean, expected: Boolean = false) {
        towardsPast = past
        visits++
        if (!expected) changedAtMs = clock()
    }

    private fun after(ms: Long, action: () -> Unit) {
        timer?.cancel()
        timer = scope.launch {
            delay(ms)
            action()
        }
    }

    // ---- The viewer.

    /** Somebody wants the choices now, [past]: and to look back. What is on its way does not carry them off any more. */
    fun wake(past: Boolean = false) {
        if (stage != CutStage.Black) return
        if (opens) stay(past) else settle(past)
    }

    /** What comes next waits, whatever still arrives of it. */
    fun stay(past: Boolean = false) {
        if (!opens) return
        val opening = following
        way = Way.Waits
        wanted = null
        host.awaitServer(false)
        settle(past)
        // It was on its way already, and nobody has seen anything of it.
        if (opening != null && host.launchId == opening) host.finish(opening, rest = true)
    }

    /** From the picture on the right: go on where it stands, or start it. */
    fun goOn() {
        if (stage != CutStage.Between || replay != null) return
        if (heldAtMs != null) resume() else ending?.next?.let { ask(it.route) }
    }

    /** Once more from the beginning, where nothing follows. */
    fun playAgain() {
        if (stage != CutStage.Rest && stage != CutStage.LookBack || replay != null || ending?.lost == true) return
        ending?.route?.let { ask(it.copy(startOver = true, startPositionSeconds = 0.0)) }
    }

    private fun ask(route: PlaybackRouteContract) {
        way = Way.Asked
        wanted = route
        problem = null
        stage = CutStage.Opening
        visit(false)
        // Until then the queue has the end in hand. It goes on with the next episode by itself, or lets go.
        if (released) begin(route)
    }

    private fun begin(route: PlaybackRouteContract) {
        val over = ending ?: return
        expected = route
        // Somebody held it up and wants it after all.
        if (begun == route) return
        begun = route
        fun current() = ending === over && expected == route && way == Way.Asked
        val accepted = host.startAfterCut(route, ::current) { said ->
            if (begun == route) begun = null
            if (said != null && current()) refused(said)
        }
        if (accepted) return
        begun = null
        if (current()) refused("It could not start. Try again.")
    }

    private fun refused(said: String) {
        way = Way.Waits
        expected = null
        wanted = null
        settle()
        problem = said
    }

    /** Whether the end of the last episode is still one step away from what plays. */
    val canGoBack: Boolean get() = stage == CutStage.Film && ending != null && following != null && host.launchId == following &&
        !host.remoteControlSelected && !host.sharedPlayback()

    /** Holds the episode that plays exactly here, and puts the end of the last one beside it. */
    fun goBack(): Boolean {
        val launch = following?.takeIf { canGoBack && host.state.value is PlaybackPlayerState.Ready } ?: return false
        val player = host.player ?: return false
        if (player.playWhenReady) host.dispatchControl(PlaybackControl.SetPlaying(false), stillCurrent = { host.launchId == launch })
        if (player.playWhenReady || following != launch) return false
        offered = false
        problem = null
        chosen = ending?.moments?.lastIndex?.coerceAtLeast(0) ?: 0
        stage = CutStage.Between
        hold(player.currentPosition.coerceAtLeast(0))
        visit(false)
        return true
    }

    /**
     * The next episode stands at [atMs] now. Whether the frame of that place is black takes a moment to find out, and by
     * then it can be another frame, another pause or another film: then nobody asks for the answer any more. [there]: the
     * frame is on the screen, and not still on its way after somebody wound it.
     */
    private fun hold(atMs: Long, there: Boolean = true) {
        heldAtMs = atMs
        heldDark = false
        heldMoves = !there
        probe?.cancel()
        val launch = following
        val source = frames?.takeIf { there } ?: return
        probe = scope.launch {
            delay(FRAME_MS)
            val dark = MomentSampler.dark(source) == true
            ensureActive()
            if (following == launch && heldAtMs == atMs && stage == CutStage.Between && frames === source) heldDark = dark
        }
    }

    private fun letGo() {
        probe?.cancel()
        heldAtMs = null
        heldDark = false
        heldMoves = false
    }

    private fun resume() {
        val launch = following
        // Where it cannot go on, the ordinary player shows why.
        if (launch != null) host.dispatchControl(PlaybackControl.SetPlaying(true), stillCurrent = { host.launchId == launch })
        reveal()
        quiet = true
    }

    fun lookBack() {
        if (stage != CutStage.Rest || moment == null || ending?.lost == true) return
        stage = CutStage.LookBack
        visit(true, expected = true)
    }

    /** One moment earlier or later. False at either end. */
    fun step(later: Boolean): Boolean {
        val to = chosen + if (later) 1 else -1
        if (replay != null || to !in (ending ?: return false).moments.indices) return false
        // Whoever looks around is not carried off.
        stay()
        chosen = to
        problem = null
        visit(true, expected = true)
        return true
    }

    /** Plays the moment on the left. The other episode stays where it is. */
    fun replayMoment() {
        val over = ending ?: return
        val moment = moment ?: return
        if (replay != null || stage != CutStage.Between && stage != CutStage.LookBack && stage != CutStage.Opening) return
        stay()
        problem = null
        // Asked for every time: the connection and the grant come and go while somebody sits here.
        val source = host.excerpts(over.route)?.takeIf { over.sameLogin() && it.current() } ?: return unavailable()
        val next = CutReplay(moment.atMs, moment.lengthMs, source, host.filmAgain(over.route, source, over.tracks.intent, over.own), over.tracks,
            host.reportedVolume(1f), host.makeExcerptPlayer, scope, clock) { failed ->
            replay = null
            visit(true)
            if (failed) unavailable()
        }
        replay = next
        changedAtMs = clock()
        next.start()
    }

    private fun unavailable() { problem = "This moment can’t be replayed right now" }

    fun endReplay() {
        val running = replay ?: return
        running.close()
        replay = null
        visit(true)
    }

    /** Whether an episode follows by itself that somebody may not want tonight. */
    val canStopHere: Boolean get() = !covers && !host.sharedPlayback() && !host.remoteControlSelected &&
        host.activeRoute?.let { host.queueBinding?.runsOn(it) } == true

    fun stopHere(stops: Boolean) { stopAfter = host.activeRoute?.logicalMediaId.takeIf { stops && canStopHere } }

    // ---- Everything else that can happen to it.

    /** The host's player says something new. Play on a headset or in the notification means the held episode. */
    fun changed() {
        if (heldAtMs == null || stage != CutStage.Between) return
        val player = host.player?.takeIf { host.launchId == following } ?: return
        if (player.playWhenReady) {
            reveal()
            quiet = true
            return
        }
        // Somebody can wind it from another remote.
        val at = player.currentPosition.coerceAtLeast(0)
        val there = player.playbackState == Player.STATE_READY
        if (at != heldAtMs || there == heldMoves) hold(at, there)
    }

    /** Headset keys reach the picture that moves, and never the episode that is held behind it. Null without one. */
    fun mediaControl(control: PlaybackControl): Boolean? {
        val running = replay ?: return null
        if (control is PlaybackControl.SetPlaying && control.playing == running.paused) running.toggle()
        return true
    }

    fun mediaKey(event: KeyEvent): Boolean {
        val running = replay ?: return false
        val pressed = event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0
        when (event.keyCode) {
            KeyEvent.KEYCODE_MEDIA_PLAY -> if (pressed) mediaControl(PlaybackControl.SetPlaying(true))
            KeyEvent.KEYCODE_MEDIA_PAUSE -> if (pressed) mediaControl(PlaybackControl.SetPlaying(false))
            KeyEvent.KEYCODE_HEADSETHOOK, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> if (pressed) running.toggle()
            KeyEvent.KEYCODE_MEDIA_STOP -> if (pressed) endReplay()
            KeyEvent.KEYCODE_MEDIA_NEXT, KeyEvent.KEYCODE_MEDIA_PREVIOUS,
            KeyEvent.KEYCODE_MEDIA_REWIND, KeyEvent.KEYCODE_MEDIA_FAST_FORWARD -> Unit
            else -> return false
        }
        return true
    }

    fun visible(visible: Boolean) {
        leaving?.cancel()
        leaving = null
        val since = hiddenAtMs
        hiddenAtMs = if (visible) null else clock()
        if (visible) {
            // The timer stands still while the device sleeps. The clock does not.
            if (resting && since != null && clock() - since >= FORGET_MS) host.leaveCut()
            return
        }
        endReplay()
        offered = false
        // Whoever pressed Play and left finds the same choice again. What follows by itself does so without a screen as
        // well, and then nobody needs this.
        when {
            !opens -> Unit
            released -> stay()
            else -> clear()
        }
        if (resting) forgetLater()
    }

    private fun forgetLater() {
        leaving?.cancel()
        leaving = scope.launch {
            delay(FORGET_MS)
            if (resting) host.leaveCut()
        }
    }

    /** The controls of what plays now were asked for. From here on they come and go as ever. */
    fun loud() { quiet = false }

    fun authorityChanged() {
        val over = ending ?: return
        if (!over.sameLogin() || host.definiteAuthorityLoss(over.route) != null) abandon()
    }

    /** The visit has no player left that could end it. */
    fun abandon() {
        val alone = resting
        clear()
        if (alone) host.finish(host.launchId, authorized = false)
    }

    fun clear() {
        listOf(timer, arrival, hint, leaving, search).forEach { it?.cancel() }
        looking = false
        changedAtMs = null
        replay?.close()
        replay = null
        stage = CutStage.Film
        ending = null
        chosen = 0
        letGo()
        offered = false
        problem = null
        stopAfter = null
        way = Way.Waits
        wanted = null
        expected = null
        begun = null
        failure = null
        following = null
        released = false
    }

    private companion object {
        /** An opening that is faster than this never shows that somebody waits for it. */
        const val EPISODE_BLACK_MS = 1_000L
        const val FILM_BLACK_MS = 2_600L
        const val OFFER_MS = 4_500L
        const val FRAME_MS = 50L
        const val LOOKUP_MS = 15_000L
        /** As long as a new pair takes to appear. */
        const val UNSEEN_MS = 350L
        /** As long as a paused film keeps its player. */
        const val FORGET_MS = 600_000L
    }
}
