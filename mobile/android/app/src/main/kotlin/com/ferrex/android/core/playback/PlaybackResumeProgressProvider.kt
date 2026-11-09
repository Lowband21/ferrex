package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchStateTransport
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.StartChoice
import com.ferrex.presentation.ffi.progressRowFromSeconds
import com.ferrex.presentation.ffi.startChoice

interface PlaybackResumeProgressProvider {
    suspend fun fetchResumeProgress(logicalMediaId: String): ApiResult<WatchMediaProgress?>
}

class WatchStatePlaybackResumeProgressProvider(
    private val transport: WatchStateTransport,
) : PlaybackResumeProgressProvider {
    override suspend fun fetchResumeProgress(logicalMediaId: String): ApiResult<WatchMediaProgress?> =
        transport.fetchMediaProgress(logicalMediaId)
}

object PlaybackStartPositionResolver {
    fun requiresServerResume(route: PlaybackRouteContract): Boolean =
        !route.startOver && route.startPositionSeconds == null

    /** The shared Rust resume rule (D2), in milliseconds; desktop applies the same rule. */
    fun fromServerProgress(progress: WatchMediaProgress?): Long {
        val fact = progress?.let {
            ProgressFact.Recorded(progressRowFromSeconds(it.positionSeconds, it.durationSeconds, it.isCompleted, it.pendingMutation))
        } ?: ProgressFact.Absent
        return when (val choice = startChoice(fact)) {
            is StartChoice.Resume -> choice.positionMs.toLong()
            is StartChoice.Beginning -> 0L
        }
    }
}
