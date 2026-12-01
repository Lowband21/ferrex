package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionOccurrenceResolver
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.companion.CompanionDisplay
import com.ferrex.android.core.library.LibraryRepositoryState
import java.util.UUID
import kotlinx.coroutines.ensureActive
import kotlin.coroutines.coroutineContext

/** Definite failures before a native load. No remote delivery/ownership outcome is inferred here. */
internal enum class PlaybackAdmissionFailure(val code: String, val message: String) {
    AuthorityChanged("authority_changed", "Your playback access changed. Sign in again or reopen the title."),
    TargetUnavailable("target_unavailable", "This title is no longer available to play."),
    MetadataUnavailable("metadata_unavailable", "Couldn't verify this title. Check the connection and retry playback."),
    MetadataInvalid("metadata_invalid", "The server returned inconsistent playback details. Refresh the title and retry."),
    TargetChanged("target_changed", "This title's playable file changed. Reopen the title and retry."),
    HostClosed("host_closed", "The receiving player closed. Reopen Ferrex on that device and retry."),
    NativeChanged("native_changed", "Playback changed on the receiving device. Retry using its current player."),
    TransferUnresolved("transfer_unresolved", "The previous playback move is still unconfirmed. Check its status before retrying."),
    ServiceUnavailable("service_unavailable", "The receiving device couldn't start its player. Open Ferrex there and retry."),
}

internal sealed interface PlaybackAdmission<out T> {
    data class Ready<T>(val value: T) : PlaybackAdmission<T>
    data class Refused(val failure: PlaybackAdmissionFailure) : PlaybackAdmission<Nothing>
}

internal data class PlaybackTargetIdentity(val mediaType: BrowseMediaType, val logicalMediaId: String,
    val fileId: String, val libraryId: String)

internal fun DetailLoadResult.playbackDisplay(): CompanionDisplay? = when (this) {
    is DetailLoadResult.Movie -> CompanionDisplay(detail.title)
    is DetailLoadResult.Episode -> {
        val season = detail.seasonNumber.toString().padStart(2, '0')
        val episode = detail.episodeNumber.toString().padStart(2, '0')
        CompanionDisplay(detail.title, listOfNotNull(parentSeries?.title, "S${season} E${episode}").joinToString(" • "))
    }
    else -> null
}

/**
 * Ephemeral proof of the exact logical item, file and library under one captured authority.
 * Position, return navigation and remote leader/follower ownership are deliberately not authority.
 * Never persist this object or reconstruct it from a navigation route.
 */
internal class ResolvedPlaybackTarget private constructor(
    val authority: LibraryIndexBinding,
    val identity: PlaybackTargetIdentity,
    val isCurrent: () -> Boolean,
    val artwork: PlaybackArtworkMedia?,
    val display: CompanionDisplay?,
) {
    /** Canonical remote load route. A local caller keeps its own navigation and start intent. */
    val route = PlaybackRouteContract(identity.fileId, identity.logicalMediaId, identity.mediaType, null, true,
        MediaRouteArgs(identity.mediaType, identity.logicalMediaId, identity.libraryId, BrowseSourceSurface.LibraryGrid).toRouteString())
    fun matches(request: PlaybackRouteContract): Boolean {
        val source = ordinaryPlaybackTarget(request) ?: return false
        return request.mediaType == identity.mediaType && request.logicalMediaId == identity.logicalMediaId &&
            request.targetMediaId == identity.fileId && source.libraryId == identity.libraryId
    }

    companion object {
        internal fun fromDetail(authority: LibraryIndexBinding, detail: DetailLoadResult,
            current: () -> Boolean): ResolvedPlaybackTarget? {
            val identity = when (detail) {
                is DetailLoadResult.Movie -> detail.detail.fileId?.let {
                    PlaybackTargetIdentity(BrowseMediaType.Movie, detail.detail.id, it, detail.detail.libraryId)
                }
                is DetailLoadResult.Episode -> detail.detail.fileId?.let {
                    PlaybackTargetIdentity(BrowseMediaType.Episode, detail.detail.id, it, detail.detail.libraryId)
                }
                else -> null
            } ?: return null
            if (detail.route.mediaType != identity.mediaType || detail.route.mediaId != identity.logicalMediaId ||
                (detail.route.libraryId != null && detail.route.libraryId != identity.libraryId) ||
                identity.libraryId !in authority.route.permittedLibraries || !current() ||
                runCatching { UUID.fromString(identity.libraryId); UUID.fromString(identity.logicalMediaId); UUID.fromString(identity.fileId) }.isFailure) return null
            return ResolvedPlaybackTarget(authority, identity, current, PlaybackArtworkMedia.from(detail), detail.playbackDisplay())
        }
    }
}

/** A bound load carries its proof into the host; the host never looks up metadata again. */
internal class BoundPlaybackTarget(val route: PlaybackRouteContract, val session: BoundPlaybackSession)

/**
 * Sole metadata admission policy for local Play and remote Load. A current archive is an
 * optimization; a miss uses the existing bounded, authorized single-item resolver. Successful
 * resolution does not populate or require the browse archive. Main-looper owned like its callers.
 */
internal class PlaybackTargetAdmission(
    private val capture: () -> LibraryIndexBinding?,
    private val cached: () -> LibraryRepositoryState,
    private val resolver: CollectionOccurrenceResolver,
) {
    private data class Key(val type: BrowseMediaType, val id: String)
    private val retained = object : LinkedHashMap<Key, ResolvedPlaybackTarget>(128, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Key, ResolvedPlaybackTarget>?) = size > 128
    }

    /** Only a result already read under this exact current authority may be retained by a UI. */
    fun retain(authority: LibraryIndexBinding, detail: DetailLoadResult): ResolvedPlaybackTarget? {
        if (capture() != authority) return null
        val target = ResolvedPlaybackTarget.fromDetail(authority, detail) { capture() == authority } ?: return null
        retained[Key(target.route.mediaType, target.route.logicalMediaId)] = target
        return target
    }

    fun find(type: BrowseMediaType, id: String): ResolvedPlaybackTarget? {
        val authority = capture() ?: return null
        val key = Key(type, id)
        retained[key]?.let { if (it.authority == authority && it.isCurrent()) return it else retained.remove(key) }
        val state = cached()
        if (!authority.matchesCache(state.scope)) return null
        return retain(authority, DetailCache.resolve(state, MediaRouteArgs(type, id, null, BrowseSourceSurface.LibraryGrid)))
    }

    fun find(route: PlaybackRouteContract): ResolvedPlaybackTarget? =
        find(route.mediaType, route.logicalMediaId)?.takeIf { it.matches(route) }

    suspend fun resolve(type: BrowseMediaType, id: String): PlaybackAdmission<ResolvedPlaybackTarget> {
        if (type !in setOf(BrowseMediaType.Movie, BrowseMediaType.Episode) || runCatching { UUID.fromString(id) }.isFailure)
            return PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable)
        val authority = capture() ?: return PlaybackAdmission.Refused(PlaybackAdmissionFailure.AuthorityChanged)
        find(type, id)?.let { return PlaybackAdmission.Ready(it) }
        val route = authority.route
        val result = resolver.resolve(CollectionAuthority(authority.origin, route.identity.accountId,
            route.sessionKey, route.grantKey, route.epoch), CollectionMediaId(type.routeValue, id))
        coroutineContext.ensureActive() // Even an uncancellable metadata adapter cannot revive a discarded Load.
        if (capture() != authority) return PlaybackAdmission.Refused(PlaybackAdmissionFailure.AuthorityChanged)
        val failure = when (result) {
            is ApiResult.Success -> {
                val target = if (result.data.route.mediaType == type && result.data.route.mediaId == id) retain(authority, result.data) else null
                if (target != null)
                    return PlaybackAdmission.Ready(target)
                if (result.data is DetailLoadResult.Missing) PlaybackAdmissionFailure.TargetUnavailable else PlaybackAdmissionFailure.MetadataInvalid
            }
            is ApiResult.HttpError -> when (result.code) {
                401, 403 -> PlaybackAdmissionFailure.AuthorityChanged
                404 -> PlaybackAdmissionFailure.TargetUnavailable
                else -> PlaybackAdmissionFailure.MetadataUnavailable
            }
            is ApiResult.ParseError, ApiResult.EmptyBody -> PlaybackAdmissionFailure.MetadataInvalid
            is ApiResult.NetworkError, is ApiResult.ServerError -> PlaybackAdmissionFailure.MetadataUnavailable
        }
        return PlaybackAdmission.Refused(failure)
    }

    /** The live-remote wire identifies a video UUID without its movie/episode kind. Probe only on absence. */
    suspend fun resolveVideo(id: String): PlaybackAdmission<ResolvedPlaybackTarget> {
        for (type in listOf(BrowseMediaType.Movie, BrowseMediaType.Episode)) find(type, id)?.let { return PlaybackAdmission.Ready(it) }
        val movie = resolve(BrowseMediaType.Movie, id)
        return if (movie is PlaybackAdmission.Refused && movie.failure == PlaybackAdmissionFailure.TargetUnavailable)
            resolve(BrowseMediaType.Episode, id) else movie
    }
}
