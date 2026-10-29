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
    }
}

/** Local admission is distinct from a server rejection; log only fixed reason codes. */
internal enum class AdmissionFailure(val message: String) {
    DestinationChanged("The playback destination changed. Select this device and try Play again."),
    CallerChanged("The selected screen changed. Reopen the title and try Play again."),
    AuthorityChanged("Your session changed. Reopen the title and try Play again."),
    NativeChanged("Playback changed on this device. Try Play again to use the current player."),
    ChannelExitUnconfirmed("The channel has not finished closing. Check its status before playing another title."),
}

/** A retained UI visit alone cannot authorize replacing a newer received native installation. */
internal class OrdinaryLaunchOrigin(private val host: PlaybackSessionHost) {
    private val context = host.context
    private val generation = host.nativeGeneration
    private val localIntent = host.localMutationSequence
    fun current() = host.context == context && host.nativeGeneration == generation && host.localMutationSequence == localIntent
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
    private val localSelected: () -> Boolean,
    private val leaseRemaining: () -> Long,
    private val progressCommitted: () -> Unit,
    private val prepareAuthorized: suspend (PlaybackRouteContract) -> PlaybackAdmission<Unit>,
    private val installEof: (OrdinaryPlaybackOwner, IssuedOrdinaryPlayback) -> Unit = { _, _ -> },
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
    private var callerRoute: PlaybackRouteContract? = null
    private var callerContext: PlaybackContext? = null
    private var callerSurface: PlaybackReturnSurface? = null
    fun returnSurface(route: PlaybackRouteContract?): PlaybackReturnSurface? =
        callerSurface.takeIf { route != null && route == callerRoute && host.context == callerContext }

    private fun entry(authority: OrdinaryRootAuthority): Entry {
        currentEntry?.takeIf { it.authority.key == authority.key }?.let { return it }
        val transport = OrdinaryViewingHttpTransport(authority.endpoint, authority.http, http)
        return Entry(authority, OrdinaryPlaybackOwner(host, authority.endpoint, transport, store, scope, changes,
            authorized, { endpoint, route -> nativeCurrent(authority, endpoint, route) },
            { issued, position -> prepareOwned(authority, issued, position) }, leaseRemaining,
            invalidated = {}, progressCommitted = progressCommitted)).also { entry ->
                entry.owner.requestReplay = { route, current, complete ->
                    request(route, caller = returnSurface(host.activeRoute), callerCurrent = current) { result ->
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

    /** Return means local admission. A stale caller cannot install the later Begin acknowledgement. */
    fun request(route: PlaybackRouteContract, caller: PlaybackReturnSurface? = null,
                callerCurrent: () -> Boolean, complete: (OrdinaryLaunchResult) -> Unit): Boolean {
        check(android.os.Looper.myLooper() == android.os.Looper.getMainLooper())
        if (request?.isActive == true || !localSelected() || !callerCurrent() ||
            route.mediaType !in setOf(com.ferrex.android.core.browse.BrowseMediaType.Movie, com.ferrex.android.core.browse.BrowseMediaType.Episode) ||
            runCatching { WireUuid(route.logicalMediaId); WireUuid(route.targetMediaId) }.isFailure) return false
        host.onOrdinarySourceSelection()
        val authority = capture() ?: return false
        val original = pending?.takeIf {
            if (it.entry.authority.device.loginGeneration != authority.device.loginGeneration ||
                !it.entry.authority.endpoint.sameNativePlaybackOwner(authority.endpoint)) {
                historicalPending += it; pending = null; false
            } else true
        }
        if (original != null && original.route != route) return false
        var originating = OrdinaryLaunchOrigin(host)
        request = scope.launch {
            fun refuse(reason: AdmissionFailure) {
                DiagnosticLog.warn("OrdinaryPlayback", "Local admission refused: reason=${reason.name}",
                    source = DiagnosticLog.Source.Playback)
                android.util.Log.w("FerrexPlayback", "local_admission_refused reason=${reason.name}")
                if (callerCurrent()) complete(OrdinaryLaunchResult.Unavailable(admission = reason))
            }
            fun currentAdmission(): AdmissionFailure? = when {
                !localSelected() -> AdmissionFailure.DestinationChanged
                !callerCurrent() -> AdmissionFailure.CallerChanged
                !authority.http.current() -> AdmissionFailure.AuthorityChanged
                !originating.current() -> AdmissionFailure.NativeChanged
                else -> null
            }
            currentAdmission()?.let { refuse(it); return@launch }
            fun refuseTarget(failure: PlaybackAdmissionFailure) {
                playbackAdmissionRefused("local_target", failure.code)
                if (callerCurrent()) complete(OrdinaryLaunchResult.Unavailable(targetFailure = failure))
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
                host.finish() // The existing Channel owner captures the actual terminal observation.
                // Only this intentional finish may replace the baseline, immediately before awaiting its Exit.
                originating = OrdinaryLaunchOrigin(host)
                channels.state.first { it.mode?.active_channel_id == null || it.failure != null || it.binding != outgoing.channel.binding }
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
            val previous = owner.owner.state.value
            val result = when {
                original?.issued != null -> OrdinaryStartResult.Issued(original.issued)
                original?.id != null -> owner.owner.retryBegin(original.id)
                else -> owner.owner.begin(route)
            }
            when (result) {
                is OrdinaryStartResult.Refused -> {
                    val record = owner.owner.state.value
                    pending = if (original != null) {
                        original.takeUnless { record?.operationId == original.id &&
                            record?.phase in setOf(OrdinaryJournalPhase.Rejected, OrdinaryJournalPhase.Closed) }
                    } else record?.takeIf { it.scope == owner.authority.endpoint && it.operationId != previous?.operationId &&
                        it.phase in setOf(OrdinaryJournalPhase.Prepared, OrdinaryJournalPhase.DispatchIntent, OrdinaryJournalPhase.Uncertain) }
                        ?.let { Pending(owner, route, it.operationId, null) }
                    val failure = result.failure
                    val code = failure.code?.takeIf { it.length <= 96 && it.matches(Regex("[a-z0-9_]+")) }
                    DiagnosticLog.warn("OrdinaryPlayback", "Begin refused: delivery=${failure.delivery} status=${failure.status} code=${code ?: "unknown"}",
                        source = DiagnosticLog.Source.Playback)
                    if (callerCurrent()) complete(OrdinaryLaunchResult.Unavailable(failure))
                }
                is OrdinaryStartResult.Issued -> {
                    val issued = result.playback
                    pending = Pending(owner, route, issued.operationId, issued)
                    if (!localSelected() || !callerCurrent() || !authorized(route)) return@launch
                    if (!originating.current()) {
                        // Keep this original issuance for a deliberate current Play; never close an unknown/observed viewing here.
                        if (callerCurrent()) complete(OrdinaryLaunchResult.Unavailable())
                        return@launch
                    }
                    val launched = owner.owner.launch(issued)
                    if (launched) {
                        pending = null; entries[issued.operationId] = Installed(owner, route, issued.context)
                        callerRoute = route; callerContext = issued.context; callerSurface = caller
                    }
                    if (callerCurrent()) complete(if (launched) OrdinaryLaunchResult.Started else OrdinaryLaunchResult.Unavailable())
                }
            }
        }
        return true
    }

    suspend fun retryObservation(operationId: WireUuid): ApiResult<Unit> =
        entries[operationId]?.entry?.owner?.retryObservation(operationId) ?: ApiResult.HttpError(409, "Viewing observation is factual only")
}
