package com.ferrex.android.core.watch

import com.ferrex.android.core.playback.PlayIntentPolicy
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.ffi.progressRowFromSeconds
import com.ferrex.presentation.ffi.episodeWatch as classifyEpisode
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.messageOrFallback
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.MediaRouteArgs
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow

sealed interface WatchMutationKind {
    val label: String

    data object Movie : WatchMutationKind {
        override val label: String = "movie"
    }

    data object Episode : WatchMutationKind {
        override val label: String = "episode"
    }

    data object Series : WatchMutationKind {
        override val label: String = "series"
    }
}

data class WatchMediaProgress(
    val mediaId: String,
    val positionSeconds: Double = 0.0,
    val durationSeconds: Double = 0.0,
    val percentage: Double = 0.0,
    val isCompleted: Boolean = false,
    val pendingMutation: Boolean = false,
) {
    val progressRatio: Float = when {
        isCompleted -> 1f
        durationSeconds > 0.0 -> (positionSeconds / durationSeconds).coerceIn(0.0, 1.0).toFloat()
        percentage > 0.0 -> (percentage / 100.0).coerceIn(0.0, 1.0).toFloat()
        else -> 0f
    }

    val isStarted: Boolean = progressRatio > 0f && !isCompleted
    val hasServerState: Boolean = isStarted || isCompleted || positionSeconds > 0.0 || percentage > 0.0
    /** This record as the Rust progress fact, lowered once per record. */
    val progressFact: ProgressFact by lazy {
        ProgressFact.Recorded(progressRowFromSeconds(positionSeconds, durationSeconds, isCompleted, pendingMutation))
    }

    /** This record's watch state by the shared Rust rule (D7, D9, D16), computed once per record. */
    val episodeWatch: EpisodeWatch by lazy { classifyEpisode(progressFact, PlayIntentPolicy.resume) }

    /** The shared Rust resume rule (D2, D9, D16): exactly the records that classify as in progress. */
    val hasResumePosition: Boolean get() = episodeWatch == EpisodeWatch.IN_PROGRESS

    companion object {
        fun unwatched(mediaId: String, pendingMutation: Boolean = false): WatchMediaProgress = WatchMediaProgress(
            mediaId = mediaId,
            pendingMutation = pendingMutation,
        )

        fun completed(mediaId: String, pendingMutation: Boolean = false): WatchMediaProgress = WatchMediaProgress(
            mediaId = mediaId,
            percentage = 100.0,
            isCompleted = true,
            pendingMutation = pendingMutation,
        )
    }
}

data class WatchStateSnapshot(
    val inProgress: Map<String, WatchMediaProgress> = emptyMap(),
    val completed: Set<String> = emptySet(),
) {
    fun progressFor(mediaId: String): WatchMediaProgress = when {
        mediaId in completed -> WatchMediaProgress.completed(mediaId)
        else -> inProgress[mediaId] ?: WatchMediaProgress.unwatched(mediaId)
    }
}

data class WatchEpisodeKey(
    val tmdbSeriesId: Long,
    val seasonNumber: Int,
    val episodeNumber: Int,
)

enum class WatchEpisodeState {
    Unwatched,
    InProgress,
    Completed,
}

data class WatchEpisodeStatus(
    val state: WatchEpisodeState,
    val progress: Float = 0f,
) {
    val isCompleted: Boolean get() = state == WatchEpisodeState.Completed
}

data class WatchSeasonStatus(
    val seasonNumber: Int,
    val total: Int,
    val watched: Int,
    val inProgress: Int,
    val isCompleted: Boolean,
    val episodes: Map<Int, WatchEpisodeStatus>,
)

data class WatchNextEpisode(
    val key: WatchEpisodeKey,
    val playableMediaId: String?,
    val reason: String,
)

data class WatchSeriesStatus(
    val tmdbSeriesId: Long,
    val totalEpisodes: Int,
    val watched: Int,
    val inProgress: Int,
    val seasons: Map<Int, WatchSeasonStatus>,
    val nextEpisode: WatchNextEpisode?,
    val pendingMutation: Boolean = false,
    val localSeriesId: String? = null,
) {
    val progressRatio: Float = if (totalEpisodes > 0) (watched.toFloat() / totalEpisodes.toFloat()).coerceIn(0f, 1f) else 0f
    val isCompleted: Boolean = totalEpisodes > 0 && watched >= totalEpisodes

    fun episodeStatus(seasonNumber: Int, episodeNumber: Int): WatchEpisodeStatus =
        seasons[seasonNumber]?.episodes?.get(episodeNumber) ?: WatchEpisodeStatus(WatchEpisodeState.Unwatched)

    companion object {
        fun optimistic(tmdbSeriesId: Long, watched: Boolean, previous: WatchSeriesStatus?): WatchSeriesStatus {
            val total = previous?.totalEpisodes ?: 0
            return WatchSeriesStatus(
                tmdbSeriesId = tmdbSeriesId,
                totalEpisodes = total,
                watched = if (watched) total else 0,
                inProgress = 0,
                seasons = previous?.seasons.orEmpty().mapValues { (_, season) ->
                    season.copy(
                        watched = if (watched) season.total else 0,
                        inProgress = 0,
                        isCompleted = watched && season.total > 0,
                        episodes = season.episodes.mapValues {
                            WatchEpisodeStatus(if (watched) WatchEpisodeState.Completed else WatchEpisodeState.Unwatched)
                        },
                    )
                },
                nextEpisode = previous?.nextEpisode,
                pendingMutation = true,
            )
        }
    }
}

/** Concrete playable identities from this Season only, in the existing parent playback order. */
data class WatchParentResumeEpisode(val mediaId: String, val playbackTargetId: String, val libraryId: String)
data class WatchParentResumeDemand(val route: MediaRouteArgs, val episodes: List<WatchParentResumeEpisode>)
enum class WatchParentResumePhase { Loading, Ready, Unavailable }
data class WatchParentResumeRead(
    val demand: WatchParentResumeDemand,
    val phase: WatchParentResumePhase,
    val checkedIds: List<String> = emptyList(),
    val resume: WatchMediaProgress? = null,
    val message: String? = null,
) {
    /** A positive exact position proves the prefix; Play requires every playable child checked. */
    val complete: Boolean get() {
        if (phase != WatchParentResumePhase.Ready) return false
        val ids = demand.episodes.map { it.mediaId }
        val end = resume?.let { if (!it.hasResumePosition) return false else ids.indexOf(it.mediaId) + 1 } ?: ids.size
        return end > 0 && checkedIds == ids.take(end)
    }
}

data class WatchRepositoryState(
    val media: Map<String, WatchMediaProgress> = emptyMap(),
    val series: Map<Long, WatchSeriesStatus> = emptyMap(),
    val nextEpisodes: Map<Long, WatchNextEpisode?> = emptyMap(),
    val lastError: String? = null,
    val parentResume: WatchParentResumeRead? = null,
    val localSeries: Map<String, WatchSeriesStatus> = emptyMap(),
) {
    fun mediaProgress(mediaId: String?): WatchMediaProgress? = mediaId?.let { media[it] }
    fun seriesStatus(tmdbSeriesId: Long?): WatchSeriesStatus? = tmdbSeriesId?.takeIf { it > 0 }?.let { series[it] }
    fun seriesStatus(tmdbSeriesId: Long?, seriesId: String?): WatchSeriesStatus? =
        if (tmdbSeriesId != null && tmdbSeriesId > 0) series[tmdbSeriesId]
        else seriesId?.let { localSeries[it.lowercase()] }
}

data class WatchStateInvalidation(
    val reason: String,
)

class WatchStateInvalidationBus {
    private val _events = MutableSharedFlow<WatchStateInvalidation>(
        replay = 0,
        extraBufferCapacity = 8,
    )
    val events: SharedFlow<WatchStateInvalidation> = _events.asSharedFlow()

    fun notifyWatchStateChanged(reason: String) {
        _events.tryEmit(WatchStateInvalidation(reason))
    }
}

interface WatchStateTransport {
    suspend fun fetchMediaProgress(mediaId: String): ApiResult<WatchMediaProgress?>
    suspend fun fetchWatchState(): ApiResult<WatchStateSnapshot>
    suspend fun fetchSeriesWatchStatus(tmdbSeriesId: Long): ApiResult<WatchSeriesStatus>
    suspend fun fetchLocalSeriesWatchStatus(seriesId: String): ApiResult<WatchSeriesStatus> = ApiResult.EmptyBody
    suspend fun fetchSeriesNextEpisode(tmdbSeriesId: Long): ApiResult<WatchNextEpisode?>
    suspend fun clearProgress(mediaId: String): ApiResult<Unit>
    suspend fun markMovieWatched(mediaId: String, watched: Boolean): ApiResult<Unit>
    suspend fun markEpisodeWatched(mediaId: String, watched: Boolean): ApiResult<Unit>
    suspend fun markSeriesWatched(tmdbSeriesId: Long, watched: Boolean): ApiResult<Unit>
}

class WatchRepository(
    private val transport: WatchStateTransport,
    private val invalidationBus: WatchStateInvalidationBus,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    internal val bulkWatch = BulkWatchController {
        clearFacts()
        invalidationBus.notifyWatchStateChanged("bulk watch command")
    }
    private val _state = MutableStateFlow(WatchRepositoryState())
    val state: StateFlow<WatchRepositoryState> = _state.asStateFlow()
    private var globalOwner: GlobalWatchOwner? = null
    internal val globalWatch: GlobalWatchPresentationPort? get() = globalOwner
    internal fun installGlobalWatch(owner: GlobalWatchOwner) {
        check(globalOwner == null || globalOwner === owner) { "WatchRepository already owns global/manual watch state" }
        globalOwner = owner
    }
    internal fun globalWatchCommitted(receipt: ManualWatchReceipt) {
        // Re-read ordinary facts after the server's manual/compensation transaction; global count never fabricates Resume.
        clearFacts()
        invalidationBus.notifyWatchStateChanged("identified watch command:${receipt.commandId.value}")
    }

    private val authorityEpoch = java.util.concurrent.atomic.AtomicLong()
    private val readLock = Any()
    private var readSequence = 0L
    private var parentSequence = 0L
    private val mediaReads = mutableMapOf<String, Long>()
    private val seriesReads = mutableMapOf<Long, Long>()
    private val localReads = mutableMapOf<String, Long>()
    private fun clearFacts() = synchronized(readLock) {
        authorityEpoch.incrementAndGet(); parentSequence++; mediaReads.clear(); seriesReads.clear(); localReads.clear(); _state.value = WatchRepositoryState()
    }
    fun clearResidentAuthority() {
        bulkWatch.invalidate(); clearFacts(); globalOwner?.invalidateResident()
    }

    suspend fun refreshMediaProgress(mediaId: String, stillCurrent: () -> Boolean = { true }): WatchRepositoryState = withContext(ioDispatcher) {
        val epoch = authorityEpoch.get()
        if (!stillCurrent()) return@withContext _state.value
        val token = synchronized(readLock) {
            if (authorityEpoch.get() != epoch || !stillCurrent()) return@withContext _state.value
            (++readSequence).also { mediaReads[mediaId] = it }
        }
        try { when (val result = transport.fetchMediaProgress(mediaId)) {
            is ApiResult.Success -> {
                val progress = result.data ?: WatchMediaProgress.unwatched(mediaId)
                synchronized(readLock) {
                    if (authorityEpoch.get() == epoch && mediaReads[mediaId] == token && stillCurrent()) {
                        mediaReads.remove(mediaId)
                        val current = _state.value
                        if (validProgress(mediaId, progress)) publish(epoch, current.copy(media = current.media + (mediaId to progress), lastError = null))
                        else publish(epoch, current.copy(lastError = "Invalid watch progress identity or position"))
                    }
                }
            }
            else -> synchronized(readLock) {
                if (authorityEpoch.get() == epoch && mediaReads[mediaId] == token && stillCurrent()) {
                    mediaReads.remove(mediaId)
                    publish(epoch, _state.value.copy(lastError = result.messageOrFallback("Unable to refresh watch progress")))
                }
            }
        } } finally { synchronized(readLock) { if (mediaReads[mediaId] == token) mediaReads.remove(mediaId) } }
        _state.value
    }

    /** No watch command, whole-account query, background polling or percentage-to-position conversion.
     * At most four concrete GETs are in flight; only this Season's prefix is demanded, stopping once
     * the first resumable child is proved. An unknown earlier child never becomes an assumed zero.
     */
    suspend fun refreshParentResume(
        requested: WatchParentResumeDemand,
        stillCurrent: () -> Boolean = { true },
    ): WatchRepositoryState = withContext(ioDispatcher) {
        val demand = requested.copy(episodes = requested.episodes.toList())
        val epoch = authorityEpoch.get()
        if (!stillCurrent()) return@withContext _state.value
        val token = synchronized(readLock) {
            if (authorityEpoch.get() != epoch || !stillCurrent()) return@withContext _state.value
            (++parentSequence).also { _state.value = _state.value.copy(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Loading)) }
        }
        fun current() = synchronized(readLock) { authorityEpoch.get() == epoch && parentSequence == token && stillCurrent() }
        fun finish(read: WatchParentResumeRead): WatchRepositoryState = synchronized(readLock) {
            if (current()) _state.value = _state.value.copy(parentResume = read)
            _state.value
        }
        if (demand.route.mediaType != BrowseMediaType.Season || demand.route.libraryId == null ||
            demand.episodes.map { it.mediaId }.distinct().size != demand.episodes.size ||
            demand.episodes.any { it.mediaId.isBlank() || it.playbackTargetId.isBlank() || it.libraryId != demand.route.libraryId })
            return@withContext finish(WatchParentResumeRead(demand, WatchParentResumePhase.Unavailable, message = "Season playback identities could not be confirmed."))
        val checked = mutableListOf<String>()
        for (batch in demand.episodes.chunked(4)) {
            currentCoroutineContext().ensureActive()
            if (!current()) return@withContext _state.value
            val versions = synchronized(readLock) {
                if (!current()) return@withContext _state.value
                batch.associate { it.mediaId to (++readSequence).also { version -> mediaReads[it.mediaId] = version } }
            }
            fun releaseVersions() = synchronized(readLock) { versions.forEach { (id, version) -> if (mediaReads[id] == version) mediaReads.remove(id) } }
            val replies = try { coroutineScope { batch.map { item -> async { transport.fetchMediaProgress(item.mediaId) } }.awaitAll() } }
            catch (cancelled: CancellationException) { releaseVersions(); throw cancelled }
            catch (_: Exception) { batch.map { ApiResult.NetworkError("Watch progress unavailable") } }
            if (!current()) { releaseVersions(); return@withContext _state.value }
            val facts = linkedMapOf<String, WatchMediaProgress>()
            var selected: WatchMediaProgress? = null
            var failure: String? = null
            for ((item, reply) in batch.zip(replies)) {
                if (selected != null || failure != null) break
                val progress = (reply as? ApiResult.Success)?.let { it.data ?: WatchMediaProgress.unwatched(item.mediaId) }
                if (progress == null || !validProgress(item.mediaId, progress) || progress.pendingMutation) {
                    failure = "Season resume could not be checked. Retry watch state before starting the season."
                } else {
                    facts[item.mediaId] = progress; checked += item.mediaId
                    if (progress.hasResumePosition) selected = progress
                }
            }
            val committed = synchronized(readLock) {
                if (!current()) false
                else if (versions.any { (id, version) -> mediaReads[id] != version }) {
                    releaseVersions()
                    _state.value = _state.value.copy(parentResume = WatchParentResumeRead(demand, WatchParentResumePhase.Unavailable,
                        message = "Watch progress changed during the season check. Retry watch state.")); false
                } else {
                    versions.keys.forEach(mediaReads::remove)
                    _state.value = _state.value.copy(media = _state.value.media + facts,
                        parentResume = WatchParentResumeRead(demand,
                            if (failure != null) WatchParentResumePhase.Unavailable else if (selected != null) WatchParentResumePhase.Ready else WatchParentResumePhase.Loading,
                            checked.toList(), selected, failure))
                    true
                }
            }
            releaseVersions()
            if (!committed || failure != null || selected != null) return@withContext _state.value
        }
        finish(WatchParentResumeRead(demand, WatchParentResumePhase.Ready, checked.toList()))
    }

    private fun validProgress(mediaId: String, progress: WatchMediaProgress) = progress.mediaId == mediaId &&
        progress.positionSeconds.isFinite() && progress.positionSeconds >= 0.0 &&
        progress.durationSeconds.isFinite() && progress.durationSeconds >= 0.0 && progress.percentage.isFinite() && progress.percentage >= 0.0

    suspend fun refreshWatchState(): WatchRepositoryState = withContext(ioDispatcher) {
        val epoch = authorityEpoch.get()
        when (val result = transport.fetchWatchState()) {
            is ApiResult.Success -> {
                val merged = buildMap {
                    putAll(result.data.inProgress)
                    result.data.completed.forEach { put(it, WatchMediaProgress.completed(it)) }
                }
                synchronized(readLock) { publish(epoch, _state.value.copy(media = _state.value.media + merged, lastError = null)) }
            }
            else -> synchronized(readLock) { publish(epoch, _state.value.copy(lastError = result.messageOrFallback("Unable to refresh watch state"))) }
        }
    }

    suspend fun refreshSeriesCopy(seriesId: String, provider: Long?, stillCurrent: () -> Boolean): WatchRepositoryState {
        if (provider != null && provider > 0) return refreshSeries(provider, stillCurrent)
        val key = runCatching { java.util.UUID.fromString(seriesId).toString() }.getOrNull()
            ?.takeIf { it.equals(seriesId, true) } ?: return state.value
        // Bind the read to the initiating account before dispatch can suspend.
        val epoch = authorityEpoch.get()
        return withContext(ioDispatcher) {
            val token = synchronized(readLock) {
                if (authorityEpoch.get() != epoch || !stillCurrent()) return@withContext _state.value
                (++readSequence).also { localReads[key] = it }
            }
            try {
                val result = transport.fetchLocalSeriesWatchStatus(key)
                synchronized(readLock) {
                    if (authorityEpoch.get() != epoch || localReads[key] != token || !stillCurrent()) return@synchronized _state.value
                    val before = _state.value
                    val after = when (result) {
                        is ApiResult.Success -> {
                            val status = result.data
                            if (status.tmdbSeriesId == 0L && status.localSeriesId.equals(key, true) &&
                                status.nextEpisode?.key?.tmdbSeriesId?.let { it != 0L } != true
                            ) before.copy(localSeries = before.localSeries + (key to status), lastError = null)
                            else before.copy(lastError = "Series watch identity changed")
                        }
                        else -> before.copy(lastError = result.messageOrFallback("Unable to refresh series watch state"))
                    }
                    publish(epoch, after)
                }
            } finally {
                synchronized(readLock) { if (localReads[key] == token) localReads.remove(key) }
            }
        }
    }

    suspend fun refreshSeries(tmdbSeriesId: Long, stillCurrent: () -> Boolean = { true }): WatchRepositoryState = withContext(ioDispatcher) {
        val epoch = authorityEpoch.get()
        val token = synchronized(readLock) {
            if (authorityEpoch.get() != epoch || !stillCurrent()) return@withContext _state.value
            (++readSequence).also { seriesReads[tmdbSeriesId] = it }
        }
        fun current() = authorityEpoch.get() == epoch && seriesReads[tmdbSeriesId] == token && stillCurrent()
        try {
            val status = transport.fetchSeriesWatchStatus(tmdbSeriesId)
            if (!synchronized(readLock) { current() }) return@withContext _state.value
            // The server's /next handler returns exactly this status aggregate's next_episode, so a
            // successful status for the requested series already answers it; /next is only the
            // fallback when status failed or carried another identity. The carried episode still
            // goes through the same identity check below.
            val next = if (status is ApiResult.Success && status.data.tmdbSeriesId == tmdbSeriesId) {
                ApiResult.Success(status.data.nextEpisode)
            } else {
                transport.fetchSeriesNextEpisode(tmdbSeriesId)
            }
            synchronized(readLock) {
                if (!current()) return@synchronized _state.value
                val state = _state.value
                val updated = when (status) {
                    is ApiResult.Success -> if (status.data.tmdbSeriesId == tmdbSeriesId)
                        state.copy(series = state.series + (tmdbSeriesId to status.data), lastError = null)
                        else state.copy(lastError = "Series watch identity changed")
                    else -> state.copy(lastError = status.messageOrFallback("Unable to refresh series watch state"))
                }
                val nextUpdated = when (next) {
                    is ApiResult.Success -> if (next.data == null || next.data.key.tmdbSeriesId == tmdbSeriesId)
                        updated.copy(nextEpisodes = updated.nextEpisodes + (tmdbSeriesId to next.data), lastError = updated.lastError)
                        else updated.copy(lastError = "Next episode identity changed")
                    else -> updated.copy(lastError = next.messageOrFallback(updated.lastError ?: "Unable to refresh next episode"))
                }
                publish(epoch, nextUpdated)
            }
        } finally {
            synchronized(readLock) { if (seriesReads[tmdbSeriesId] == token) seriesReads.remove(tmdbSeriesId) }
        }
    }

    suspend fun clearProgress(mediaId: String): ApiResult<Unit> = mutateMediaProgressClear(mediaId) {
        transport.clearProgress(mediaId)
    }

    suspend fun markMovieWatched(mediaId: String, watched: Boolean): ApiResult<Unit> = mutateMedia(
        mediaId = mediaId,
        watched = watched,
        kind = WatchMutationKind.Movie,
    ) { transport.markMovieWatched(mediaId, watched) }

    suspend fun markEpisodeWatched(mediaId: String, watched: Boolean): ApiResult<Unit> = mutateMedia(
        mediaId = mediaId,
        watched = watched,
        kind = WatchMutationKind.Episode,
    ) { transport.markEpisodeWatched(mediaId, watched) }

    suspend fun markSeriesWatched(tmdbSeriesId: Long, watched: Boolean): ApiResult<Unit> = withContext(ioDispatcher) {
        val epoch = authorityEpoch.get()
        val previous = _state.value
        val previousSeries = previous.series[tmdbSeriesId]
        publish(epoch,
            previous.copy(
                series = previous.series + (tmdbSeriesId to WatchSeriesStatus.optimistic(tmdbSeriesId, watched, previousSeries)),
                lastError = null,
            ),
        )
        when (val result = transport.markSeriesWatched(tmdbSeriesId, watched)) {
            is ApiResult.Success -> {
                val committed = _state.value.series[tmdbSeriesId]?.copy(pendingMutation = false)
                if (committed != null) publish(epoch, _state.value.copy(series = _state.value.series + (tmdbSeriesId to committed)))
                invalidationBus.notifyWatchStateChanged("series ${if (watched) "watched" else "unwatched"}:$tmdbSeriesId")
                result
            }
            else -> {
                publish(epoch, previous.copy(lastError = result.messageOrFallback("Unable to update series watch state")))
                result
            }
        }
    }

    private suspend fun mutateMediaProgressClear(
        mediaId: String,
        call: suspend () -> ApiResult<Unit>,
    ): ApiResult<Unit> = withContext(ioDispatcher) {
        val epoch = authorityEpoch.get()
        val previous = _state.value
        val optimistic = WatchMediaProgress.unwatched(mediaId, pendingMutation = true)
        publish(epoch, previous.copy(media = previous.media + (mediaId to optimistic), lastError = null))
        when (val result = call()) {
            is ApiResult.Success -> {
                publish(epoch,
                    _state.value.copy(
                        media = _state.value.media + (mediaId to optimistic.copy(pendingMutation = false)),
                        lastError = null,
                    ),
                )
                invalidationBus.notifyWatchStateChanged("progress cleared:$mediaId")
                result
            }
            else -> {
                publish(epoch, previous.copy(lastError = result.messageOrFallback("Unable to clear watch progress")))
                result
            }
        }
    }

    private suspend fun mutateMedia(
        mediaId: String,
        watched: Boolean,
        kind: WatchMutationKind,
        call: suspend () -> ApiResult<Unit>,
    ): ApiResult<Unit> = withContext(ioDispatcher) {
        val epoch = authorityEpoch.get()
        val previous = _state.value
        val optimistic = if (watched) {
            WatchMediaProgress.completed(mediaId, pendingMutation = true)
        } else {
            WatchMediaProgress.unwatched(mediaId, pendingMutation = true)
        }
        publish(epoch, previous.copy(media = previous.media + (mediaId to optimistic), lastError = null))
        when (val result = call()) {
            is ApiResult.Success -> {
                publish(epoch,
                    _state.value.copy(
                        media = _state.value.media + (mediaId to optimistic.copy(pendingMutation = false)),
                        lastError = null,
                    ),
                )
                invalidationBus.notifyWatchStateChanged("${kind.label} ${if (watched) "watched" else "unwatched"}:$mediaId")
                result
            }
            else -> {
                publish(epoch, previous.copy(lastError = result.messageOrFallback("Unable to update ${kind.label} watch state")))
                result
            }
        }
    }

    private fun publish(epoch: Long, state: WatchRepositoryState): WatchRepositoryState = synchronized(readLock) {
        if (authorityEpoch.get() != epoch) return@synchronized _state.value
        val current = _state.value
        val parent = current.parentResume
        val changed = parent?.checkedIds?.any { current.media[it] != state.media[it] } == true
        val nextParent = if (changed) {
            parentSequence++
            parent?.copy(phase = WatchParentResumePhase.Unavailable, resume = null,
                message = "Watch progress changed. Retry the season watch state.")
        } else parent
        _state.value = state.copy(parentResume = nextParent)
        _state.value
    }
}
