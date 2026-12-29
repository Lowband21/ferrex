package com.ferrex.android.core.channels

import kotlinx.serialization.Serializable

internal enum class ChannelFeatureStatus { Detached, Loading, Ready, Unsupported, Failed, RecoveryRequired }
internal enum class ChannelSurface { Directory, TurnBoard, Authoring }
/** All reads carry this identity; old scenes never replace a later selection or draft. */
internal data class ChannelScene(val generation: Long, val surface: ChannelSurface, val channelId: String? = null)
internal sealed interface ChannelAuthoringDraft {
    data class Finite(val request: FinitePreviewRequest, val replacing: ReplacedChannelSource? = null) : ChannelAuthoringDraft
    data class Collection(val request: CollectionPreviewRequest) : ChannelAuthoringDraft
    data class Personal(val request: PersonalPreviewRequest, val episodeEdits: EpisodeEdits = emptyMap()) : ChannelAuthoringDraft
}
/** Fixed and collection previews use Unix seconds. Personal previews and
 * the host clock use milliseconds. Convert once at each display/admission boundary. */
internal val FiniteChannelPreview.expiresAtMillis get() = java.util.concurrent.TimeUnit.SECONDS.toMillis(expires_at)

internal sealed interface ChannelAuthoringPreview {
    data class Finite(val value: FiniteChannelPreview) : ChannelAuthoringPreview
    data class Personal(val value: PersonalChannelPreview, val episodes: List<QualifiedEpisodes> = emptyList()) : ChannelAuthoringPreview
    val id get() = when (this) { is Finite -> value.preview_id; is Personal -> value.preview_id }
    val expiresAtMillis get() = when (this) { is Finite -> value.expiresAtMillis; is Personal -> value.expires_at }
}
/** No bearer or authority token is persisted. Account, login and registered device isolate recovery. */
@Serializable internal data class ChannelJournalScope(val origin: String, val server: String, val account: String, val login: String, val device: String) {
    companion object {
        fun from(binding: ChannelBinding) = ChannelJournalScope(binding.origin, binding.route.identity.serverId,
            binding.route.identity.accountId, binding.route.identity.loginGeneration, binding.deviceId)
    }
}
@Serializable internal data class ChannelPendingRecord(
    val scope: ChannelJournalScope, val policyRevision: Long, val corpusRevision: Long,
    val mutation: ChannelMutation, val hadUncertainDelivery: Boolean = false,
    val source: ChannelSourceAdmission? = null,
)
@Serializable internal enum class ChannelSourcePurpose { Eof, Checkpoint, SkipTurn }
@Serializable internal enum class ChannelSourcePhase { Captured, External, NormalDelegated, Canonical }
/** Optional metadata in the SAME channel journal; all peer bodies remain opaque validated originals. */
@Serializable internal data class ChannelSourceAdmission(val purpose: ChannelSourcePurpose, val operationId: String,
    val phase: ChannelSourcePhase = ChannelSourcePhase.Captured, val normalDecisionJson: String? = null, val canonicalFactJson: String? = null)
internal interface ChannelPendingStore {
    suspend fun read(scope: ChannelJournalScope): ChannelPendingRecord?
    suspend fun write(record: ChannelPendingRecord)
    suspend fun clear(scope: ChannelJournalScope, operationId: String)
}
internal enum class ChannelAdmission { Local, AcquireIdle, ConfirmedMove }

/** A saved selection alone cannot offer a transfer. Bind the offer to the
 * exact board visit and account revision that could not be joined. */
internal data class ChannelMoveOffer(val scene: ChannelScene, val mode: ChannelMode, val source: String)

internal data class ChannelFeatureState(
    val binding: ChannelBinding? = null,
    val scene: ChannelScene = ChannelScene(0, ChannelSurface.Directory),
    val status: ChannelFeatureStatus = ChannelFeatureStatus.Detached,
    val capabilities: ChannelCapabilities? = null,
    val definitions: List<ChannelDocument> = emptyList(),
    val selected: ChannelDocument? = null,
    val mode: ChannelMode? = null,
    val session: ChannelSessionDocument? = null,
    val forecast: ChannelForecast? = null,
    val draft: ChannelAuthoringDraft? = null,
    val draftRevision: Long = 0,
    val preview: ChannelAuthoringPreview? = null,
    val pending: ChannelPendingRecord? = null,
    val recoveryRestored: Boolean = false,
    val sending: Boolean = false,
    val failure: ChannelFailure? = null,
    val forecastFailure: ChannelFailure? = null,
    val moveOffer: ChannelMoveOffer? = null,
)
