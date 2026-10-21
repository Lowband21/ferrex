package com.ferrex.android.core.playback

import androidx.media3.common.Player
import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.flow.Flow

/** In-process seam only. Owners implement this with their complete frozen DTO, never a guessed ID. */
internal interface PlaybackContext {
    val kind: PlaybackContextKind
}
internal enum class PlaybackContextKind { Ordinary, FiniteChannel, PersonalChannel }

/** Initial position is null on first preparation; retries retain the actual engine position. */
fun interface PlaybackPreparationSource {
    suspend fun prepare(positionMs: Long?): ApiResult<PreparedPlayback>
}

/** Channels/identified ordinary owns preparation and every progress/completion consequence. */
internal data class PlaybackExecution(
    val context: PlaybackContext,
    val route: PlaybackRouteContract,
    val binding: BoundPlaybackSession,
    val changes: Flow<*>,
    val startState: PlaybackStartState? = null,
)

/** Selection changes notification control only. It never changes the local playback execution. */
internal interface RemotePlaybackBinding {
    val player: Player
    val changes: Flow<*>
    fun isCurrent(): Boolean
    fun expiresInMillis(): Long
    /** Dispose transport/player adapter only; do not stop playback on the remote receiver. */
    fun close()
}
