package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.coroutines.flow.Flow
import kotlinx.serialization.json.*

/** Created only by foundation from a VERIFIED current grant and registered device. */
internal data class ChannelBinding(val route: RouteRestoreBinding, val policyRevision: Long, val corpusRevision: Long, val deviceId: String) {
    val origin get() = route.identity.serverUrl
    fun validate() {
        require(route.identity.valid() && route.sessionKey.isNotBlank() && route.grantKey.isNotBlank())
        channelUuid(route.identity.serverId); channelUuid(route.identity.accountId); channelUuid(deviceId)
        require(route.epoch >= 0 && policyRevision >= 0 && corpusRevision >= 0)
    }
}
/** Ephemeral. Never journal, log or save bearer credentials in presentation state. */
/** [answered] hears each answer's status, so a refusal reaches the connection lifecycle with this credential (D6), and
 * [unanswered] that the server gave none. */
internal class ChannelCredentials(val bearer: String, val answered: (Int) -> Unit = {}, val unanswered: () -> Unit = {},
    val stillCurrent: () -> Boolean)
internal enum class ChannelDelivery { NotDispatched, Rejected, Uncertain, ReadOnly }
internal enum class ChannelTransportCause { AuthorityChanged, Cancelled, Timeout, Interrupted, NameResolution, Connect, PeerClosed, Socket, Tls, Protocol, Io, RequestSetup }
internal enum class ChannelTransportRequest { Capabilities, Mode, Directory, Other }
internal enum class ChannelTransportConnection { None, New, Reused }
/** Ephemeral bounded discriminants only: never exception messages, addresses, credentials or response bodies. */
internal data class ChannelTransportFailure(val cause: ChannelTransportCause, val request: ChannelTransportRequest,
    val headersStarted: Boolean, val connection: ChannelTransportConnection)
internal data class ChannelFailure(val code: String?, val httpStatus: Int?, val delivery: ChannelDelivery, val operationId: String? = null,
    val transport: ChannelTransportFailure? = null, val message: String? = null) {
    /** Nobody of the server's answered: it restarts, or cannot be reached. */
    val isAbsence get() = code == "channel_transport_unavailable"
    val displayMessage get() = when (code) {
        "watch_state_initialization_required" -> "Watch state setup is required before using this channel. Reload after setup."
        "channel_personal_upgrade_required", "channel_source_upgrade_required", "channel_capability_unavailable" -> "This server does not support this channel action."
        "channel_episode_choices_unavailable" -> "Episode choices are unavailable. Retry or undo your episode changes to continue."
        "channel_programme_changed" -> "The preview changed the saved programming or its required titles. Reload the channel before editing."
        "channel_preview_stale" -> "The sources changed. Review a fresh forecast before saving."
        "channel_playback_owned_by_another_device" -> "Playback changed on another device. Press Play to check for a group again."
        "channel_stale_ticket" -> "This channel moved or advanced. Reload to continue."
        "channel_mode_revision_changed", "channel_session_revision_changed", "channel_definition_changed" -> "The channel changed. Reload and try again."
        "channel_retry", "watch_retry" -> "The server is busy. Retry this action."
        "channel_duplicate_observation" -> "This position was already saved. Continue playback or reload."
        "channel_dispatch_failed" -> "Playback couldn’t be confirmed. Check the selected player and reload this channel."
        "channel_load_not_confirmed" -> "Playback did not start. Retry, skip, or exit this channel."
        "channel_exhausted" -> "This channel has finished. Start it again to replay."
        "channel_response_invalid" -> "The server response could not be read. Retry or discard and reload."
        "channel_transport_unavailable" -> "Couldn’t reach the server. Retry when connected."
        "command_id_reused", "channel_command_id_reused" -> "This action needs reconciliation with the server."
        "channel_authentication_required" -> "Sign in again to continue."
        "channel_access_denied", "channel_target_unavailable" -> "This channel is no longer available."
        else -> message?.takeIf { it.isNotBlank() } ?: if (delivery == ChannelDelivery.Uncertain) "The server result is unconfirmed. Retry or discard and reload."
            else if (delivery == ChannelDelivery.NotDispatched) "This action could not be sent. Reload and try again." else "The server rejected this channel action. Reload and try again."
    }
}
internal sealed interface ChannelResult<out T> {
    data class Success<T>(val value: T) : ChannelResult<T>
    data class Failure(val error: ChannelFailure) : ChannelResult<Nothing>
}
internal fun channelLocalFailure(code: String, mutation: ChannelMutation? = null) = ChannelResult.Failure(
    ChannelFailure(code, null, ChannelDelivery.NotDispatched, mutation?.operationId))
internal sealed interface ChannelMutationValue {
    /** Historical Follow receipt, never a current membership or playback directive. */
    data class Follow(val value: FollowChannelResponse) : ChannelMutationValue
    data class Definition(val value: ChannelDocument) : ChannelMutationValue
    data class Command(val value: ChannelCommandResponse) : ChannelMutationValue
    data class Archive(val value: ChannelArchiveReceipt) : ChannelMutationValue
    /** Unqualified finite archive returns the actual definition, not a command receipt. */
    data class LegacyArchive(val value: FiniteChannelDefinition) : ChannelMutationValue
}
internal interface ChannelTransport {
    /** Complete idle socket retirement before a fresh directory read; active calls keep their lifetime. */
    suspend fun beginDirectoryReadVisit() {}
    suspend fun capabilities(binding: ChannelBinding): ChannelResult<ChannelCapabilities>
    suspend fun standardDesktopCapabilities(binding: ChannelBinding): ChannelResult<StandardDesktopChannelsCapabilityV1?> =
        ChannelResult.Success(null)
    suspend fun activity(binding: ChannelBinding, channelId: String, cursor: String?,
        negotiation: ChannelNegotiation): ChannelResult<ChannelActivityPage?> = ChannelResult.Success(null)
    suspend fun savedEpisodes(binding: ChannelBinding, channelId: String, cursor: String?,
        negotiation: ChannelNegotiation): ChannelResult<SavedEpisodePage?> = ChannelResult.Success(null)
    suspend fun episodePreview(binding: ChannelBinding, request: EpisodePreviewRequest,
        negotiation: ChannelNegotiation): ChannelResult<EpisodePreviewResponse?> = ChannelResult.Success(null)
    suspend fun homeSummaries(binding: ChannelBinding, request: HomeChannelSummariesRequestV1,
        negotiation: ChannelNegotiation): ChannelResult<HomeChannelSummariesV1?> = ChannelResult.Success(null)
    suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>>
    suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation): ChannelResult<ChannelDocument>
    suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse>
    suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation): ChannelResult<ChannelSessionDocument>
    suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation, limit: Int): ChannelResult<ChannelForecast>
    suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest): ChannelResult<FiniteChannelPreview>
    suspend fun collectionPreview(binding: ChannelBinding, request: CollectionPreviewRequest): ChannelResult<FiniteChannelPreview>
    suspend fun personalPreview(binding: ChannelBinding, request: PersonalPreviewRequest, negotiation: ChannelNegotiation): ChannelResult<PersonalChannelPreview>
    suspend fun following(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<FollowingResponse> =
        ChannelResult.Failure(ChannelFailure("channel_following_unavailable", null, ChannelDelivery.ReadOnly))
    suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue>
}
/** The runtime must retain the wrapper through load, observations, Exit and recovery. */
internal sealed interface ChannelPlaybackContext {
    val binding: ChannelBinding
    val modeRevision: Long
    val sessionRevision: Long
    data class Finite(override val binding: ChannelBinding, override val modeRevision: Long, override val sessionRevision: Long,
        val ticket: FinitePlaybackTicket) : ChannelPlaybackContext
    data class Personal(override val binding: ChannelBinding, override val modeRevision: Long, override val sessionRevision: Long,
        val ticket: PersonalPlaybackTicket) : ChannelPlaybackContext
}
internal sealed interface ChannelSourceSample {
    data class Finite(val observation: FiniteObservation) : ChannelSourceSample
    data class Personal(val observation: PersonalObservation) : ChannelSourceSample
}
internal data class ChannelSourceOperationKey(val scope: ChannelJournalScope, val commandId: String)
/** Original SDK bytes and identity only. A recovered action is never a first-decision/native capability. */
internal class ChannelSourceAction internal constructor(val record: ChannelPendingRecord, val context: ChannelPlaybackContext? = null) {
    val key get() = ChannelSourceOperationKey(record.scope, record.mutation.operationId)
    val source get() = requireNotNull(record.source)
    val mutation get() = record.mutation
    val identifiedObservationJson get() = buildJsonObject {
        put("kind", if (mutation.kind == ChannelMutationKind.PersonalCommand) "personal_channel" else "finite_channel")
        put("request", channelRequestJson.parseToJsonElement(mutation.body))
    }.toString()
}
internal sealed interface ChannelSourceOutcome {
    /** Runtime validates its still-current closed native owner before consuming an optional continuation. */
    data class NormalAcknowledged(val original: ChannelSourceAction, val response: ChannelCommandResponse,
        val continuation: ChannelPlaybackContext?) : ChannelSourceOutcome
    data class CanonicalCommitted(val original: ChannelSourceAction, val factJson: String) : ChannelSourceOutcome
}
/** Implemented by the existing sole controller. Runtime owns typed peer proof and actual native currentness. */
internal interface ChannelRuntimeSourcePort {
    val sourceOutcomes: Flow<ChannelSourceOutcome>
    suspend fun captureSource(context: ChannelPlaybackContext, sample: ChannelSourceSample, purpose: ChannelSourcePurpose,
        operationId: String): ChannelResult<ChannelSourceAction>
    fun sourceRecovery(): ChannelSourceAction?
    suspend fun forceSourceDispatched(original: ChannelSourceAction): ChannelResult<Unit>
    suspend fun delegateSourceEof(original: ChannelSourceAction, firstDecisionJson: String,
        claimNormalOwner: (String) -> Boolean, stillSourceCurrent: () -> Boolean): ChannelResult<Unit>
    suspend fun delegateCancelledTransfer(original: ChannelSourceAction, receiptJson: String,
        claimNormalOwner: (String) -> Boolean, stillSourceCurrent: () -> Boolean): ChannelResult<Unit> =
        delegateSourceEof(original, receiptJson, claimNormalOwner, stillSourceCurrent)
    suspend fun acceptCanonicalSource(original: ChannelSourceAction, factJson: String,
        validateActualReceipt: (ChannelSourceAction, String) -> Boolean): ChannelResult<Unit>
}
/** No engine effects on reads. Invoked only for an acknowledged, current, unconsumed directive. */
internal interface ChannelEffects {
    fun onPlayback(context: ChannelPlaybackContext)
    fun onPlaybackWithState(context: ChannelPlaybackContext, startPaused: Boolean, remoteOrigin: Boolean = false, commandId: String? = null) = onPlayback(context)
    fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue)
}
/** Supplied by foundation from authorized cached catalog summaries, never per-row Details IO. */
internal fun interface ChannelMediaIdentityResolver {
    fun resolve(binding: ChannelBinding, media: CollectionMediaId, series: CanonicalSeriesKey?): ChannelMediaIdentity?
}
internal data class ChannelMediaIdentity(val seriesTitle: String?, val seasonNumber: Int?, val episodeNumber: Int?, val posterId: String?,
    val wideArt: com.ferrex.android.core.image.ImageRequestKey? = null)
internal data class ChannelItemPresentation(
    val key: String, val mediaId: CollectionMediaId, val title: String, val seriesTitle: String?,
    val episodeLabel: String?, val posterId: String?, val durationMs: Long?, val positionMs: Long,
    val progressPolicy: ProgressPolicy,
    val unavailable: Boolean = false,
    val required: Boolean = false,
) {
    /** A server notice withdraws even a previously resolved occurrence. */
    fun canOpen(displayed: ChannelItemPresentation): Boolean =
        !unavailable && !displayed.unavailable && key == displayed.key && mediaId == displayed.mediaId
}
internal fun channelItemPresentation(binding: ChannelBinding, key: String, media: CollectionMediaId, title: String,
    canonical: CanonicalMediaKey?, series: CanonicalSeriesKey?, duration: Long?, position: Long, policy: ProgressPolicy,
    resolver: ChannelMediaIdentityResolver): ChannelItemPresentation {
    val identity = resolver.resolve(binding, media, series)
    val episode = canonical as? CanonicalMediaKey.Episode
    val season = episode?.season_number ?: identity?.seasonNumber
    val number = episode?.episode_number ?: identity?.episodeNumber
    return ChannelItemPresentation(key, media, title, identity?.seriesTitle?.trim()?.takeIf { it.isNotEmpty() },
        if (season != null && number != null) "S${season.toString().padStart(2, '0')} E${number.toString().padStart(2, '0')}" else null,
        identity?.posterId, duration, position, policy)
}
internal data class ChannelTurnPresentation(val key: String, val sourceId: String?, val policy: ProgressPolicy, val items: List<ChannelItemPresentation>, val partial: Boolean)
internal data class ChannelBoardPresentation(
    val channelId: String, val title: String, val current: ChannelTurnPresentation?, val future: List<ChannelTurnPresentation>,
    val notices: List<SourceNotice>, val forecastStale: Boolean, val hasMore: Boolean,
    val canPlay: Boolean, val canSkip: Boolean, val canEdit: Boolean,
    val sourceEditable: Boolean = true,
    val access: ChannelAccess? = null,
)
