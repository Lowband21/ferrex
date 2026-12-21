package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult

internal data class ChannelRemoteDescriptor(val channelId: String, val personal: Boolean, val title: String)
internal enum class ChannelCancellationDisposition { NoEffect, Released, Superseded }
internal interface ChannelRemotePlaybackPort {
    fun currentChannel(): ChannelRemoteDescriptor?
    fun cancelRemoteCommand(commandId: String)
    suspend fun cancelAndExitChannel(channelId: String, originalCommandId: String, cleanupCommandId: String): ApiResult<ChannelCancellationDisposition>
    suspend fun exitChannel(channelId: String, commandId: String): ApiResult<Unit>
    suspend fun resumeChannel(channelId: String, personal: Boolean, startPaused: Boolean, commandId: String): ApiResult<Unit>
    suspend fun resumeChannel(channelId: String, personal: Boolean, startPaused: Boolean, commandId: String,
        tracks: PlaybackTrackPreferences?): ApiResult<Unit> = resumeChannel(channelId, personal, startPaused, commandId)
}
internal data class ChannelPlayerStatus(val title: String, val problem: String?, val sending: Boolean,
    val pending: Boolean, val moved: Boolean = false, val position: Int? = null,
    val total: Int? = null, val upNext: String? = null, val nextIsPreview: Boolean = false,
    val personal: Boolean = false, val lineupAction: ChannelLineupAction? = null, val replaying: Boolean = false,
    val recovery: ChannelRecovery? = null)

/** A failed replacement may have its own server ticket while the old native
 * launch is still on screen. A recovery action belongs to both identities. */
internal data class ChannelRecovery(
    val skip: ChannelLineupAction.Kind?,
    private val launch: Long,
    private val generation: Long,
    private val grantEpoch: Long?,
    private val modeRevision: Long?,
    private val sessionRevision: Long?,
    private val directive: String?,
    private val pendingOperation: String?,
    val canSkipTitle: Boolean = false,
    val programme: String? = null,
    val savedPositionMs: Long? = null,
)
