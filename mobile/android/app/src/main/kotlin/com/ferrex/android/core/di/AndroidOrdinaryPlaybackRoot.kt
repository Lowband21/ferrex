package com.ferrex.android.core.di

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.auth.AuthenticatedDeviceIdentity
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.core.channels.ChannelController
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.companion.CompanionDelivery
import com.ferrex.android.core.diagnostics.DiagnosticLog
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.ordinary.*
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import com.ferrex.android.ui.player.PlaybackReturnSurface
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.asStateFlow
import okhttp3.OkHttpClient

internal data class OrdinaryRootAuthority(val device: AuthenticatedDeviceIdentity, val content: ChannelBinding,
    val http: OrdinaryHttpBinding, val endpoint: ReceiverEndpointIdentity) {
    constructor(device: AuthenticatedDeviceIdentity,content: ChannelBinding,publication: CompanionRootPublication,endpoint: ReceiverEndpointIdentity):
        this(device,content,OrdinaryHttpBinding.legacy(endpoint,publication.http),endpoint)
    val key get()=Triple(device.serverUrl,device.accountId,device.loginGeneration)
}

internal sealed interface OrdinaryLaunchResult {
    data object Started : OrdinaryLaunchResult
    data class Unavailable(val failure: OrdinaryHttpResult.Failure? = null, val admission: AdmissionFailure? = null,
        val targetFailure: PlaybackAdmissionFailure? = null) : OrdinaryLaunchResult {
        val message: String get() = when {
            admission != null -> admission.message
            targetFailure != null -> targetFailure.message
            failure?.delivery == CompanionDelivery.Uncertain ->
                "Playback could not be confirmed. Press Play to check the original request."
            failure?.code == "watch_state_initialization_required" ->
                "The server needs to finish watch history setup before playback. Try Play again after setup."
            failure?.status == 401 -> "Your session needs attention. Sign in again to play."
            failure?.status == 403 || failure?.status == 404 -> "This title is no longer available to play. Reopen it and try again."
            failure?.code == "ordinary_journal_unavailable" -> "Playback recovery could not be saved. Check device storage and try again."
            else -> "Playback could not start. Try Play again."
        }
        val queueMessage: String get() = when {
            admission != null || targetFailure != null || failure?.status in listOf(401,403,404) ||
                failure?.code in listOf("watch_state_initialization_required","ordinary_journal_unavailable") -> message
            failure?.delivery == CompanionDelivery.Uncertain ->
                "Playback could not be confirmed. Use the same queue action to check the original request, or return to the series."
            else -> "The episode could not start. Try the same queue action again, or return to the series."
        }
    }
}

/** Local admission is distinct from a server rejection; log only fixed reason codes. */
internal enum class AdmissionFailure(val message: String) {
    CallerChanged("The selected screen changed. Reopen the title and try Play again."),
    AuthorityChanged("Your session changed. Reopen the title and try Play again."),
    NativeChanged("Playback changed on this device. Try Play again to use the current player."),
    ChannelExitUnconfirmed("The channel has not finished closing. Check its status before playing another title."),
}

/** A retained UI visit alone cannot authorize replacing a newer received native installation. */
internal class OrdinaryLaunchOrigin(private val host: PlaybackSessionHost) {
    private val context = host.context
    private val launch = host.launchId
    private val generation = host.nativeGeneration
    private val localIntent = host.localMutationSequence
    /** What plays may have to load again meanwhile, as after an outage. It is still the same then. */
    private fun sameNative() = if (context != null) host.launchId == launch else host.nativeGeneration == generation
    fun current() = host.context == context && sameNative() && host.localMutationSequence == localIntent
}

/** Normal Details owns the explicit intent; Runtime alone owns issued loads and watch writes. */
internal class AndroidOrdinaryPlaybackRoot(
    private val host: PlaybackSessionHost,
    private val channels: ChannelController,
    private val scope: CoroutineScope,
    private val changes: Flow<*>,
    private val store: OrdinaryViewingStore,
    private val http: OkHttpClient,
    private val capture: () -> OrdinaryRootAuthority?,
    private val authorized: (PlaybackRouteContract) -> Boolean,
    private val nativeCurrent: (OrdinaryRootAuthority, ReceiverEndpointIdentity, PlaybackRouteContract) -> Boolean,
    private val prepare: suspend (OrdinaryRootAuthority, IssuedOrdinaryPlayback, Long?) -> ApiResult<PreparedPlayback>,
    private val progressCommitted: () -> Unit,
    private val prepareAuthorized: suspend (PlaybackRouteContract) -> PlaybackAdmission<Unit>,
    private val placeStore: PlaybackPlaceStore? = null,
    private val installEof: (OrdinaryPlaybackOwner, IssuedOrdinaryPlayback) -> Unit = { _, _ -> },
    private val queueEof: suspend (PlaybackRouteContract) -> Boolean = { false },
    /** Whether somebody waits for what follows this title, while the server cannot confirm its end. */
    private val queueWaits: (PlaybackRouteContract) -> Boolean = { false },
) {
    private data class Entry(val authority: OrdinaryRootAuthority, val owner: OrdinaryPlaybackOwner)
    private data class Pending(val entry: Entry, val route: PlaybackRouteContract, val id: WireUuid?, val issued: IssuedOrdinaryPlayback?)
    private data class Installed(val entry: Entry, val route: PlaybackRouteContract, val context: PlaybackContext)
    private val entries = linkedMapOf<WireUuid, Installed>()
    private val retainedEntries = linkedSetOf<Entry>()
    private var currentEntry: Entry? = null
    private var pending: Pending? = null
    private val historicalPending = mutableListOf<Pending>()
    private var request: Job? = null
    /** The same, once its first attempt found the server away. Whatever is asked for next comes first. */
    private var waiting: Job? = null
    private var callerRoute: PlaybackRouteContract? = null
    private var callerContext: PlaybackContext? = null
    private var callerSurface: PlaybackReturnSurface? = null
    private var savedPlace: PlaybackPlace? = null
    private var callerFrame: String? = null
    private var callerLibraryId: String? = null
    private var lastSavePosition = -1L
    private var lastSavePaused: Boolean? = null
    private var restoreInFlight = false
    private var restoreVisible = true
    private val placeLoaded = CompletableDeferred<Unit>().also { if (placeStore == null) it.complete(Unit) }
    private val startupGeneration = host.nativeGeneration
    private val writes = kotlinx.coroutines.channels.Channel<PlaybackPlace?>(kotlinx.coroutines.channels.Channel.CONFLATED)
    private val restoredMutable = kotlinx.coroutines.flow.MutableStateFlow<Pair<Long, PlaybackPlace>?>(null)
    val restored = restoredMutable.asStateFlow()
    private val restoringMutable = kotlinx.coroutines.flow.MutableStateFlow<PlaybackPlace?>(null)
    val restoringPlace = restoringMutable.asStateFlow()
    init {
        scope.launch {
            for (place in writes) try { withContext(Dispatchers.IO) { placeStore?.write(place) } }
            catch (error: Exception) { PlaybackDiagnosticLog.error("PlaybackRestore", "Could not save playback place", error) }
        }
        if (placeStore != null) scope.launch {
            val stored = withContext(Dispatchers.IO) { placeStore.read() }
            if (host.nativeGeneration == startupGeneration && host.activeRoute == null) savedPlace = stored
            placeLoaded.complete(Unit)
            restorePlace()
        }
    }

    fun retainPlace(route: PlaybackRouteContract?, positionMs: Long, paused: Boolean, reason: PlaybackEndReason?) {
        if (route == null) {
            if (reason in setOf(PlaybackEndReason.ServiceDestroyed, PlaybackEndReason.PausedResourceRelease)) return
            savedPlace = null; restoredMutable.value = null; writes.trySend(null)
            lastSavePosition = -1; lastSavePaused = null
            return
        }
        val previous = savedPlace?.takeIf { stored -> stored.playbackRoute()?.let {
            it.targetMediaId == route.targetMediaId && it.logicalMediaId == route.logicalMediaId && it.mediaType == route.mediaType
        } == true }
        // A late pause/background callback cannot relabel the old player's place as a newly
        // signed-in account. Prefer the installed viewing's original identity, then its slot.
        val original = nativeAuthorityFor(route)?.device
        val current = if (original == null && previous == null) capture()?.device else null
        val server = original?.serverUrl ?: previous?.serverUrl ?: current?.serverUrl ?: return
        val account = original?.accountId ?: previous?.accountId ?: current?.accountId ?: return
        val login = original?.loginGeneration ?: previous?.loginGeneration ?: current?.loginGeneration ?: return
        val display = host.notificationDisplay()
        val duration = host.player?.duration?.takeIf { it > 0 }
        val sameLogin = previous?.takeIf { it.serverUrl == server && it.accountId == account && it.loginGeneration == login }
        val place = PlaybackPlace(serverUrl = server, accountId = account, route = PlaybackRoutePersistence.encode(route),
            positionMs = positionMs.coerceAtLeast(0), paused = paused, caller = callerSurface?.name,
            callerFrame = callerFrame ?: route.sourceDetailRoute, loginGeneration = login,
            callerLibraryId = callerLibraryId, title = display?.title?.take(256) ?: sameLogin?.title,
            subtitle = display?.subtitle?.take(256) ?: sameLogin?.subtitle, durationMs = duration ?: sameLogin?.durationMs)
        savedPlace = place
        if (lastSavePaused != paused || paused && positionMs != lastSavePosition ||
            kotlin.math.abs(positionMs - lastSavePosition) >= 10_000 || sameLogin?.title != place.title ||
            sameLogin?.subtitle != place.subtitle || sameLogin?.durationMs != place.durationMs) {
            lastSavePaused = paused; lastSavePosition = positionMs; writes.trySend(place)
        }
    }

    fun visibilityChanged(visible: Boolean) {
        restoreVisible = visible
        if (visible) restorePlace() else backgroundCheckpoint()
    }
    fun backgroundCheckpoint() {
        host.checkpointBackground()
        savedPlace?.let { writes.trySend(it) }
    }

    /** A browser probes this slot without preparing a stream or starting playback. */
    suspend fun recentForSystem(identity: () -> Triple<String, String, String>?): PlaybackPlace? = withTimeoutOrNull(2_000) {
        placeLoaded.await()
        if (savedPlace == null) return@withTimeoutOrNull null
        if (identity() == null) changes.first { identity() != null || savedPlace == null }
        val place = savedPlace ?: return@withTimeoutOrNull null
        val key = Triple(com.ferrex.android.core.api.ServerConfig.identity(place.serverUrl), place.accountId, place.loginGeneration)
        val authority = capture()
        place.takeIf {
            key == identity() && (authority == null || validPlace(it, authority) != null)
        }
    }

    suspend fun resumeForSystem(current: () -> Boolean): Boolean = withTimeoutOrNull(15_000) {
        placeLoaded.await()
        if (!current() || savedPlace == null) return@withTimeoutOrNull false
        if (capture() == null) changes.first { !current() || capture() != null || savedPlace == null }
        val place = savedPlace ?: return@withTimeoutOrNull false
        val authority = capture() ?: return@withTimeoutOrNull false
        val completed = CompletableDeferred<Boolean>()
        var accepting = true
        try {
            restore(place, authority, startPaused = false, current = { accepting && current() }, complete = { completed.complete(it) }) &&
                completed.await()
        } finally { accepting = false }
    } == true

    /** Cold UI rehydration and system Play share the same ordinary Begin/admission path. */
    fun restorePlace() {
        if (!restoreVisible || !placeLoaded.isCompleted) return
        val place = savedPlace ?: return
        val authority = capture() ?: return // A transient access lapse waits; it never deletes the place.
        restore(place, authority, startPaused = true)
    }

    private fun validPlace(place: PlaybackPlace, authority: OrdinaryRootAuthority): PlaybackRouteContract? {
        if (place.serverUrl != authority.device.serverUrl || place.accountId != authority.device.accountId ||
            place.loginGeneration != authority.device.loginGeneration) return null
        val route = place.playbackRoute() ?: return null
        val library = ordinaryPlaybackTarget(route)?.libraryId ?: return null
        return route.takeIf { library in authority.content.route.permittedLibraries }
    }

    private fun restore(
        place: PlaybackPlace, authority: OrdinaryRootAuthority, startPaused: Boolean,
        current: () -> Boolean = { true }, complete: (Boolean) -> Unit = {},
    ): Boolean {
        if (!current() || restoreInFlight || request?.isActive == true ||
            host.remoteControlSelected || host.activeRoute != null && !host.hasRetainedPlace) return false
        val route = validPlace(place, authority)
        if (route == null) {
            savedPlace = null
            writes.trySend(null)
            return false
        }
        restoreInFlight = true
        restoringMutable.value = place
        val generation = host.nativeGeneration
        val admitted = request(route, caller = place.caller?.let { runCatching { PlaybackReturnSurface.valueOf(it) }.getOrNull() },
            startPaused = startPaused, frame = place.callerFrame, callerLibraryId = place.callerLibraryId,
            callerCurrent = {
                current() && capture()?.key == authority.key &&
                    (host.nativeGeneration == generation || restoreInFlight && host.activeRoute == route)
            }, completeWhenStale = true, patient = false) { result ->
            val started = result == OrdinaryLaunchResult.Started
            if (started) {
                restoredMutable.value = host.launchId to place
                PlaybackDiagnosticLog.info("PlaybackRestore", "Player restored paused=$startPaused positionMs=${place.positionMs}")
            }
            complete(started)
        }
        if (!admitted) {
            restoreInFlight = false
            restoringMutable.value = null
        } else request?.invokeOnCompletion {
            restoreInFlight = false
            restoringMutable.value = null
        }
        return admitted
    }

    fun placeIdentity(): Triple<String, String, String>? = savedPlace?.let { Triple(it.serverUrl, it.accountId, it.loginGeneration) }
    fun queueCallerFrame(): String? = callerFrame
    fun queueCallerLibraryId(): String? = callerLibraryId
    fun returnSurface(route: PlaybackRouteContract?): PlaybackReturnSurface? =
        callerSurface.takeIf { route != null && route == callerRoute && host.context == callerContext }

    private fun entry(authority: OrdinaryRootAuthority): Entry {
        currentEntry?.takeIf { it.authority.key == authority.key }?.let { return it }
        val transport = OrdinaryViewingHttpTransport(authority.endpoint, authority.http, http)
        return Entry(authority, OrdinaryPlaybackOwner(host, authority.endpoint, transport, store, scope, changes,
            authorized, { endpoint, route -> nativeCurrent(authority, endpoint, route) },
            { issued, position -> prepareOwned(authority, issued, position) },
            invalidated = {}, progressCommitted = progressCommitted)).also { entry ->
                entry.owner.onQueueEofCommitted = queueEof
                entry.owner.onQueueEofUnanswered = queueWaits
                entry.owner.onQueueEofFailed = { route -> if (host.activeRoute == route)
                    host.queueProblem("Playback progress could not be confirmed. Try Next or return to the series.") }
                entry.owner.requestReplay = { route, current, complete ->
                    request(route, caller = returnSurface(host.activeRoute), frame = callerFrame, callerLibraryId = callerLibraryId, callerCurrent = current) { result ->
                        complete((result as? OrdinaryLaunchResult.Unavailable)?.message)
                    }
                }
                currentEntry = entry; retainedEntries += entry
            }
    }

    private suspend fun prepareOwned(authority: OrdinaryRootAuthority, issued: IssuedOrdinaryPlayback, position: Long?): ApiResult<PreparedPlayback> {
        val owner = issued.owner as? OrdinaryPlaybackOwner
            ?: return ApiResult.HttpError(409, "Original ordinary owner unavailable")
        // Native context and original journal are installed before stream IO; bind EOF before any player prepare/END.
        installEof(owner, issued)
        return prepare(authority, issued, position)
    }

    /** Keep installed owner identity across reporter IO; readiness belongs to hasInstalledContext. */
    fun receiverOwner(endpoint: ReceiverEndpointIdentity, successor: Boolean): OrdinaryPlaybackOwner? {
        val authority = capture()?.takeIf { it.endpoint == endpoint } ?: return null
        val source = (host.context as? com.ferrex.android.core.playback.receiver.ServiceIssuedPlaybackContext)?.issued
            as? com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary
        if (!successor && source != null) {
            val route = host.activeRoute ?: return null
            return entries.values.firstOrNull { installed ->
                val candidate = installed.entry
                val record = candidate.owner.state.value
                installed.context == host.context && installed.route == route &&
                record?.binding == source.binding && record.phase in setOf(OrdinaryJournalPhase.Issued, OrdinaryJournalPhase.Installed) &&
                    nativeCurrent(candidate.authority, endpoint, route)
            }?.entry?.owner
        }
        return entry(authority).owner
    }

    /** An actual installed receiver load joins the same reporter-rebind/explicit-retry registry. */
    fun retainReceiverInstallation(owner: OrdinaryPlaybackOwner) {
        val context = (host.context as? com.ferrex.android.core.playback.receiver.ServiceIssuedPlaybackContext)?.issued
            as? com.ferrex.android.core.companion.wire.PlaybackContext.Ordinary ?: return
        val route = host.activeRoute ?: return
        val record = owner.state.value ?: return
        val original = retainedEntries.firstOrNull { it.owner === owner } ?: return
        if (record.phase == OrdinaryJournalPhase.Installed && record.binding == context.binding &&
            nativeCurrent(original.authority, original.authority.endpoint, route)) entries[record.operationId] = Installed(original, route, requireNotNull(host.context))
    }

    fun ownsNativeReceiver(original: ReceiverEndpointIdentity): Boolean = entries.values.any {
        it.context == host.context && it.route == host.activeRoute && nativeCurrent(it.entry.authority, original, it.route)
    }
    fun nativeAuthorityFor(route: PlaybackRouteContract): OrdinaryRootAuthority? = entries.values.firstOrNull {
        it.context == host.context && it.route == host.activeRoute && it.route.targetMediaId == route.targetMediaId &&
            it.route.logicalMediaId == route.logicalMediaId && it.route.mediaType == route.mediaType
    }?.entry?.authority

    /** Explicit family/owner verification rebinds only reporters and stream preparation, never Begin. */
    fun publicationChanged() {
        val replacement = capture() ?: return
        val transport = OrdinaryViewingHttpTransport(replacement.endpoint, replacement.http, http)
        entries.forEach { (id, original) ->
            if (nativeCurrent(original.entry.authority, replacement.endpoint, original.route)) {
                original.entry.owner.rebindReporter(id, transport) { issued, position -> prepareOwned(replacement, issued, position) }
            }
        }
    }

    /** Party transport never supplies viewing authority. Keep the same journal,
     * confirmed pauses, terminal receipts and recovery as a local Play. */
    suspend fun awaitAdmission() {
        waiting?.cancel()
        request?.join()
    }

    fun requestParty(route: PlaybackRouteContract, current: () -> Boolean, complete: (String?) -> Unit): Boolean =
        request(route, startPaused = true, callerCurrent = current, completeWhenStale = true,
            origin = PlaybackInputOrigin.Receiver) { result ->
            complete((result as? OrdinaryLaunchResult.Unavailable)?.message)
        }

    /** Shared ordinary queue admission for local and followed continuous series. */
    fun requestQueue(route: PlaybackRouteContract, current: () -> Boolean,
        continuation: com.ferrex.android.core.remote.RemoteSeriesContinuation? = null,
        installed: (PlaybackRouteContract) -> Unit = {}, complete: (String?) -> Unit): Boolean =
        request(route, caller = returnSurface(host.activeRoute), frame = callerFrame, callerLibraryId = callerLibraryId,
            callerCurrent = { current() && continuation?.current?.invoke() != false }, completeWhenStale = true,
            origin = if (continuation != null) PlaybackInputOrigin.Receiver else PlaybackInputOrigin.Local,
            installed = { next -> continuation?.installed?.invoke(next); installed(next) }) {
            complete((it as? OrdinaryLaunchResult.Unavailable)?.queueMessage)
        }

    /** Goes on from the pause after a title. Its player is gone, but it was started from the same screen. */
    fun requestAfterCut(route: PlaybackRouteContract, current: () -> Boolean, installed: (PlaybackRouteContract) -> Unit = {},
        complete: (String?) -> Unit): Boolean =
        request(route, caller = callerSurface, frame = callerFrame, callerLibraryId = callerLibraryId, callerCurrent = current,
            completeWhenStale = true, installed = installed) { complete((it as? OrdinaryLaunchResult.Unavailable)?.message) }

    /**
     * Repeats the same start while the server is away, as long as somebody wants it. A server that restarts answers again
     * within a minute or so.
     */
    private suspend fun persist(owner: OrdinaryPlaybackOwner, first: OrdinaryStartResult, wanted: () -> Boolean): OrdinaryStartResult {
        var result = first
        var pause = 1_000L
        val job = currentCoroutineContext()[Job]
        waiting = job
        try {
            while (wanted() && (result as? OrdinaryStartResult.Refused)?.failure?.absent == true) {
                val id = owner.undecided?.first ?: break
                host.awaitServer(true)
                delay(pause)
                if (!wanted()) break
                result = owner.retryBegin(id)
                // An attempt on its way outlasts the wait for it. What came of it is no longer this one's.
                currentCoroutineContext().ensureActive()
                pause = (pause * 2).coerceAtMost(START_PAUSE_MS)
            }
        } finally {
            if (waiting === job) waiting = null
            host.awaitServer(false)
        }
        return result
    }

    /**
     * The server hears of a channel's end before another title begins. One that restarts hears of it as soon as it is back.
     * Until then whatever is asked for next comes first, as with any start that waits. Returns whether it came to that.
     */
    private suspend fun awaitExit(outgoing: ChannelExecutionContext, wanted: () -> Boolean): Boolean {
        suspend fun answer(withinMs: Long) = withTimeoutOrNull(withinMs) {
            channels.state.first {
                it.mode?.active_channel_id == null || it.failure?.isAbsence == false || it.binding != outgoing.channel.binding
            }
        } != null
        if (answer(EXIT_ANSWER_MS)) return false
        val job = currentCoroutineContext()[Job]
        waiting = job
        host.awaitServer(true)
        try {
            while (wanted()) if (answer(LOOK_MS)) break
        } finally {
            if (waiting === job) waiting = null
            host.awaitServer(false)
        }
        return true
    }

    /**
     * Whoever left the app while their title waited finds it once they are back, and nobody hears it before. Returns whether
     * somebody is there.
     */
    private suspend fun awaitViewer(wanted: () -> Boolean): Boolean {
        val job = currentCoroutineContext()[Job]
        waiting = job
        try {
            while (!host.uiVisible && wanted()) delay(LOOK_MS)
        } finally { if (waiting === job) waiting = null }
        return host.uiVisible
    }

    /** Return means local admission. A stale caller cannot install the later Begin acknowledgement. */
    fun request(route: PlaybackRouteContract, caller: PlaybackReturnSurface? = null,
                startPaused: Boolean = false, frame: String? = null, callerLibraryId: String? = null,
                callerCurrent: () -> Boolean, completeWhenStale: Boolean = false,
                origin: PlaybackInputOrigin = PlaybackInputOrigin.Local, installed: (PlaybackRouteContract) -> Unit = {},
                /** Waits for a server that is away. */
                patient: Boolean = true,
                /** Somebody pressed Play on a page. What goes on by itself does so without a screen as well. */
                onPage: Boolean = false,
                complete: (OrdinaryLaunchResult) -> Unit): Boolean {

        check(android.os.Looper.myLooper() == android.os.Looper.getMainLooper())
        if (request?.isActive == true && waiting == null || !callerCurrent() ||
            route.mediaType !in setOf(com.ferrex.android.core.browse.BrowseMediaType.Movie, com.ferrex.android.core.browse.BrowseMediaType.Episode) ||
            runCatching { WireUuid(route.logicalMediaId); WireUuid(route.targetMediaId) }.isFailure) return false
        waiting?.cancel(); waiting = null
        if (origin == PlaybackInputOrigin.Local) host.onOrdinarySourceSelection()
        val authority = capture() ?: return false
        val original = pending?.takeIf {
            if (it.entry.authority.device.loginGeneration != authority.device.loginGeneration ||
                !it.entry.authority.endpoint.sameNativePlaybackOwner(authority.endpoint)) {
                historicalPending += it; pending = null; false
            } else if (it.route != route) {
                // What nobody decided or showed keeps no other title from playing.
                if (it.issued == null && it.id != null) it.entry.owner.abandonBegin(it.id)
                historicalPending += it; pending = null; false
            } else true
        }
        var originating = OrdinaryLaunchOrigin(host)
        val hushes = host.hushes
        // Nobody waits longer than this. The clock goes on while the device sleeps, and the pauses in here do not.
        val until = host.clock() + START_WAIT_MS
        var waited = false
        var delivered = false
        fun deliver(result: OrdinaryLaunchResult) {
            if (!delivered) {
                delivered = true
                if (completeWhenStale || callerCurrent() || result is OrdinaryLaunchResult.Started) complete(result)
            }
        }
        request = scope.launch {
            try {
            fun refuse(reason: AdmissionFailure) {
                DiagnosticLog.warn("OrdinaryPlayback", "Local admission refused: reason=${reason.name}",
                    source = DiagnosticLog.Source.Playback)
                android.util.Log.w("FerrexPlayback", "local_admission_refused reason=${reason.name}")
                deliver(OrdinaryLaunchResult.Unavailable(admission = reason))
            }
            fun currentAdmission(): AdmissionFailure? = when {
                !callerCurrent() || host.clock() > until -> AdmissionFailure.CallerChanged
                !authority.http.current() -> AdmissionFailure.AuthorityChanged
                !originating.current() -> AdmissionFailure.NativeChanged
                else -> null
            }
            currentAdmission()?.let { refuse(it); return@launch }
            fun refuseTarget(failure: PlaybackAdmissionFailure) {
                playbackAdmissionRefused("local_target", failure.code)
                deliver(OrdinaryLaunchResult.Unavailable(targetFailure = failure))
            }
            if (!authorized(route)) {
                val target = prepareAuthorized(route)
                currentAdmission()?.let { refuse(it); return@launch }
                if (target is PlaybackAdmission.Refused) { refuseTarget(target.failure); return@launch }
            }
            if (!authorized(route)) { refuseTarget(PlaybackAdmissionFailure.TargetChanged); return@launch }
            currentAdmission()?.let { refuse(it); return@launch }
            val outgoing = host.context as? ChannelExecutionContext
            if (outgoing != null) {
                // Keep the channel's own terminal observation. An authorized
                // receiver replacement must not look like a local cancellation.
                host.finish(priorityStop = origin == PlaybackInputOrigin.Receiver)
                // Only this intentional finish may replace the baseline, immediately before awaiting its Exit.
                originating = OrdinaryLaunchOrigin(host)
                waited = awaitExit(outgoing) { currentAdmission() == null }
                if (channels.state.value.mode?.active_channel_id != null || !originating.current()) {
                    refuse(if (!originating.current()) AdmissionFailure.NativeChanged else AdmissionFailure.ChannelExitUnconfirmed)
                    return@launch
                }
            }
            currentAdmission()?.let { refuse(it); return@launch }
            if (!authorized(route)) {
                refuseTarget(PlaybackAdmissionFailure.TargetChanged)
                return@launch
            }
            val owner = original?.entry ?: entry(authority)
            fun unfinished() = owner.owner.undecided?.let { (id, title) -> Pending(owner, title, id, null) }
            var result = when {
                original?.issued != null -> OrdinaryStartResult.Issued(original.issued)
                original?.id != null -> owner.owner.retryBegin(original.id)
                else -> owner.owner.begin(route)
            }
            if (patient && (result as? OrdinaryStartResult.Refused)?.failure?.absent == true) {
                // Whoever gives up waiting leaves this behind.
                waited = true
                pending = unfinished()
                result = persist(owner.owner, result) { currentAdmission() == null && authorized(route) }
            }
            when (result) {
                is OrdinaryStartResult.Refused -> {
                    pending = unfinished()
                    val failure = result.failure
                    val code = failure.code?.takeIf { it.length <= 96 && it.matches(Regex("[a-z0-9_]+")) }
                    DiagnosticLog.warn("OrdinaryPlayback", "Begin refused: delivery=${failure.delivery} status=${failure.status} code=${code ?: "unknown"}",
                        source = DiagnosticLog.Source.Playback)
                    deliver(OrdinaryLaunchResult.Unavailable(failure))
                }
                is OrdinaryStartResult.Issued -> {
                    val issued = result.playback
                    pending = Pending(owner, route, issued.operationId, issued)
                    val seen = !onPage || !waited || awaitViewer { currentAdmission() == null && authorized(route) }
                    val late = waited && host.clock() > until
                    if (completeWhenStale && (!callerCurrent() || !originating.current() || late)) {
                        // This positively acknowledged viewing never installed a native player.
                        // Retain its factual receipt without reserving a later source selection.
                        pending?.let { historicalPending += it }
                        pending = null
                        return@launch
                    }
                    if (!callerCurrent() || !authorized(route)) return@launch

                    if (!originating.current() || !seen || late) {
                        // Keep this original issuance for a deliberate current Play; never close an unknown/observed viewing here.
                        deliver(OrdinaryLaunchResult.Unavailable())
                        return@launch
                    }
                    // Nobody wants to hear it from the speaker once their headphones are gone.
                    val quiet = startPaused || host.hushes != hushes
                    val launched = owner.owner.launch(issued, quiet, caller, origin, installed)
                    if (launched) {
                        pending = null; entries[issued.operationId] = Installed(owner, route, issued.context)
                        callerRoute = route; callerContext = issued.context; callerSurface = caller; callerFrame = frame ?: route.sourceDetailRoute
                        this@AndroidOrdinaryPlaybackRoot.callerLibraryId = callerLibraryId
                        retainPlace(route, route.initialStartPositionMs, quiet, null)
                    }
                    deliver(if (launched) OrdinaryLaunchResult.Started else OrdinaryLaunchResult.Unavailable())
                }
            }
            } finally {
                if (completeWhenStale && !delivered) deliver(OrdinaryLaunchResult.Unavailable(admission = AdmissionFailure.CallerChanged))
            }
        }.also { job ->
            job.invokeOnCompletion {
                if (completeWhenStale && !delivered) deliver(OrdinaryLaunchResult.Unavailable(admission = AdmissionFailure.CallerChanged))
            }
        }
        return true
    }

    suspend fun retryObservation(operationId: WireUuid): ApiResult<Unit> =
        entries[operationId]?.entry?.owner?.retryObservation(operationId) ?: ApiResult.HttpError(409, "Viewing observation is factual only")

    private companion object {
        /** As long as a server may take to restart. */
        const val START_WAIT_MS = 120_000L
        const val START_PAUSE_MS = 5_000L
        /** A server that is there takes a channel's end in less than this. */
        const val EXIT_ANSWER_MS = 3_000L
        /** How soon a wait ends that nobody wants any more. */
        const val LOOK_MS = 1_000L
    }
}
