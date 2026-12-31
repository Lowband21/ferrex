@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.os.SystemClock
import android.view.KeyEvent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.media3.common.C
import androidx.media3.common.Player
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** The decoder may retain the old bytes after a file is replaced in place.
 * This proof belongs to its native generation, across Activity recreation,
 * changes of controls and retries. A confirmed consent toggle deliberately
 * rotates the server revision. A status refresh alone cannot do that. */
internal class StorySourcePin {
    private var bound: StorySource? = null
    var entry: StoryEntry? = null
    var retired by mutableStateOf(false)
        private set

    fun accept(fresh: StorySource, toggled: Boolean? = null): Boolean {
        if (retired) return false
        val old = bound
        if (old != null) {
            val sameEdition = !old.fileRevision.isNullOrBlank() && old.fileRevision == fresh.fileRevision
            val changedEdition = old.fileRevision != null && fresh.fileRevision != null &&
                old.fileRevision != fresh.fileRevision
            val changedConsent = sameEdition && old.enabled != fresh.enabled && toggled == fresh.enabled
            if (!old.file.equals(fresh.file, ignoreCase = true) ||
                changedEdition || old.revision != fresh.revision && !changedConsent
            ) {
                retire()
                return false
            }
        }
        bound = fresh
        return true
    }

    fun retire() {
        retired = true
        bound = null
        entry = null
    }
}

/** A foreground visit to one ordinary player. This object lives on the main
 * looper. The service retains its original source, clock, queue, and writer.
 * No replay position or completion is ever sent to that service. */
internal class StorySession(
    private val connection: StoryConnection,
    private val parent: Player,
    private val scope: CoroutineScope,
    private val admitted: () -> Boolean,
    private val rendered: () -> Boolean,
    private val mutation: () -> Long,
    private val clock: () -> Long = SystemClock::elapsedRealtime,
    private val shared: () -> Boolean = { false },
    private val party: () -> StoryRoom? = { null },
    private val sourcePin: StorySourcePin = StorySourcePin(),
    initiallyHidden: Boolean = false,
    private val saveHidden: (Boolean) -> Unit = {},
    private val playerNotice: (String) -> Unit = {},
) : Player.Listener {
    private val intervals = StoryIntervals()
    private val exchangeRun = ExchangeRun()
    private var marker: Job? = null
    private var pendingMark: Long? = null
    private var source by mutableStateOf<StorySource?>(null)
    private var report: Job? = null
    private var sending: List<StoryInterval> = emptyList()
    private var operation: Job? = null
    private var maintenance: Job? = null
    private var priming: Job? = null
    private var primed: StoryReader? = null
    private var returning: Job? = null
    private var stopped = false
    private var nextFlush = 0L
    private var priorIntent = 0L
    private class Pause(
        val at: Long, val intent: Long, var resume: Boolean, val room: StoryRoom?, val exchange: Boolean,
    ) {
        var catchUpAfterConsent = false
    }
    private var pause by mutableStateOf<Pause?>(null)
    private class Child(val replay: StoryReader, val player: Player)
    private var child: Child? = null

    // A played replay retains only the private lease reference and the
    // counts needed to verify a copy. Temporary context is never copied.
    private class Played(val id: String, val duration: Long, val clips: Int, val at: Long) {
        fun fresh(now: Long) = now - at in 0 until 600_000L
    }
    private var recent by mutableStateOf<Played?>(null)

    var checkingEntry by mutableStateOf(false)
        private set
    var available by mutableStateOf(false)
        private set
    val open get() = pause != null
    val exchanging get() = pause?.exchange == true
    var retryableExchange by mutableStateOf(false)
        private set
    var exchangeAvailable by mutableStateOf(false)
        private set
    val enabled get() = source?.enabled == true
    val sharing get() = pause?.room != null || shared()
    val sourceChanged get() = sourcePin.retired
    val canManage get() = !sharing && !sourceChanged && source?.canManage == true
    var together by mutableStateOf<StoryTogether?>(null)
        private set
    var reportFailed by mutableStateOf(false)
        private set
    var unverified by mutableStateOf(false)
        private set
    var confirming by mutableStateOf(false)
        private set
    var busy by mutableStateOf(false)
        private set
    var message by mutableStateOf<String?>(null)
        private set
    var query by mutableStateOf("")
        private set
    var phrases by mutableStateOf<List<String>?>(null)
        private set
    var more by mutableStateOf<Int?>(null)
        private set
    var reader by mutableStateOf<StoryReader?>(null)
        private set
    var edits by mutableStateOf<List<SavedStoryEdit>?>(null)
        private set
    var selected by mutableStateOf<SavedStoryEdit?>(null)
        private set
    var sceneStarts by mutableStateOf<List<StorySceneStart>?>(null)
        private set
    var playback by mutableStateOf<StoryEditPlayback?>(null)
        private set
    var draft by mutableStateOf(StoryDraft())
        private set
    var authoring by mutableStateOf(false)
        private set
    var cuts by mutableStateOf<List<SavedStoryEdit>?>(null)
        private set
    var deleting by mutableStateOf(false)
        private set
    var review by mutableStateOf<StoryReview?>(null)
        private set
    var document by mutableStateOf<StoryDocument?>(null)
        private set
    val pausedAt get() = pause?.at ?: 0L
    val canRewind get() = pausedAt > 0 && parent.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)
    private val managing get() = canManage && enabled && !unverified && !confirming
    val canAppendReplay get() = managing && authoring && draft.start == null && cuts == null &&
        recent?.fresh(clock()) == true

    val pauseSupported get() = source?.pauseContext == true && !sharing && !sourceChanged && !unverified
    var hiddenOnPause by mutableStateOf(initiallyHidden)
        private set
    var moment by mutableStateOf<StoryPause?>(null)
        private set
    val card get() = moment?.takeIf {
        available && pauseSupported && !hiddenOnPause && !open && !it.dismissed &&
            it.suggestion != null && (enabled || canManage)
    }
    var includeEarlier by mutableStateOf(false)
        private set
    var confirmation by mutableStateOf<StoryConfirmation?>(null)
        private set
    private var provisional: StoryReader? = null
    private var invitationShown = false
    private var suggestionShown = false
    private var catchUp = false
    var recapAfterConfirm by mutableStateOf(false)
        private set

    private fun here(token: StoryPause): Boolean = pauseSupported &&
        moment === token && source === token.source && eligible() && !parent.playWhenReady &&
        mutation() == token.intent && token.at == parent.currentPosition && token.includeEarlier == includeEarlier &&
        (!enabled || token.language == selectedLanguage(C.TRACK_TYPE_TEXT) &&
            token.audio == selectedLanguage(C.TRACK_TYPE_AUDIO))

    private fun forgetMoment() {
        moment?.read?.cancel()
        moment = null
        confirmation = null
        recapAfterConfirm = false
        catchUp = false
    }

    private fun clearExtra() {
        includeEarlier = false
        forgetMoment()
    }

    private fun refreshMoment() {
        val current = moment
        if (sharing || sourceChanged || unverified) {
            clearExtra()
            return
        }
        if (current != null && here(current)) return
        forgetMoment()
        if (exchanging || !pauseSupported || !available || busy || !eligible() || parent.playWhenReady ||
            !open && (hiddenOnPause || suggestionShown) || reader != null || edits != null || authoring || confirming
        ) return
        if (!enabled && (!canManage || invitationShown || open)) return
        val token = StoryPause(source ?: return, parent.currentPosition, mutation(),
            if (enabled) selectedLanguage(C.TRACK_TYPE_TEXT) else null,
            if (enabled) selectedLanguage(C.TRACK_TYPE_AUDIO) else null, includeEarlier)
        moment = token
        if (!enabled) {
            invitationShown = true
            token.suggestion = StoryShortcut.Explore
            return
        }
        token.read = scope.launch {
            try {
                if (!open) delay(350) // brief transport transitions and scrubbing
                if (!settleReports { here(token) }) return@launch
                val result = connection.context(token.source, token.at, token.language, token.audio, token.includeEarlier)
                if (!here(token)) return@launch
                token.context = result
                if (!open && !token.dismissed && !reportFailed && !suggestionShown) {
                    token.suggestion = result.pauseAction(canManage, includeEarlier)
                    suggestionShown = token.suggestion != null
                }
                if (catchUp && open && !busy) {
                    when {
                        result.hasRecap -> preview(StoryMode.Recap)
                        result.canIncludeEarlier && !includeEarlier && canManage -> {
                            recapAfterConfirm = true
                            confirmation = StoryConfirmation.Earlier
                        }
                        result.canRecapMovie && canManage -> {
                            recapAfterConfirm = true
                            confirmation = StoryConfirmation.Movie
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (here(token)) token.failed = true
            } finally {
                if (moment === token) catchUp = false
            }
        }
    }

    /** The user asked for a recap on Details. Account consent can unblock
     * the read, but never substitutes for consent to use missing history. */
    private fun beginCatchUp(token: Pause) {
        if (sharing || sourceChanged || !holds(token)) return
        token.catchUpAfterConsent = !enabled
        if (!enabled) return
        if (!pauseSupported) {
            preview(StoryMode.Recap)
            return
        }
        refreshMoment()
        catchUp = true
    }

    fun retryContext() {
        if (busy || !open || !pauseSupported) return
        message = null
        forgetMoment()
        refreshMoment()
    }

    fun hideOnPause(hidden: Boolean) {
        if (!pauseSupported || busy) return
        hiddenOnPause = hidden
        saveHidden(hidden)
        if (hidden && !open) forgetMoment()
    }

    fun dismissCard(token: StoryPause) {
        if (moment === token && !open) token.dismissed = true
    }

    // Reading uses only the verified reply for this parked frame.
    fun readLine(token: StoryPause) {
        if (card === token && here(token) && token.canRead) token.lineRevealed = true
    }

    fun shortcut(token: StoryPause, action: StoryShortcut) {
        if (card !== token || !here(token)) return
        if (action == StoryShortcut.Follow && token.visiblePhrase == null) return
        show()
        if (open && here(token)) {
            act(token, action)
            if (confirmation != null) recapAfterConfirm = true
        }
    }

    fun act(token: StoryPause, action: StoryShortcut) {
        if (!open || busy || !here(token) || !enabled || confirmation != null) return
        val context = token.context ?: return
        catchUp = false
        when (action) {
            StoryShortcut.Explore -> Unit
            StoryShortcut.Follow -> {
                changeQuery(context.phrase ?: return)
                preview(StoryMode.Thread)
            }
            StoryShortcut.Recent -> if (context.recent > 0) preview(StoryMode.Recent)
            StoryShortcut.Callback -> if (context.connection) preview(StoryMode.Callback)
            StoryShortcut.Recap -> if (context.hasRecap) preview(StoryMode.Recap)
            StoryShortcut.Earlier -> if (canManage && context.canIncludeEarlier && !includeEarlier) {
                confirmation = StoryConfirmation.Earlier
            }
            StoryShortcut.Movie -> if (canManage && context.canRecapMovie) confirmation = StoryConfirmation.Movie
        }
    }

    fun onlyWatchedHere() {
        if (open && !busy && includeEarlier && canManage) useEarlier(false)
    }

    private fun useEarlier(include: Boolean) {
        includeEarlier = include
        phrases = null
        more = null
        query = ""
        recent = null
        retryContext()
    }

    fun confirmExtra(token: StoryPause) {
        if (!open || busy || !here(token) || !canManage) return
        when (confirmation) {
            StoryConfirmation.Earlier -> if (token.context?.canIncludeEarlier == true) {
                val requested = recapAfterConfirm
                useEarlier(true)
                catchUp = requested
            }
            StoryConfirmation.Movie -> if (token.context?.canRecapMovie == true) {
                requestPreview(StoryMode.MovieSoFar, approved = token)
            }
            null -> Unit
        }
    }

    private fun eligible() = !stopped && connection.current() && admitted() &&
        parent.playbackState == Player.STATE_READY && parent.playerError == null &&
        !parent.isPlayingAd && parent.duration > 0 && parent.currentPosition in 0..parent.duration

    private fun frozen(token: Pause) = pause === token &&
        mutation() == token.intent && !parent.playWhenReady && parent.currentPosition == token.at &&
        (if (token.room == null) !shared() else shared() && token.room == party())
    private fun holds(token: Pause) = frozen(token) && eligible()

    private fun pausedRoom(): StoryRoom? {
        val file = source?.file ?: return null
        if (!enabled || parent.playWhenReady) return null
        return party()?.takeIf { it.matches(file, parent.currentPosition) && it.clock.nowUs() != null }
    }

    // The system picker owns the screen temporarily. No decoder is running
    // and the same parent clock, owner and login are required on its return.
    private fun stillOpen(token: Pause) = frozen(token) && (document != null || eligible())

    override fun onEvents(player: Player, events: Player.Events) {
        if (events.containsAny(Player.EVENT_POSITION_DISCONTINUITY, Player.EVENT_MEDIA_ITEM_TRANSITION,
                Player.EVENT_PLAYER_ERROR, Player.EVENT_TRACKS_CHANGED)) {
            exchangeRun.clear()
            if (exchanging) dismiss(false)
        }
        if (checkingEntry && (player.playWhenReady || shared() || events.containsAny(
                Player.EVENT_POSITION_DISCONTINUITY, Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_PLAYER_ERROR))) {
            checkingEntry = false
            sourcePin.entry = null
        }
        if (events.containsAny(Player.EVENT_POSITION_DISCONTINUITY, Player.EVENT_MEDIA_ITEM_TRANSITION,
                Player.EVENT_PLAYER_ERROR, Player.EVENT_TRACKS_CHANGED) || player.playWhenReady) {
            forgetMoment()
        }
        if (events.containsAny(
                Player.EVENT_POSITION_DISCONTINUITY, Player.EVENT_MEDIA_ITEM_TRANSITION,
                Player.EVENT_PLAYBACK_STATE_CHANGED, Player.EVENT_PLAYBACK_PARAMETERS_CHANGED,
                Player.EVENT_IS_PLAYING_CHANGED, Player.EVENT_PLAY_WHEN_READY_CHANGED,
                Player.EVENT_TIMELINE_CHANGED, Player.EVENT_PLAYER_ERROR,
            )
        ) {
            intervals.interrupt()
            pause?.let {
                if (!stillOpen(it) || events.containsAny(
                        Player.EVENT_POSITION_DISCONTINUITY, Player.EVENT_MEDIA_ITEM_TRANSITION, Player.EVENT_PLAYER_ERROR,
                    )
                ) dismiss(false)
            }
        }
    }

    private fun entryUnavailable() {
        playerNotice("Story isn’t available here. Press play to continue.")
    }

    /** A missing source route on an older server hides Story for this visit.
     * The ordinary player neither waits for this probe nor handles its errors. */
    suspend fun observe() {
        if (sourceChanged) {
            // Details could not know that another file of the title would play.
            if (sourcePin.entry != null) entryUnavailable()
            sourcePin.entry = null
            return
        }
        while (!eligible() && !stopped && connection.current()) delay(300)
        if (!eligible() || sourceChanged) return
        val entry = sourcePin.entry
        fun entryCurrent() = entry != null && sourcePin.entry === entry && !shared() &&
            eligible() && !parent.playWhenReady && mutation() == entry.intent && parent.currentPosition == entry.at
        checkingEntry = entryCurrent()
        val initial = try { connection.source() }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) {
                if (entryCurrent()) {
                    sourcePin.entry = null
                    entryUnavailable()
                }
                return
            } finally {
                checkingEntry = false
            }
        if (stopped || !sourcePin.accept(initial)) return
        source = initial
        val requested = entryCurrent()
        if (!requested && entry != null && sourcePin.entry === entry && eligible() && !shared() &&
            !parent.playWhenReady && mutation() == entry.intent) entryUnavailable()
        sourcePin.entry = null
        if (source?.canManage != true && !enabled) {
            if (requested) entryUnavailable()
            if (!initial.tools) return
        }
        nextFlush = clock() + 15_000
        priorIntent = mutation()
        if (requested && (canManage || enabled)) {
            available = true
            show()
            pause?.let(::beginCatchUp)
        }
        while (currentCoroutineContext().isActive && !stopped && connection.current()) {
            val ordinary = eligible()
            available = ordinary && !sourceChanged && (if (shared()) pausedRoom() != null else canManage || enabled)
            pause?.let { if (!stillOpen(it)) dismiss(false) }
            reader?.let { if (!it.current()) ended(it, failed = true) }
            val intent = mutation()
            if (intent != priorIntent) intervals.interrupt()
            priorIntent = intent
            // A party follower can observe its own ordinary presentation
            // while the transport is running. It cannot open a private reel.
            val record = ordinary && !open && enabled && !unverified && !sourceChanged
            val now = clock()
            exchangeAvailable = ordinary && source?.tools == true && !sourceChanged && !sharing && !unverified
            if (!exchangeAvailable || !rendered()) exchangeRun.clear()
            else if (!open) exchangeRun.sample(parent.currentPosition, now, parent.playbackParameters.speed)
            if (sourceChanged || recent?.fresh(now) == false) recent = null
            if (record && rendered() && parent.isPlaying) {
                intervals.observe(parent.currentPosition, now, parent.playbackParameters.speed)
            } else intervals.interrupt()
            if (record && report?.isActive != true && (now >= nextFlush || intervals.interrupted)) {
                nextFlush = now + 15_000
                report = scope.launch { flush() }
            }
            refreshMoment()
            delay(300)
        }
        stop()
    }

    // A pause read, manual preview and periodic sampler may meet at the
    // same frame. Only one job owns a pending report, and a cancelled read
    // never cancels evidence of frames already presented.
    private suspend fun settleReports(current: () -> Boolean): Boolean {
        while (enabled && !unverified && !sourceChanged && current()) {
            val running = report
            when {
                running?.isActive == true -> running.join()
                intervals.interrupted -> {
                    report = scope.launch { flush() }
                    report?.join()
                }
                else -> return true
            }
        }
        return false
    }

    private suspend fun flush() {
        val selected = source ?: return
        if (!enabled || unverified || sourceChanged || !eligible()) return
        val spans = intervals.take()
        if (spans.isEmpty()) return
        sending = spans
        try {
            connection.report(selected, spans)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (problem: Exception) {
            if (source === selected) {
                intervals.clear()
                recent = null
                unverified = true
                reportFailed = true
                clearExtra()
                if (problem is StoryCoverageRejected) sourcePin.retire()
            }
        } finally {
            if (sending === spans) sending = emptyList()
        }
    }

    /** The caller is the local screen adapter, never a timer, service or
     * receiver. A delivered setter alone is insufficient. Take a snapshot
     * before the effect and require an observed change on that same screen. */
    fun beforeScreenInput(control: PlaybackControl): (() -> Unit)? {
        if (control !is PlaybackControl.Seek && control != PlaybackControl.SeekBack && control != PlaybackControl.SeekForward &&
            control !is PlaybackControl.Volume && control !is PlaybackControl.Muted && control !is PlaybackControl.Tracks) return null
        val selected = source?.takeIf { it.tools && it.enabled } ?: return null
        if (!mayMark(selected) || !eligible() || !rendered() || !parent.isPlaying) return null
        val before = parent.currentPosition
        val changed: () -> Boolean = when (control) {
            is PlaybackControl.Seek -> ({
                kotlin.math.abs(parent.currentPosition - control.positionMs) <= 250 &&
                    kotlin.math.abs(control.positionMs - before) > 250
            })
            PlaybackControl.SeekBack -> ({ parent.currentPosition < before - 250 })
            PlaybackControl.SeekForward -> ({ parent.currentPosition > before + 250 })
            is PlaybackControl.Volume, is PlaybackControl.Muted -> parent.volume.let { prior ->
                { parent.volume != prior }
            }
            is PlaybackControl.Tracks -> parent.trackSelectionParameters.let { prior ->
                { parent.trackSelectionParameters != prior }
            }
            else -> return null
        }
        return {
            if (mayMark(selected) && parent.playWhenReady && changed()) {
                // A forward seek does not establish familiarity with what
                // was skipped. A backward one may move our anchor earlier.
                val at = minOf(before, parent.currentPosition)
                if (at in 0 until parent.duration) saveMark(selected, at)
            }
        }
    }

    private fun mayMark(selected: StorySource) = !stopped && !sharing && !open && !unverified && !sourceChanged &&
        source === selected && connection.current() && admitted()

    private fun saveMark(selected: StorySource, at: Long) {
        pendingMark = at
        if (marker?.isActive == true) return
        marker = scope.launch {
            // Coalesce bursts of taps and send in order. No queue survives
            // the foreground visit, and an unavailable hint never stalls Play.
            while (pendingMark != null) {
                delay(400)
                val position = pendingMark ?: break
                pendingMark = null
                if (!mayMark(selected)) break
                try {
                    connection.markInput(selected, position)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) { /* Optional hint. */ }
            }
        }
    }

    private fun clearMark() {
        marker?.cancel()
        marker = null
        pendingMark = null
    }

    fun show() = park(exchange = false)

    private fun park(exchange: Boolean) {
        if (open || !eligible() || source == null || sourceChanged) return
        if (exchange) {
            if (!exchangeAvailable || shared() || unverified || source?.tools != true) return
        } else if (!available) return
        val room = if (shared()) pausedRoom() ?: return else null
        // Sample the actual final frame before pausing. This can finish a
        // trigger between polling ticks, but never fills in a seek gap.
        if (enabled && !unverified && mutation() == priorIntent && rendered() && parent.isPlaying) {
            intervals.observe(parent.currentPosition, clock(), parent.playbackParameters.speed)
        }
        intervals.interrupt()
        val resume = room == null && parent.playWhenReady
        if (resume) parent.pause()
        if (!eligible() || parent.playWhenReady) return
        pause = Pause(parent.currentPosition, mutation(), resume, room, exchange)
        if (exchange) {
            forgetMoment()
            return
        }
        // An open menu supersedes any cue at this clock, including
        // a lookup which completes as the user closes the menu.
        moment?.dismissed = true
        if (!enabled) invitationShown = true
        authoring = managing && draft.start != null
        refreshMoment()
    }

    /** One private replay of what was just on this screen. No opt-in, no
     * lookup in earlier episodes and no ability to append it to an edit. */
    fun exchange() {
        if (open || !exchangeAvailable) return
        val selected = source ?: return
        park(exchange = true)
        if (!exchanging) return
        retryExchange(selected)
    }

    fun retryExchange() {
        val selected = source ?: return
        if (exchanging && retryableExchange && !busy && reader == null && !unverified && !sourceChanged) retryExchange(selected)
    }

    private fun retryExchange(selected: StorySource) {
        retryableExchange = false
        val at = pause?.at ?: return
        if (rendered()) exchangeRun.sample(at, clock(), parent.playbackParameters.speed) else exchangeRun.clear()
        val from = exchangeRun.start(at)
        if (from == null) {
            message = "Play through a line without skipping, then try again."
            return
        }
        run { token ->
            val sound = selectedLanguage(C.TRACK_TYPE_AUDIO)
            val reply = connection.exchange(selected, from, token.at,
                selectedLanguage(C.TRACK_TYPE_TEXT) ?: sound, sound)
            if (!holds(token) || sourceChanged || unverified || source !== selected) return@run
            val reel = reply.reel
            if (reel == null) message = reply.emptyExchange()
            else {
                val replay = connection.open(reel)
                provisional = replay
                reader = replay
            }
        }
    }

    /** This is the ordinary seek action. It is never automatic on a miss. */
    fun rewindInstead() {
        val token = pause ?: return
        if (!token.exchange || busy || reader != null || !holds(token) || !canRewind) return
        dismiss(false)
        exchangeRun.clear()
        parent.seekTo((token.at - 10_000).coerceAtLeast(0))
        if (token.resume && admitted() && connection.current() && !shared()) parent.play()
    }

    fun changeQuery(text: String) {
        if (sharing || busy || !open || text.encodeToByteArray().size > STORY_QUERY_BYTES) return
        catchUp = false
        query = text
        more = null
        message = null
    }

    /** Local controls can reach this private decoder only while the same
     * parent is parked. Never forward an unhandled command to that parent. */
    fun owns(player: Player?) = open && parent === player

    fun attachDecoder(replay: StoryReader, player: Player) {
        if (reader !== replay || player === parent) return
        child = Child(replay, player)
    }

    /** Install the exchange decoder only once Media3 has actually selected
     * its text track. A headset Play during preparation cannot outrun CC. */
    fun startCaptioned(replay: StoryReader, player: Player): Boolean {
        if (!exchanging || reader !== replay || player === parent ||
            player.currentTracks.groups.none { it.type == C.TRACK_TYPE_TEXT && it.isSelected }) return false
        attachDecoder(replay, player)
        return mediaControl(PlaybackControl.SetPlaying(true))
    }

    fun detachDecoder(replay: StoryReader) {
        if (child?.replay === replay) child = null
    }

    fun externalInterruption(replay: StoryReader) {
        if (reader !== replay) return
        // Do not turn a headphone unplug or audio-focus loss into a
        // speaker restart when this dialog is dismissed.
        pause?.resume = false
        if (together != null) ended(replay, failed = true)
    }

    private fun localDecoder(): Child? {
        val token = pause ?: return null
        val active = child ?: return null
        return active.takeIf { reader === it.replay && it.replay.current() && !busy &&
            token.room == null && !sharing && !sourceChanged && !unverified && holds(token) }
    }

    fun seekScene(next: Boolean): Boolean {
        if (playback != null || exchanging) return false
        val active = localDecoder() ?: return false
        val player = active.player
        if (player.playbackState != Player.STATE_READY) return false
        val at = active.replay.reel.sceneTarget(player.currentPosition, player.duration, next) ?: return false
        player.seekTo(at)
        return true
    }

    fun mediaControl(control: PlaybackControl): Boolean {
        if (control !is PlaybackControl.SetPlaying) return false
        if (exchanging && child == null) {
            if (!control.playing) dismiss(false)
            return true
        }
        val player = localDecoder()?.player ?: return false
        if (control.playing) player.play() else player.pause()
        return true
    }

    fun mediaKey(event: KeyEvent): Boolean {
        if (!open) return false
        val pressed = event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0
        when (event.keyCode) {
            KeyEvent.KEYCODE_MEDIA_PLAY -> if (pressed) mediaControl(PlaybackControl.SetPlaying(true))
            KeyEvent.KEYCODE_MEDIA_PAUSE -> if (pressed) mediaControl(PlaybackControl.SetPlaying(false))
            KeyEvent.KEYCODE_HEADSETHOOK, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> if (pressed) {
                if (exchanging && child == null) dismiss(false)
                else localDecoder()?.player?.let { if (it.playWhenReady) it.pause() else it.play() }
            }
            KeyEvent.KEYCODE_MEDIA_PREVIOUS -> if (pressed) seekScene(false)
            KeyEvent.KEYCODE_MEDIA_NEXT -> if (pressed) seekScene(true)
            KeyEvent.KEYCODE_MEDIA_REWIND, KeyEvent.KEYCODE_MEDIA_FAST_FORWARD, KeyEvent.KEYCODE_MEDIA_STOP -> Unit
            else -> return false
        }
        return true
    }

    fun confirmErase() {
        if (canManage && enabled && !busy && open && !unverified) confirming = true
    }

    fun back() {
        when {
            sourceChanged -> dismiss(true)
            reader != null && playback != null && !busy -> {
                child?.takeIf { it.replay === reader }?.player?.let { player ->
                    if (player.playbackState == Player.STATE_READY) playback?.observe(player.currentPosition)
                    player.pause()
                }
                finishEdit(false)
            }
            busy || reader != null -> dismiss(true)
            confirming -> confirming = false
            confirmation != null && recapAfterConfirm -> {
                // A direct reminder has no parent panel.
                moment?.dismissed = true
                dismiss(true)
            }
            confirmation != null -> {
                confirmation = null
                recapAfterConfirm = false
            }
            phrases != null -> { phrases = null; message = null }
            deleting -> deleting = false
            review != null -> { review = null; message = null }
            cuts != null -> { cuts = null; message = null }
            authoring -> { authoring = false; message = null }
            sceneStarts != null -> { sceneStarts = null; message = null }
            selected != null -> { selected = null; message = null }
            edits != null -> { edits = null; message = null }
            else -> dismiss(true)
        }
    }

    /** Never restart another file or reverse an intervening remote action. */
    private fun dismiss(restore: Boolean) {
        val token = pause ?: return
        val resume = restore && token.resume && holds(token)
        pause = null
        // A details request may still be reading context. Keep its answer
        // for an explicit reopen, without resurfacing a suggestion on Back.
        moment?.dismissed = true
        catchUp = false
        provisional = null
        confirmation = null
        recapAfterConfirm = false
        if (!restore || resume || hiddenOnPause) forgetMoment()
        child?.player?.pause()
        child = null
        operation?.cancel()
        operation = null
        leaveShared()
        clearEdit()
        reader?.close()
        reader = null
        confirming = false
        busy = false
        message = null
        more = null
        query = ""
        phrases = null
        if (resume) parent.play()
    }

    private fun clearEdit() {
        maintenance?.cancel()
        maintenance = null
        priming?.cancel()
        priming = null
        primed?.close()
        primed = null
        returning?.cancel()
        returning = null
        playback = null
        edits = null
        selected = null
        sceneStarts = null
        review = null
        deleting = false
        authoring = false
        cuts = null
        document = null
    }

    /** Background, PiP or a lost screen never implies permission to resume. */
    fun interrupt() {
        clearMark()
        exchangeAvailable = false
        exchangeRun.clear()
        available = false
        checkingEntry = false
        sourcePin.entry = null
        clearExtra()
        intervals.interrupt()
        if (document == null) dismiss(false)
    }

    fun stop() {
        if (stopped) return
        stopped = true
        val selected = source
        // The screen can disappear just before the next 15-second report,
        // including on an automatic episode change. Keep only samples taken
        // while visible. A repeated in-flight span is an idempotent union.
        if (selected?.enabled == true && !unverified && !sourceChanged) {
            connection.finishReport(selected, (sending + intervals.take()).takeLast(32))
        }
        sending = emptyList()
        recent = null
        document = null
        draft = StoryDraft()
        interrupt()
        report?.cancel()
        intervals.clear()
        source = null
    }

    private fun run(during: StoryReader? = null, block: suspend (Pause) -> Unit) {
        val token = pause ?: return
        if (!holds(token) || busy || reader !== during || document != null) return
        busy = true
        catchUp = false
        message = null
        operation = scope.launch {
            try {
                block(token)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (problem: StoryDocumentProblem) {
                if (holds(token)) message = problem.notice
            } catch (_: Exception) {
                if (holds(token)) message = when {
                    token.exchange -> {
                        retryableExchange = true
                        "Couldn’t load the exchange. Try again or use rewind."
                    }
                    sharing -> "The shared replay is unavailable."
                    else -> "Story could not finish this request."
                }
            } finally {
                if (pause === token) {
                    busy = false
                    if (token.catchUpAfterConsent && enabled && !unverified) beginCatchUp(token)
                }
            }
        }
    }

    /** A lost PUT response has an uncertain outcome. Stop collecting until
     * a separate status read confirms consent and supplies a fresh revision. */
    fun settings(turnOn: Boolean?) {
        if (sourceChanged) return
        if (turnOn != null && !canManage) return
        if (turnOn == false && !confirming || turnOn == true && (enabled || unverified)) return
        run { token ->
            confirming = false
            unverified = true
            reportFailed = false
            clearExtra()
            recent = null
            draft = StoryDraft()
            clearMark()
            report?.cancel()
            sending = emptyList()
            intervals.clear()
            more = null
            query = ""
            phrases = null
            if (turnOn != null) connection.setEnabled(turnOn)
            if (!holds(token)) return@run
            val fresh = connection.source()
            if (holds(token) && (turnOn == null || fresh.enabled == turnOn)) {
                clearEdit()
                if (!sourcePin.accept(fresh, turnOn)) return@run
                source = fresh
                unverified = false
                nextFlush = clock() + 15_000
                if (turnOn == false) {
                    invitationShown = true
                    dismiss(true)
                    playerNotice("Story is off. Only your Story data was deleted.")
                } else if (!fresh.enabled && (!fresh.canManage || sharing)) dismiss(true)
            }
        }
    }

    fun browseThreads() {
        if (sharing || !enabled || unverified || confirming || edits != null || authoring || busy || !open) return
        val selected = source ?: return
        val context = moment?.takeIf { here(it) }?.context
        context?.browseReason?.let { message = it; return }
        context?.threads?.phrases?.takeIf { it.isNotEmpty() }?.let {
            phrases = it
            message = null
            return
        }
        run { token ->
            if (!settleReports { holds(token) }) return@run
            val suggestions = connection.threads(selected, token.at,
                selectedLanguage(C.TRACK_TYPE_TEXT), selectedLanguage(C.TRACK_TYPE_AUDIO), includeEarlier)
            if (holds(token) && !unverified) phrases = suggestions
        }
    }

    fun followPhrase(phrase: String) {
        if (busy || sharing || unverified || phrases?.contains(phrase) != true) return
        phrases = null
        changeQuery(phrase)
        preview(StoryMode.Thread)
    }

    fun preview(mode: StoryMode, next: Boolean = false) = requestPreview(mode, next)

    private fun requestPreview(mode: StoryMode, next: Boolean = false, approved: StoryPause? = null) {
        if (!enabled || unverified || confirming || next && mode != StoryMode.Thread) return
        if (busy || !open || sharing && !mode.shared) return
        val selected = source ?: return
        val context = moment?.takeIf { here(it) }?.context
        if (!next) context?.reason(mode, query)?.let { message = it; return }
        if (mode == StoryMode.MovieSoFar) {
            if (approved == null || approved !== moment || confirmation != StoryConfirmation.Movie ||
                !canManage || context?.canRecapMovie != true) return
            confirmation = null
            recapAfterConfirm = false
        }
        val earlier = includeEarlier && canManage && mode != StoryMode.MovieSoFar && mode != StoryMode.Recent
        if (mode == StoryMode.Callback) {
            context?.takeUnless { it.earlierUnavailable }?.suggestions?.let {
                phrases = it.phrases
                message = "Choose a clue to replay earlier mentions."
                return
            }
        }
        val offset = if (next) more ?: return else 0
        val words = query.takeIf { mode == StoryMode.Thread && it.isNotBlank() }?.let {
            if (it == context?.phrase) it else it.trim()
        }
        run { token ->
            // Include the last complete samples before pausing, without
            // racing a periodic report or filling in a seek gap.
            if (!settleReports { holds(token) }) return@run
            if (token.room != null) {
                val group = StoryTogether(connection, token.room, clock)
                together = group
                try {
                    val reel = group.load(selected, token.at, mode) {
                        holds(token) && !unverified && token.room.clock.nowUs() != null
                    }
                    if (!holds(token) || unverified) return@run
                    if (reel == null) message = "No earlier scenes could be replayed together."
                    else reader = connection.open(reel)
                } finally {
                    if (reader == null && together === group) leaveShared()
                }
                return@run
            }
            val reply = connection.preview(selected, token.at, mode, words, offset,
                selectedLanguage(C.TRACK_TYPE_TEXT), selectedLanguage(C.TRACK_TYPE_AUDIO), earlier)
            if (!holds(token) || unverified) return@run
            val reel = reply.reel
            more = reel?.next
            if (reel == null) {
                phrases = reply.callbackChoices(mode)
                message = if (phrases == null) reply.emptyMessage(mode)
                    else "No clear match. Choose a phrase to replay earlier mentions."
            } else {
                val replay = connection.open(reel)
                provisional = replay.takeIf { earlier || mode == StoryMode.MovieSoFar }
                if (provisional != null) recent = null
                reader = replay
            }
        }
    }

    private fun leaveShared() {
        together?.close()
        together = null
    }

    /** Only the isolated, initially parked decoder receives clock commands. */
    suspend fun synchronize(replay: StoryReader, decoder: Player) {
        val token = pause ?: return
        val group = together ?: return
        if (reader !== replay) return
        if (decoder === parent) {
            ended(replay, true)
            return
        }
        val failed = try {
            group.follow(decoder) {
                holds(token) && !unverified && reader === replay && replay.current() && together === group
            }
            false
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { true }
        if (decoder.playWhenReady) decoder.pause()
        if (reader === replay) ended(replay, failed)
    }

    private fun selectedLanguage(type: Int): String? {
        for (group in parent.currentTracks.groups) {
            if (group.type != type) continue
            for (index in 0 until group.length) {
                if (!group.isTrackSelected(index)) continue
                group.getTrackFormat(index).language.storyLanguage()?.let { return it }
            }
        }
        return null
    }

    fun listEdits() {
        if (!canManage || !enabled || unverified || confirming || edits != null) return
        run { token ->
            val library = connection.saved()
            if (holds(token)) edits = library
        }
    }

    /** Selection just presents the warning. It cannot open a media lease. */
    fun select(item: SavedStoryEdit) {
        if (managing && !busy && !authoring && review == null && selected == null &&
            edits?.any { it === item } == true
        ) {
            selected = item
            message = null
        }
    }

    fun composeEdit() {
        if (!managing || busy || edits == null || selected != null || review != null || document != null) return
        authoring = true
        message = null
    }

    fun markStart() {
        val token = pause ?: return
        if (!managing || !authoring || busy || !holds(token)) return
        if (token.at <= parent.duration - 500 && draft.mark(token.at)) dismiss(true)
        else message = "Choose a start at least half a second before the end."
    }

    fun continueVideo() {
        if (authoring && !busy) dismiss(true)
    }

    fun markEnd() {
        val token = pause ?: return
        if (!managing || !authoring || busy || !holds(token)) return
        message = if (draft.append(token.at)) null
            else "Choose an end at least half a second after the start."
    }

    fun undoMark() {
        if (!managing || !authoring || busy) return
        draft.undo()
        message = null
    }

    fun browseCuts() {
        if (!managing || !authoring || draft.start != null || cuts != null) return
        run { token ->
            val saved = connection.saved(all = true).filter { it.duration > 0 }
            if (holds(token) && managing) {
                if (saved.isEmpty()) message = "Save a full edit first to add its scenes here."
                else cuts = saved
            }
        }
    }

    fun appendCut(item: SavedStoryEdit) {
        val current = source ?: return
        if (!managing || !authoring || cuts?.any { it === item } != true) return
        run { token ->
            val cut = connection.scenes(item)
            if (!holds(token) || !managing) return@run
            addScenes(current, cut)
        }
    }

    /** A prepared decoder or a successful preview response is insufficient.
     * Only the private replay's first rendered, playing frame qualifies. */
    fun playedFrame(replay: StoryReader) {
        val token = pause ?: return
        if (!managing || token.room != null || together != null || playback != null || replay === provisional ||
            reader !== replay || !replay.current() || !holds(token) || recent?.id == replay.reel.id
        ) return
        val reel = replay.reel
        recent = Played(reel.id, reel.duration, reel.clips, clock())
    }

    fun appendReplay() {
        val current = source ?: return
        val ref = recent ?: return
        if (!canAppendReplay) return
        run { token ->
            val cut = try {
                connection.replayScenes(ref.id, ref.duration, ref.clips)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) { null }
            if (!holds(token) || !managing || source !== current) return@run
            if (cut == null || recent !== ref || !ref.fresh(clock())) {
                recent = null
                message = "That replay is unavailable. Your draft is unchanged."
            } else addScenes(current, cut)
        }
    }

    private fun addScenes(current: StorySource, cut: DraftBody) {
        if (!draft.appendCut(StoryBinding(current.file, current.revision), cut)) {
            message = "The file changed or the cut does not fit. Your draft is unchanged."
            return
        }
        cuts = null
        message = if (draft.scenes.none { it.source == 0 })
            "Add a scene from this video before saving." else "Scenes added to your draft."
    }

    fun saveDraft(callback: Boolean) {
        val current = source ?: return
        val name = draft.name.trim()
        if (!managing || !authoring || cuts != null || !validEditName(name)) return
        val instructions = draft.instructions(callback) ?: return
        run { token ->
            val result = connection.draft(current, instructions, draft.additional)
            if (holds(token) && managing) save(token, current, result, name)
        }
    }

    private suspend fun save(token: Pause, current: StorySource, checked: StoryReview, name: String) {
        try {
            connection.save(current, checked, name)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            throw StoryDocumentProblem("Save could not be confirmed. Check My story edits before trying again.")
        }
        if (!holds(token)) return
        if (authoring) draft = StoryDraft()
        clearEdit()
        message = "Saved to My story edits."
    }

    fun askDelete(item: SavedStoryEdit) {
        if (!managing || busy || selected !== item || sceneStarts != null || document != null) return
        deleting = true
        message = null
    }

    fun delete(item: SavedStoryEdit) {
        if (!managing || !deleting || selected !== item) return
        run { token ->
            deleting = false
            connection.remove(item)
            if (holds(token)) {
                edits = edits?.filterNot { it === item }
                selected = null
                message = "Story edit deleted."
            }
        }
    }

    fun requestImport() {
        val token = pause ?: return
        if (!holds(token) || !managing || busy || edits == null || selected != null ||
            authoring || review != null || document != null
        ) return
        message = null
        document = StoryDocument()
    }

    fun requestExport(item: SavedStoryEdit) {
        if (!managing || deleting || item !== selected || sceneStarts != null) return
        run { token ->
            val bytes = connection.export(item)
            if (holds(token) && managing) document = StoryDocument(bytes)
        }
    }

    fun documentGrantCurrent() = connection.current()

    /** Android can deliver an activity result before ON_RESUME. Do not
     * touch the provider or send instructions until ownership is verified. */
    fun documentResult(request: StoryDocument, access: (suspend () -> StoryManifest?)?) {
        val token = pause ?: return
        val current = source ?: return
        if (document !== request || request.returned) return
        request.returned = true
        returning = scope.launch {
            withTimeoutOrNull(4_000) {
                while (document === request && frozen(token) && connection.current() && !eligible()) delay(50)
            }
            if (document !== request) return@launch
            document = null
            if (!holds(token) || !managing) {
                dismiss(false)
                return@launch
            }
            if (access == null) return@launch
            run { owner ->
                val imported = access()
                if (!holds(owner) || !managing) return@run
                if (request.bytes == null) {
                    val checked = connection.inspect(current, requireNotNull(imported))
                    if (holds(owner) && managing) review = checked
                } else {
                    message = "Story instructions exported."
                }
            }
        }
    }

    fun compare() {
        val checked = review ?: return
        val current = source ?: return
        if (!managing || !checked.needsComparison) return
        run { token ->
            val revised = connection.compare(current, checked.manifest)
            if (holds(token) && managing) review = revised
        }
    }

    fun saveReview() {
        val checked = review ?: return
        val current = source ?: return
        val name = checked.name.trim()
        if (!managing || !checked.reviewed || !validEditName(name)) return
        run { token -> save(token, current, checked, name) }
    }

    /** Reading instructions never requests a window or changes the bookmark. */
    fun browseScenes(item: SavedStoryEdit) {
        if (!managing || deleting || item !== selected || item.duration == 0L || sceneStarts != null) return
        run { token ->
            val rows = connection.sceneStarts(item)
            if (holds(token) && managing && selected === item) sceneStarts = rows
        }
    }

    fun playScene(item: SavedStoryEdit, row: StorySceneStart) {
        if (sceneStarts?.any { it === row } != true) return
        startEdit(item, row.offset, exact = true)
    }

    fun playEdit(item: SavedStoryEdit, resume: Boolean) {
        if (sceneStarts != null || resume && !item.canResume) return
        startEdit(item, if (resume) item.position else 0L, exact = !resume)
    }

    /** Only an explicit action after the unseen-scenes warning starts an edit. */
    private fun startEdit(item: SavedStoryEdit, at: Long, exact: Boolean) {
        if (!managing || deleting || item !== selected || at !in 0 until item.duration) return
        run { token ->
            if (!settleReports { holds(token) }) return@run
            val captions = selectedLanguage(C.TRACK_TYPE_TEXT)
            val audio = selectedLanguage(C.TRACK_TYPE_AUDIO)
            val window = connection.window(item, item.revision, at, captions, audio)
            // A resume can need preroll. A scene boundary never does.
            if (exact) require(window.start == at)
            if (!holds(token)) return@run
            val stream = connection.open(window.reel)
            clearEdit()
            more = null
            query = ""
            playback = StoryEditPlayback(connection, item, window, captions, audio)
            reader = stream
        }
    }

    fun sampleEdit(replay: StoryReader, elapsed: Long, paused: Boolean) {
        val token = pause ?: return
        val edit = playback ?: return
        if (reader !== replay || busy || !holds(token) || !replay.current()) return
        edit.observe(elapsed)
        if (maintenance?.isActive == true || !edit.due(paused)) return
        maintenance = scope.launch {
            try {
                edit.maintain(paused)
                val next = edit.prepared
                if (next != null && primed == null && child?.replay === replay &&
                    playback === edit && holds(token)
                ) {
                    val warm = connection.open(next.reel)
                    primed = warm
                    priming = scope.launch(Dispatchers.IO) {
                        try { warm.prime() }
                        catch (cancelled: CancellationException) { throw cancelled }
                        catch (_: Exception) { warm.close() }
                    }
                }
            }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) {
                if (holds(token) && playback === edit) editFailed()
            }
        }
    }

    private fun editFailed() {
        clearEdit()
        reader?.close()
        reader = null
        message = "Could not verify the edit or save your place. Reopen My story edits to check."
    }

    /** Finish the acknowledged checkpoint before moving to a new window.
     * Returning early can cancel a prefetch but must never race a write. */
    private fun finishEdit(completed: Boolean) {
        val edit = playback ?: return
        val prior = reader ?: return
        val pending = maintenance
        if (!completed && edit.preparing) pending?.cancel()
        // Keep the last picture and decoder attached while the checkpoint
        // is acknowledged. Never reveal the ordinary player between cuts.
        run(prior) { token ->
            pending?.join()
            if (playback !== edit || !holds(token)) return@run
            try {
                val next = edit.finish(completed)
                if (next != null) priming?.join()
                if (!holds(token) || playback !== edit || reader !== prior) return@run
                if (next == null) dismiss(true) else {
                    val stream = primed ?: connection.open(next.reel)
                    require(stream.reel === next.reel && stream.current())
                    primed = null
                    priming = null
                    reader = stream
                    prior.close()
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { if (holds(token)) editFailed() }
        }
    }

    fun ended(replay: StoryReader, failed: Boolean) {
        if (reader !== replay) return
        if (failed && recent?.id == replay.reel.id) recent = null
        if (playback != null) {
            if (failed) editFailed() else finishEdit(true)
            return
        }
        replay.close()
        reader = null
        if (sharing) {
            leaveShared()
            if (failed && pause?.let(::holds) == true) message = "The shared replay ended."
            else dismiss(false)
            return
        }
        if (failed && exchanging) {
            retryableExchange = true
            message = "Couldn’t play the exchange with captions."
        } else if (failed) message = "This replay is no longer available."
        else if (more == null) dismiss(true)
    }
}
