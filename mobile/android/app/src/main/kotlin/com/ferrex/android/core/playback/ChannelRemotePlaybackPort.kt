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
    val personal: Boolean = false, val lineupAction: ChannelLineupAction? = null, val replaying: Boolean = false)
