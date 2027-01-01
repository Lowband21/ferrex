package com.ferrex.android.core.browse

import com.ferrex.connectivity.*
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.presentation.core.CatalogVisit
import com.ferrex.presentation.ffi.CatalogNavigationHandle
import com.ferrex.presentation.ffi.CatalogProgressHandle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean

internal sealed interface CatalogCommand {
    data object Refresh : CatalogCommand
    data object ResumeQueue : CatalogCommand
    data object MoveQueue : CatalogCommand
    data object Back : CatalogCommand
    data object Next : CatalogCommand
    data object Previous : CatalogCommand
    data object Scan : CatalogCommand
    data object Inspect : CatalogCommand
    data object Check : CatalogCommand
    data class Folders(val parent: String) : CatalogCommand
    data class Create(val name: String, val roots: List<String>) : CatalogCommand
    data class Find(val username: String) : CatalogCommand
    data class Share(val account: CatalogRecipient) : CatalogCommand
    data class Go(val route: CatalogRoute, val preset: String? = null) : CatalogCommand
    data class Browse(val view: String, val search: String) : CatalogCommand
    data class Play(val replay: Boolean, val startMs: Long? = null) : CatalogCommand
    data class Order(val scheme: String) : CatalogCommand
    data class Room(val room: MusicRoom, val action: RoomAction, val destination: MusicRoom? = null) : CatalogCommand
    data object EpisodeTitles : CatalogCommand
    data class ChooseOrder(val scheme: String) : CatalogCommand
    data class Playlist(val list: CatalogPlaylist, val entry: String?) : CatalogCommand
    data class EditViewer(val favorite: Boolean, val rating: UByte, val lyricOffsetMs: Int, val dialogue: String?) : CatalogCommand
    data class Step(val previous: Boolean = false, val automatic: Boolean = false,
                    val slot: ULong? = null, val alternate: String? = null, val clock: Long = 0,
                    val reading: CatalogLyricSelection? = null) : CatalogCommand
    data object UndoQueue : CatalogCommand
    data class QueuePage(val offset: UInt?) : CatalogCommand
    data class PlayNext(val number: ULong) : CatalogCommand
    data class SkipThemes(val enabled: Boolean) : CatalogCommand
    data class Sleep(val minutes: UInt?) : CatalogCommand
    data object Shuffle : CatalogCommand
    data object Repeat : CatalogCommand
    data class Remove(val slot: ULong) : CatalogCommand
    data class Earlier(val slot: ULong, val before: ULong) : CatalogCommand
}

internal enum class CatalogNoticeKind { Confirmation, Warning, FailedAction }

/** No fields from this view state go into the saved shell or disk cache. */
internal data class CatalogScreen(
    val visit: CatalogVisit,
    val controls: CatalogControls? = null,
    val libraries: List<CatalogFolder> = emptyList(),
    val page: CatalogPage? = null,
    val detail: CatalogDetail? = null,
    val sources: List<CatalogSource> = emptyList(),
    val people: List<CatalogRecipient> = emptyList(),
    val parent: String = "",
    val query: String = "",
    val preset: String? = null,
    val audioKbps: UShort? = null,
    val leveling: Int = 0,
    val shelf: String = "library",
    val search: String = "",
    val more: Boolean = false,
    val earlier: Boolean = false,
    val busy: Boolean = false,
    val notice: String? = null,
    val noticeKind: CatalogNoticeKind = CatalogNoticeKind.FailedAction,
    val playback: CatalogStream? = null,
    val order: CatalogWindow? = null,
) {
    val personalLibraries: List<CatalogFolder> get() = if (controls == null) emptyList() else
        libraries.filter { it.enabled && it.isPrivate && it.family == "personal_videos" }
    val browseLibraries get() = personalLibraries + libraries.filter {
        it.enabled && !it.isPrivate && it.family in setOf("music", "mixed_video")
    }

    // Both directories can arrive independently. Do not replace an indexed
    // library while the movie and series caches are still coming up.
    val firstRegularLibrary: CatalogFolder? get() {
        if (visit.route != CatalogRoute.Libraries || busy || playback != null ||
            libraries.any { it.enabled && it.family in setOf("movies", "tvshows", "series") }) return null
        return browseLibraries.firstOrNull { !it.isPrivate }
    }
    val trackRows: Boolean get() {
        if (selected?.family != "music") return false
        val scheme = (visit.route as? CatalogRoute.Children)?.scheme ?: shelf
        val rows = page?.titles ?: return false
        return (scheme == "album" || scheme == "songs") &&
            rows.isNotEmpty() && rows.all { it.kind == "music.recording" }
    }

    val trim: Float get() {
        val media = detail?.media ?: return 1f
        if (media.video || selected?.family != "music") return 1f
        return when (leveling) {
            1 -> media.trackLevel.toInt() / 65535f
            2 -> media.albumLevel.toInt() / 65535f
            else -> 1f
        }
    }
    val shelves get() = when (selected?.family) {
        "music" -> listOf("library", "albums", "artists", "songs", "genres", "folders", "videos", "favorites", "resume", "recent", "top", "rated", "unplayed",
            "composers", "works", "conductors", "performers", "labels", "years", "codecs")
        "mixed_video" -> listOf("library", "series", "franchises", "films", "episodes", "resume", "favorites", "recent", "unplayed", "rated",
            "genres", "studios", "premieres", "formats", "staff", "cast", "years", "languages", "subtitles")
        else -> emptyList()
    }
    // Existing Films and Series keep their one library picker entry and normal cache.
    fun animeProfile(id: String?): CatalogFolder? = libraries.singleOrNull {
        it.id == id && it.enabled && !it.isPrivate && it.family in setOf("movies", "tvshows") &&
            it.id in controls?.animeProfiles.orEmpty()
    }
    val profileVideo get() = animeProfile(selected?.id) != null
    val seriesOrders get() = selected?.family == "tvshows"

    val selected: CatalogFolder? get() {
        val id = when (val route = visit.route) {
            is CatalogRoute.Titles -> route.library
            is CatalogRoute.Children -> route.library
            is CatalogRoute.Detail -> route.library
            is CatalogRoute.Playing -> route.library
            is CatalogRoute.Sharing -> route.library
            else -> return null
        }
        return browseLibraries.singleOrNull { it.id == id } ?: animeProfile(id)
    }
    val managed get() = personalLibraries.filter { it.id in controls?.owned.orEmpty() }
    override fun toString() = "CatalogScreen"
}

internal data class PreparedRecording(
    val visit: CatalogVisit, val from: ULong, val slot: CatalogSlot,
    val detail: CatalogDetail, val stream: CatalogStream,
)

/** A decoder consumes the same bounded byte ranges and progress API,
 * whether the current authority is an online lease or a saved device grant. */
internal interface CatalogInput {
    val playback: CatalogPlayback
    val length: Long
    val type: String
    val replay: Boolean
    val startMs: Long?
    fun current(): Boolean
    val textTracks: List<CatalogText> get() = emptyList()
    fun textFile(track: CatalogText): ByteArray = throw CatalogFailure()
    fun chunk(first: Long, last: Long): CatalogChunk
    suspend fun confirm(): Boolean
    fun stop()
    fun finished()
    fun discontinuity()
    fun observe(ms: Long)
    suspend fun save(flush: Boolean, retry: Boolean = false): Boolean
}

internal class CatalogStream(
    val network: CatalogNetwork,
    val plan: CatalogPlanHandle,
    override val playback: CatalogPlayback,
    override val replay: Boolean,
    override val length: Long,
    override val type: String,
    private val leaseExpiresMs: Long,
    verifiedAt: Long,
    override val startMs: Long? = null,
    private val playingOrder: CatalogLineupHandle? = null,
    override val textTracks: List<CatalogText> = emptyList(),
    val partyVisit: Any? = null,
) : CatalogInput {
    fun deviceStation(): String? {
        if (!current() || partyVisit != null) return null
        return playingOrder?.deviceStation(network.grant, plan)
    }
    fun videoTarget(): com.ferrex.remote.core.PartyTarget? {
        if (!current() || !playback.video && partyVisit == null) return null
        val target = runCatching { plan.partySelection(network.grant) }.getOrNull() ?: return null
        return com.ferrex.remote.core.PartyTarget(target.item, target.file, target.episode)
    }
    private val publication = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val recording = AtomicBoolean(false)
    private var lastCheck = 0L

    // The shared queue coalesces edits. A stalled queue write must never
    // hold up audio, the delivery probe or the verified play-count writer.
    private fun recordOrder() {
        val order = playingOrder ?: return
        val now = android.os.SystemClock.elapsedRealtime()
        if (now - lastCheck < 1000 || !recording.compareAndSet(false, true)) return
        lastCheck = now
        publication.launch {
            try {
                val request = order.remember(network.grant, plan) ?: return@launch
                if (current()) network.send(request).next?.let { if (current()) network.send(it) }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { /* A later progress tick retries the same live order. */ }
            finally { recording.set(false) }
        }
    }

    override fun textFile(track: CatalogText): ByteArray {
        if (!current() || track !in textTracks) throw CatalogFailure(403)
        return network.textFile(plan, playback.part, track.id)
    }

    override fun chunk(first:Long,last:Long) = network.range(plan,playback.part,first,last)
    private val valid = AtomicBoolean(true)
    private val journal = CatalogProgressHandle(playback.revision, playback.durationMs, playback.resumeMs)
    private val sending = Mutex()
    // The loader, player, writer and remote share a deadline, including
    // across device sleep or a delayed foreground callback.
    @Volatile private var lastVerified = verifiedAt
    override fun current() = valid.get() && System.currentTimeMillis() < leaseExpiresMs &&
        android.os.SystemClock.elapsedRealtime() - lastVerified in 0L until 7_000L && network.current()

    override suspend fun confirm(): Boolean {
        if (!current()) return false
        val start = android.os.SystemClock.elapsedRealtime()
        val probe = network.check(plan, playback.part)
        if (!current() || probe.length != length || probe.type != type || probe.leaseExpiresMs != leaseExpiresMs) return false
        lastVerified = start
        return current()
    }
    override fun stop() { valid.set(false); publication.cancel() }
    override fun finished() { if (current()) journal.finish() }
    override fun discontinuity() = journal.discontinuity()
    override fun observe(ms: Long) {
        if (ms >= 0 && current()) {
            journal.rendered(ms.toULong(), (android.os.SystemClock.elapsedRealtimeNanos() / 1_000).toULong())
            recordOrder()
        }
    }

    /** A periodic save and the final flush share one writer. A lost response
     * retains the command UUID. A conflicting position is never overwritten. */
    override suspend fun save(flush: Boolean, retry: Boolean): Boolean = sending.withLock {
        if (!current()) throw CatalogFailure(403)
        val next = if (retry) journal.retry() else journal.prepare(UUID.randomUUID().toString(),
            (System.nanoTime() / 1000).toULong(), flush)
        if (next == null) return@withLock !flush || !journal.unsettled()
        try {
            val result = plan.checkpoint(network.grant, next.operationId, next.expectedRevision, next.sourceMs, next.finished, next.playedMs)
                .use { network.send(it) }
            val ack = (result.value as CatalogValue.Receipt).receipt
            if (!current() || !journal.acknowledge(ack.operationId, ack.revision)) throw CatalogFailure(409)
            true
        } catch (cancelled: CancellationException) {
            journal.failed(next.operationId)
            throw cancelled
        } catch (error: Exception) {
            journal.failed(next.operationId)
            if (error is CatalogFailure && (error.expired || error.status == 409)) throw error
            false
        }
    }
}

/** Called from the main dispatcher. Shared navigation checks each visit, including
 * an identical detail reopened after Back. Replies cannot create authority. */
internal class CatalogBrowser(
    val network: CatalogNetwork,
    private val reverify: (String?) -> Unit,
    private val ordinary: suspend (ContentId, String, String?, () -> Boolean) -> Boolean,
    private val dismiss: () -> Unit,
) {
    var playlistParty: com.ferrex.android.core.remote.WatchParty? = null

    fun tunePlaylist(visit: CatalogVisit, list: CatalogPlaylist): Boolean {
        val party = playlistParty ?: return false
        val access = list.access ?: return false
        return party.tunePlaylist(access.station) {
            playlistParty === party && current(visit.serial) && state.value.selected?.id == list.library
        }
    }

    /** An indexed Series episode plays through the regular watch owner. */
    var seriesPlayer: (suspend (ContentId, String, String, Boolean, () -> Boolean) -> Boolean)? = null
    private val nav = CatalogNavigationHandle()
    private val grant = network.grant
    private val mutable = MutableStateFlow(CatalogScreen(nav.visit()))
    val state = mutable.asStateFlow()
    private var lineup = CatalogLineupHandle()
    private var savedPage: CatalogRoute? = null
    private var directory: CatalogSessionHandle? = null
    private var next: CatalogRequestHandle? = null
    private val pages = mutableListOf<CatalogRequestHandle>()
    private var closed = false
    private var managing = false

    /** Switch the ordinary picker without leaving any title, grant editor
     * or outstanding open from the previous selection behind. */
    fun deselect() {
        if (closed || state.value.playback != null) return
        val old = state.value
        pages.clear()
        managing = false
        next = null
        lineup = CatalogLineupHandle()
        mutable.value = CatalogScreen(nav.reset(), old.controls, old.libraries)
    }

    suspend fun select(folder: CatalogFolder, albumsFirst: Boolean = false) {
        if (!network.current() || closed || (folder !in state.value.browseLibraries && folder != state.value.animeProfile(folder.id)) || state.value.playback != null) return
        deselect()
        if (albumsFirst && folder.family == "music") mutable.value = state.value.copy(shelf = "albums")
        act(nav.visit(), CatalogCommand.Go(CatalogRoute.Titles(folder.id)))
    }

    /** Administration reads management controls without fetching titles. */
    fun manage(folder: CatalogFolder): Boolean {
        if (!network.current() || closed || folder !in state.value.managed || state.value.playback != null) return false
        deselect()
        val visit = nav.push(nav.visit().serial, CatalogRoute.Titles(folder.id)) ?: return false
        managing = true
        mutable.value = state.value.copy(visit = visit)
        return true
    }

    suspend fun show(shown: CatalogVisit, title: CatalogTitle, play: Boolean) {
        val old = state.value
        if (shown != old.visit || old.busy || title !in old.page?.titles.orEmpty() ||
            old.selected?.id != title.target.library) return
        lineup = CatalogLineupHandle()
        val titles = old.page?.titles.orEmpty()
        if (old.shelves.isNotEmpty() && (shown.route is CatalogRoute.Children || old.shelf == "songs") &&
            lineup.insert(titles, false)) {
            lineup.choose((titles.indexOf(title) + 1).toULong())
        }
        val route = CatalogRoute.Detail(title.target.library, title.target.item)
        act(shown, CatalogCommand.Go(route))
        val detail = state.value
        if (play && detail.visit.serial == shown.serial + 1uL && detail.visit.route == route &&
            detail.detail?.summary?.target == title.target && detail.detail.summary.available &&
            detail.detail.choices.any { it.playable }) act(detail.visit, CatalogCommand.Play(title.kind == "music.recording" && detail.detail.media?.video != true))
    }

    fun close() {
        seriesPlayer = null
        closed = true
        clear()
    }
    private fun clear(notice: String? = null, kind: CatalogNoticeKind = CatalogNoticeKind.Warning) {
        mutable.value.playback?.stop()
        mutable.value = CatalogScreen(nav.reset(), notice = notice, noticeKind = kind)
        directory = null
        lineup = CatalogLineupHandle()
        managing = false
        pages.clear()
        next = null
    }
    fun revoke(kind: CatalogNoticeKind = CatalogNoticeKind.Warning) {
        if (closed) return
        clear("Access changed or playback is no longer available. Refresh to check your libraries.", kind)
        if (network.current()) reverify(null)
    }
    private fun current(serial: ULong) = !closed && nav.visit().serial == serial && network.current()

    /** Keep the playing occurrence and queue. Only the signed-in viewer
     * can save this offset, using the revision that was on their screen. */
    suspend fun saveTiming(visit: CatalogVisit, playing: CatalogStream, offset: Int): Boolean {
        val session = directory ?: return false
        val detail = state.value.detail ?: return false
        val viewer = detail.media?.viewer ?: return false
        val target = detail.summary.target
        fun active() = current(visit.serial) && state.value.playback === playing && playing.current() &&
            state.value.detail?.summary?.target == target
        if (!active() || offset !in -30_000..30_000 || target.library != state.value.selected?.id ||
            detail.summary.kind != "music.recording" || detail.media?.lyrics == null) return false
        return try {
            val call = session.editViewer(target, viewer.revision, viewer.favorite, viewer.rating, offset, viewer.dialogue)
            val saved = (network.send(call).value as? CatalogValue.Detail)?.detail ?: return false
            if (!active() || saved.summary.target != target || saved.media?.viewer?.lyricOffsetMs != offset) return false
            mutable.value = state.value.copy(detail = saved)
            true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            if (active() && error is CatalogFailure && error.status in listOf(401, 403, 404, 410)) revoke()
            false
        }
    }

    suspend fun cover(visit: CatalogVisit, title: CatalogTitle): ByteArray? {
        val session = directory ?: return null
        if (!current(visit.serial) || title.coverPath == null) return null
        return try {
            network.cover(session, title).takeIf { current(visit.serial) }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            if (current(visit.serial) && error is CatalogFailure && error.status in listOf(401, 403)) revoke()
            null
        }
    }

    suspend fun discover(query: String?): List<CatalogShelf> {
        val session = directory ?: return emptyList()
        if (!network.current() || closed) return emptyList()
        try {
            val result = network.send(session.discover(query))
            if (!network.current() || closed) return emptyList()
            return (result.value as? CatalogValue.Shelves)?.rows ?: throw CatalogFailure()
        } catch (error: CatalogFailure) {
            if (error.expired && network.current() && !closed) revoke()
            throw error
        }
    }

    suspend fun collectionTitle(member: com.ferrex.android.core.collections.CollectionMember): CatalogTitle? {
        val key = member.catalog ?: return null
        val session = directory ?: return null
        if (!network.current() || closed || state.value.browseLibraries.none { it.id == key.library && it.family == "mixed_video" }) return null
        return try {
            val request = session.collectionVideo(member.mediaId.kind, member.mediaId.id)
            val answer = network.send(request).value as? CatalogValue.Detail
            answer?.detail?.summary?.takeIf {
                network.current() && !closed && it.target.library == key.library && it.target.item == key.item
            }
        } catch (error: kotlinx.coroutines.CancellationException) {
            throw error
        } catch (error: Exception) {
            if (error is CatalogFailure && error.expired && network.current() && !closed) revoke()
            null
        }
    }

    suspend fun reveal(title: CatalogTitle, play: Boolean = false) {
        val target = title.target
        val screen = state.value
        if (!network.current() || closed || screen.playback != null || screen.browseLibraries.none {
                !it.isPrivate && it.id == target.library
            }) return
        deselect()
        val visit = nav.push(nav.visit().serial, CatalogRoute.Titles(target.library)) ?: return
        mutable.value = state.value.copy(visit = visit)
        val route = CatalogRoute.Detail(target.library, target.item)
        act(visit, CatalogCommand.Go(route))
        val loaded = state.value
        if (play && loaded.visit.serial == visit.serial + 1uL && loaded.visit.route == route &&
            loaded.detail?.summary?.target == target && loaded.detail.choices.any { it.playable }) {
            act(loaded.visit, CatalogCommand.Play(false))
        }
    }

    suspend fun start() {
        if (nav.visit().route == CatalogRoute.Libraries) act(nav.visit(), CatalogCommand.Refresh, background = true)
    }

    /** A guest receives a cut identifier. Resolve it against our own directory,
     * open a separate lease and pin both the room occurrence and the UI visit. */
    fun listeningDirectory(): CatalogBrowser? {
        val snapshot = state.value
        if (!current(snapshot.visit.serial)) return null
        val session = directory ?: return null
        return CatalogBrowser(network, {}, { _, _, _, _ -> false }, {}).also {
            it.directory = session
            it.mutable.value = CatalogScreen(it.nav.visit(), snapshot.controls, snapshot.libraries,
                audioKbps = snapshot.audioKbps, leveling = snapshot.leveling)
        }
    }

    suspend fun openForParty(
        target: com.ferrex.remote.core.PartyTarget, ticket: Any,
        position: () -> Long?, wanted: () -> Boolean,
        programme: com.ferrex.remote.core.PartyProgramme? = null,
    ): Boolean {
        val session = directory ?: return false
        val old = state.value
        val serial = old.visit.serial
        fun active() = current(serial) && wanted() && state.value.playback == null
        if (!active() || managing || old.busy) return false
        val link = programme?.live
        val group = link?.playlist
        val lookup = if (group != null) session.detail(CatalogTarget(group.library, target.item))
            else session.selectedVideo(target.item, target.file, target.episode)
        val detail = (network.send(lookup).value
                as? CatalogValue.Detail)?.detail ?: return false
        if (!active()) return false
        val found = detail.summary.target
        val family = if (group != null) "music" else "mixed_video"
        if (old.browseLibraries.none { it.id == found.library && it.family == family }) return false
        val open = if (group != null) session.playInGroup(detail, requireNotNull(link).channel, programme?.occurrence ?: return false,
            group.rendition, target.file) else session.play(detail, null)
        val original = (network.send(open).value as? CatalogValue.Opened)?.plan ?: return false
        if (!active()) return false
        val plan = if (group != null && !original.playback(grant).video)
            old.audioKbps?.let { original.listeningAt(grant, it) } ?: original
        else original
        if (!active() || plan.summary(grant).target != found) return false
        val selected = plan.partySelection(grant)
        if (selected.item != target.item || selected.file != target.file || selected.episode != target.episode) return false
        val playback = plan.playback(grant)
        if (!playback.video && group == null) return false
        if (playback.audioKbps != null) {
            network.warm(plan, playback.part)
            if (!active()) return false
        }
        val tracks = if (playback.video) network.textTracks(plan, playback.part) else emptyList()
        if (!active()) return false
        val verified = android.os.SystemClock.elapsedRealtime()
        val check = network.check(plan, playback.part)
        val at = position() ?: return false
        if (!active() || at < 0 || playback.durationMs?.let { at.toULong() >= it } == true) return false
        val stream = CatalogStream(network, plan, playback, true, check.length, check.type,
            check.leaseExpiresMs ?: return false, verified, at, textTracks = tracks, partyVisit = ticket)
        if (!stream.current()) { stream.stop(); return false }
        deselect()
        val titles = nav.push(nav.visit().serial, CatalogRoute.Titles(found.library))
        val info = titles?.let { nav.push(it.serial, CatalogRoute.Detail(found.library, found.item)) }
        val playing = info?.let { nav.push(it.serial, CatalogRoute.Playing(found.library, found.item)) }
        if (playing == null) { stream.stop(); deselect(); return false }
        mutable.value = state.value.copy(visit = playing, detail = detail, playback = stream,
            audioKbps = old.audioKbps, leveling = old.leveling)
        return true
    }

    /** One speculative open, with no navigation, history entry or queue edit.
     * A repeated target needs the first play's position receipt before opening. */
    suspend fun prepareRecording(): PreparedRecording? {
        val session = directory ?: return null
        val old = state.value
        val detail = old.detail ?: return null
        val media = detail.media ?: return null
        val from = old.order?.current ?: return null
        val next = lineup.upcoming() ?: return null
        if (old.playback?.current() != true || old.selected?.family != "music" || media.video ||
            media.sampleRate == null || media.channels == null || next.title.target == detail.summary.target) return null
        val reply = network.send(session.detail(next.title.target))
        if (!current(old.visit.serial)) return null
        val found = (reply.value as? CatalogValue.Detail)?.detail ?: return null
        val tags = found.media ?: return null
        if (tags.video || found.summary.kind != "music.recording" || found.summary.target != next.title.target ||
            tags.sampleRate != media.sampleRate || tags.channels != media.channels) return null
        val open = network.send(lineup.playFromQueue(session, found))
        if (!current(old.visit.serial)) return null
        val original = (open.value as? CatalogValue.Opened)?.plan ?: return null
        val plan = old.audioKbps?.let { original.listeningAt(grant, it) } ?: original
        if (plan.summary(grant).target != next.title.target) return null
        val playback = plan.playback(grant)
        if (playback.video) return null
        val verifiedAt = android.os.SystemClock.elapsedRealtime()
        val check = network.check(plan, playback.part)
        if (!current(old.visit.serial) || lineup.upcoming()?.number != next.number) return null
        val stream = CatalogStream(network, plan, playback, true, check.length, check.type,
            check.leaseExpiresMs ?: return null, verifiedAt, 0, lineup.takeIf { old.controls?.resumeQueue == true })
        return if (stream.current()) PreparedRecording(old.visit, from, next, found, stream) else null
    }

    /** Only the media engine's actual transition can consume this occurrence. */
    fun commitRecording(next: PreparedRecording): Boolean {
        val old = state.value
        if (old.visit != next.visit || !current(old.visit.serial) ||
            old.playback?.current() != true || !next.stream.current() ||
            !lineup.commitUpcoming(next.from, next.slot.number)) return false
        val prior = nav.back(old.visit.serial) ?: return false
        val parent = nav.back(prior.serial) ?: return false
        val target = next.slot.title.target
        val detail = nav.push(parent.serial, CatalogRoute.Detail(target.library, target.item)) ?: return false
        val playing = nav.push(detail.serial, CatalogRoute.Playing(target.library, target.item)) ?: return false
        mutable.value = old.copy(visit = playing, playback = next.stream, detail = next.detail, order = window())
        return true
    }

    fun selectLeveling(visit: CatalogVisit, mode: Int) {
        val old = state.value
        if (current(visit.serial) && old.visit == visit && !old.busy && old.playback == null &&
            old.selected?.family == "music" && mode in 0..2) {
            mutable.value = old.copy(leveling = mode)
        }
    }

    fun selectQuality(visit: CatalogVisit, kbps: UShort?) {
        val old = state.value
        if (current(visit.serial) && old.visit == visit && !old.busy && old.playback == null &&
            old.selected?.family == "music" && (kbps == null || kbps.toInt() in setOf(128, 256))) {
            mutable.value = old.copy(audioKbps = kbps)
        }
    }

    /** Retain the detail and navigation in this browser while the service
     * owns the decoder, queue, and position writer. */
    fun detachMusic(stream: CatalogStream): CatalogBrowser? {
        val old = state.value
        val detail = old.detail ?: return null
        if (!current(old.visit.serial) || old.playback !== stream || !stream.current() ||
            old.selected?.family != "music" || (stream.playback.video && stream.partyVisit == null) || detail.summary.kind != "music.recording") return null
        val output = CatalogBrowser(network, {}, { _, _, _, _ -> false }, {})
        val target = detail.summary.target
        val root = output.nav.push(output.nav.visit().serial, CatalogRoute.Titles(target.library)) ?: return null
        val title = output.nav.push(root.serial, CatalogRoute.Detail(target.library, target.item)) ?: return null
        val playing = output.nav.push(title.serial, CatalogRoute.Playing(target.library, target.item)) ?: return null
        val parent = nav.back(old.visit.serial) ?: return null
        output.lineup = lineup
        output.directory = directory
        output.mutable.value = old.copy(visit = playing, order = if (stream.partyVisit == null) window() else null)
        lineup = CatalogLineupHandle()
        mutable.value = old.copy(visit = parent, playback = null, order = null, busy = false)
        return output
    }

    /** A car may browse only this playing Music library. Keep its handles
     * separate from the current navigation and check the visit after I/O. */
    suspend fun carPage(
        view: String, parent: CatalogTarget?, next: CatalogRequestHandle?,
    ): Pair<List<CatalogTitle>, CatalogRequestHandle?> {
        val old = state.value
        val library = old.selected?.takeIf { it.family == "music" }?.id ?: throw CatalogFailure()
        val session = directory ?: throw CatalogFailure()
        if (old.playback?.current() != true || old.playback.playback.video || old.busy ||
            !current(old.visit.serial)) throw CatalogFailure()
        val call = next ?: if (parent == null) {
            if (view !in setOf("albums", "artists", "genres", "songs")) throw CatalogFailure()
            session.browse(library, view, "")
        } else {
            if (parent.library != library || view !in setOf("album", "albums", "songs")) throw CatalogFailure()
            session.children(parent, view)
        }
        val reply = network.send(call)
        if (!current(old.visit.serial) || !old.playback.current()) throw CatalogFailure()
        val titles = when (val value = reply.value) {
            is CatalogValue.Page -> value.page.titles
            is CatalogValue.Children -> value.children.page?.titles
            else -> null
        } ?: throw CatalogFailure()
        if (titles.any { it.target.library != library }) throw CatalogFailure()
        return titles to reply.next
    }

    suspend fun carSong(title: CatalogTitle): CatalogTitle? {
        val old = state.value
        if (old.selected?.family != "music" || old.selected?.id != title.target.library ||
            title.kind != "music.recording" || old.playback?.current() != true ||
            old.playback.playback.video || old.busy || !current(old.visit.serial)) return null
        val session = directory ?: return null
        val detail = (network.send(session.detail(title.target)).value as? CatalogValue.Detail)?.detail ?: return null
        return detail.summary.takeIf { current(old.visit.serial) && old.playback.current() && it.available &&
            it.target == title.target && it.revision == title.revision && it.kind == title.kind && detail.media?.video == false &&
            detail.choices.any { choice -> choice.playable } }
    }

    fun takeSleepPause(): Boolean {
        val old = state.value
        if (old.order?.sleepMinutes == null || !lineup.takeSleepPause()) return false
        mutable.value = old.copy(order = window())
        return true
    }

    private fun window(): CatalogWindow? = lineup.queuePage()

    private suspend fun playTarget(visit: CatalogVisit, target: CatalogTarget, position: Long?) {
        if (!current(visit.serial) || nav.visit() != visit) return
        val route = CatalogRoute.Detail(target.library, target.item)
        act(visit, CatalogCommand.Go(route))
        val detail = state.value
        if (detail.visit.route == route && detail.visit.serial == visit.serial + 1uL &&
            detail.detail?.summary?.target == target && detail.detail.choices.any { it.playable }) {
            act(detail.visit, CatalogCommand.Play(false, position))
        }
    }

    suspend fun playlists(
        visit: CatalogVisit, action: CatalogListAction, nextPage: CatalogRequestHandle? = null,
    ): Pair<CatalogPlaylists, CatalogRequestHandle?> {
        val session = directory ?: throw CatalogFailure()
        val library = state.value.selected?.id ?: throw CatalogFailure()
        if (!current(visit.serial) || state.value.shelves.isEmpty()) throw CatalogFailure()
        try {
            val result = network.send(nextPage ?: session.playlists(library, action))
            if (!current(visit.serial)) throw CatalogFailure()
            val page = (result.value as? CatalogValue.Playlists)?.page ?: throw CatalogFailure()
            if (page.library != library) throw CatalogFailure()
            return page to result.next
        } catch (error: CatalogFailure) {
            if (error.expired && current(visit.serial)) revoke()
            throw error
        }
    }

    fun queuedTitles(): List<CatalogTarget> {
        val count = lineup.window(0u, 0u).total.toInt()
        if (count !in 1..2048) return emptyList()
        return (0 until count step 100).flatMap { start ->
            lineup.window(start.toUInt(), 100u).rows.map { it.title.target }
        }
    }

    fun accepts(source: CatalogBrowser, detail: CatalogDetail): Boolean {
        val output = state.value
        return this !== source && network.binding == source.network.binding && network.current() &&
            source.network.current() && output.selected?.id == detail.summary.target.library &&
            output.selected?.family == "music" && output.playback?.current() == true &&
            source.state.value.detail == detail && !source.state.value.busy &&
            (detail.summary.kind == "music.recording" && detail.summary.available ||
                detail.orderings.any { it in setOf("album", "songs", "videos", "music_videos") })
    }

    fun insert(visit: CatalogVisit, rows: List<CatalogTitle>, next: Boolean): Boolean {
        val old = state.value
        if (old.visit != visit || old.playback?.current() != true || old.selected?.family != "music" ||
            rows.any { it.target.library != old.selected?.id || it.kind != "music.recording" }) return false
        if (old.order == null && !lineup.insert(listOf(old.detail?.summary ?: return false), false)) return false
        if (!lineup.enqueue(rows, next)) return false
        mutable.value = old.copy(order = window())
        return true
    }

    suspend fun addToQueue(shown: CatalogVisit, insert: (List<CatalogTitle>) -> Boolean) {
        val session = directory ?: return
        val old = state.value
        val detail = old.detail ?: return
        if (old.visit != shown || !current(shown.serial) || old.busy || old.playback != null ||
            old.selected?.family != "music") return
        val visit = nav.refresh()
        mutable.value = old.copy(visit = visit, busy = true, notice = null)
        try {
            val rows = mutableListOf<CatalogTitle>()
            if (detail.summary.kind == "music.recording") rows.add(detail.summary)
            else {
                val scheme = listOf("album", "songs", "videos", "music_videos")
                    .firstOrNull { it in detail.orderings } ?: throw CatalogFailure()
                var request: CatalogRequestHandle? = session.children(detail.summary.target, scheme)
                while (request != null) {
                    val result = network.send(request)
                    if (!current(visit.serial)) return
                    val titles = (result.value as? CatalogValue.Children)?.children?.page?.titles ?: throw CatalogFailure()
                    if (titles.isEmpty() || rows.size + titles.size > 32_768) throw CatalogFailure()
                    rows.addAll(titles)
                    request = result.next
                }
            }
            if (!insert(rows)) throw CatalogFailure()
            mutable.value = old.copy(visit = visit, notice = "Added to queue", noticeKind = CatalogNoticeKind.Confirmation)
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) {
            if (!current(visit.serial)) return
            if (error is CatalogFailure && error.expired) revoke()
            else mutable.value = old.copy(visit = visit, notice = "Could not add to this queue. Check the current item.")
        }
    }

    private suspend fun resumeQueue(old: CatalogScreen, moving: Boolean = false) {
        val session = directory ?: return
        val library = old.selected?.id ?: return
        if (old.busy || old.playback != null || old.controls?.resumeQueue != true || old.shelves.isEmpty()) return
        val visit = nav.refresh()
        mutable.value = old.copy(visit = visit, busy = true, notice = null)
        try {
            var request = if (moving) session.moveQueue(library) else session.resumeQueue(library)
            while (current(visit.serial)) {
                val result = network.send(request)
                if (!current(visit.serial)) return
                val next = result.next
                if (next != null) { request = next; continue }
                if (result.value is CatalogValue.DeviceQueue) {
                    mutable.value = old.copy(visit = visit,
                        notice = "Open Devices to move the group, or choose Resume queue for your own copy.")
                    return
                }
                val response = result.value as? CatalogValue.Queue ?: throw CatalogFailure()
                val order = response.lineup
                if (order == null) {
                    mutable.value = old.copy(visit = visit, notice = "No unfinished queue in this library.")
                    return
                }
                val index = order.window(0u, 0u).index
                val target = order.window(index, 1u).rows.single().title.target
                lineup = order
                mutable.value = state.value.copy(busy = false, order = window())
                playTarget(visit, target, response.positionMs?.toLong() ?: 0L)
                return
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) {
            if (!current(visit.serial)) return
            if (error is CatalogFailure && error.expired) revoke()
            else mutable.value = old.copy(visit = visit, notice = "Could not resume the queue. Please refresh and retry.")
        }
    }

    private suspend fun startOrder(
        old: CatalogScreen, scheme: String, playlist: CatalogCommand.Playlist? = null,
    ) {
        val session = directory ?: return
        if (old.busy || old.playback != null || old.shelves.isEmpty()) return
        val radio = playlist == null && scheme == "radio" && old.detail?.summary?.kind?.startsWith("music.") == true
        if (!radio && playlist == null && scheme !in old.detail?.orderings.orEmpty()) return
        if (playlist != null && playlist.list.library != old.selected?.id) return
        val visit = nav.refresh()
        mutable.value = old.copy(visit = visit, busy = true, notice = null)
        val list = CatalogLineupHandle()
        try {
            var cursor: CatalogRequestHandle? = if (radio) {
                val seed = requireNotNull(old.detail).summary.target
                session.browse(seed.library, "radio", seed.item)
            } else if (playlist == null) {
                session.children(requireNotNull(old.detail).summary.target, scheme)
            } else session.playlists(playlist.list.library, CatalogListAction.Read(playlist.list))
            if (playlist != null) list.usePlaylist(playlist.list)
            var number = 0uL
            var start: ULong? = null
            while (cursor != null) {
                val answer = network.send(cursor)
                if (!current(visit.serial)) return
                val titles = if (radio) {
                    (answer.value as? CatalogValue.Page)?.page?.titles ?: throw CatalogFailure()
                } else if (playlist == null) {
                    (answer.value as? CatalogValue.Children)?.children?.page?.titles ?: throw CatalogFailure()
                } else {
                    val page = (answer.value as? CatalogValue.Playlists)?.page ?: throw CatalogFailure()
                    page.entries.map { entry ->
                        number += 1uL
                        if (playlist.entry == entry.id) start = number
                        entry.title
                    }
                }
                if (!list.insert(titles, false)) throw CatalogFailure()
                cursor = answer.next
            }
            val first = list.window(0u, 1u).rows.firstOrNull()?.title
            val target = if (playlist?.entry != null) {
                list.choose(start ?: throw CatalogFailure()) ?: throw CatalogFailure()
            } else first?.takeIf { it.available }?.target ?: list.advance(false, false) ?: throw CatalogFailure()
            lineup = list
            mutable.value = state.value.copy(busy = false, order = window())
            playTarget(visit, target, if (first?.kind == "music.recording") 0 else null)
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (error: Exception) {
            if (!current(visit.serial)) return
            if (error is CatalogFailure && error.expired) revoke()
            else mutable.value = old.copy(visit = visit, notice = "Could not load this order. Refresh and try again.")
        }
    }

    // Called only after the old player has drained its position writer.
    private suspend fun step(old: CatalogScreen, step: CatalogCommand.Step) {
        val stream = old.playback ?: return
        val detail = old.detail ?: return
        if (old.busy || !stream.current() || old.shelves.isEmpty()) return
        var start: Long? = if (detail.summary.kind == "music.recording") 0 else null
        val target = when {
            step.alternate != null -> {
                val link = detail.media?.related?.firstOrNull { it.item == step.alternate } ?: return
                start = lineup.switchTime(stream.plan, detail.summary.target, link, step.clock.coerceAtLeast(0).toULong(), step.reading).toLong()
                CatalogTarget(detail.summary.target.library, link.item)
            }
            step.slot != null -> lineup.choose(step.slot)
            else -> lineup.advance(step.previous, step.automatic)
        }
        if (target == null) {
            if (step.automatic) act(old.visit, CatalogCommand.Back)
            return
        }
        val prior = nav.back(old.visit.serial) ?: return
        val parent = nav.back(prior.serial) ?: return
        stream.stop()
        mutable.value = old.copy(visit = parent, playback = null, detail = null, order = window())
        playTarget(parent, target, start)
    }

    // A missed periodic read can wait for the next tick under the same live grant.
    // Never suppress a refusal, a malformed response or a required reload after
    // the server has told us the displayed page changed.
    private suspend fun probe(request: CatalogRequestHandle): CatalogResult? = try {
        network.send(request)
    } catch (failure: CatalogFailure) {
        if (!failure.temporary || !network.current()) throw failure
        null
    }

    suspend fun act(shown: CatalogVisit, command: CatalogCommand, background: Boolean = false) {
        if (closed || shown != nav.visit()) return
        val failure = if (background || command == CatalogCommand.Check) CatalogNoticeKind.Warning else CatalogNoticeKind.FailedAction
        if (!network.current()) { revoke(failure); return }
        val old = state.value
        when (command) {
            CatalogCommand.ResumeQueue -> return resumeQueue(old)
            CatalogCommand.MoveQueue -> return resumeQueue(old, moving = true)
            is CatalogCommand.Order -> return startOrder(old, command.scheme)
            is CatalogCommand.Playlist -> return startOrder(old, "", command)
            is CatalogCommand.Step -> return step(old, command)
            is CatalogCommand.QueuePage -> {
                if (old.playback?.current() != true) return
                lineup.browseQueue(command.offset)
                mutable.value = old.copy(order = window())
                return
            }
            is CatalogCommand.SkipThemes -> {
                if (old.playback?.current() != true || old.detail?.summary?.kind != "tv.episode") return
                lineup.setSkipThemes(command.enabled)
                mutable.value = old.copy(order = window())
                return
            }
            CatalogCommand.Shuffle, CatalogCommand.Repeat, CatalogCommand.UndoQueue, is CatalogCommand.PlayNext,
            is CatalogCommand.Sleep, is CatalogCommand.Remove, is CatalogCommand.Earlier -> {
                if (old.playback?.current() != true) return
                when (command) {
                    CatalogCommand.Shuffle -> lineup.shuffle(kotlin.random.Random.nextLong().toULong())
                    CatalogCommand.Repeat -> lineup.cycle()
                    CatalogCommand.UndoQueue -> lineup.undo()
                    is CatalogCommand.PlayNext -> lineup.playNext(command.number)
                    is CatalogCommand.Sleep -> {
                        if (old.selected?.family != "music") return
                        lineup.setSleep(command.minutes)
                    }
                    is CatalogCommand.Remove -> lineup.remove(command.slot)
                    is CatalogCommand.Earlier -> lineup.moveBefore(command.slot, command.before)
                    else -> return
                }
                mutable.value = old.copy(order = window())
                return
            }
            else -> Unit
        }
        if (command is CatalogCommand.Browse && (shown.route !is CatalogRoute.Titles ||
            (command.view !in old.shelves && !(old.profileVideo && command.view == "library")) ||
            command.search.toByteArray().size > 256)) return
        if (command is CatalogCommand.Go && command.preset != null &&
            (command.route != CatalogRoute.Create || command.preset !in old.controls?.presets.orEmpty())) return
        val back = command == CatalogCommand.Back
        val checking = command == CatalogCommand.Check
        if (!back && (old.busy || old.playback != null)) return
        // Keep the editor on its current page. A probe must never discard
        // text input or repeat an in-flight creation or membership change.
        if (checking && (shown.route == CatalogRoute.Create || shown.route is CatalogRoute.Sharing)) {
            val read = pages.lastOrNull() ?: return
            try {
                probe(read)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (!closed && nav.visit() == shown) revoke()
            }
            return
        }
        if (back && shown.route == CatalogRoute.Libraries) {
            close()
            dismiss()
            return
        }
        val visit = when (command) {
            CatalogCommand.Back -> nav.back(shown.serial) ?: return
            is CatalogCommand.Go -> nav.push(shown.serial, command.route) ?: return
            // Keep the focused row and all controls interactive while polling.
            // Any user navigation retires this read, including a manual refresh.
            CatalogCommand.Check -> shown
            else -> nav.refresh()
        }
        val token = visit.serial
        val route = visit.route
        if (back) old.playback?.stop()
        var model = if (route != shown.route) CatalogScreen(visit, old.controls, old.libraries,
            audioKbps = old.audioKbps, leveling = old.leveling, shelf = old.shelf, search = old.search, preset = (command as? CatalogCommand.Go)?.preset)
            else old.copy(visit = visit, notice = if (checking) old.notice else null, noticeKind = if (checking) old.noticeKind else CatalogNoticeKind.FailedAction)
        if (!checking) mutable.value = model.copy(busy = true)
        try {
            if (command is CatalogCommand.Browse) {
                model = model.copy(shelf = command.view, search = command.search.trim(), page = null)
            }
            if (command is CatalogCommand.Folders) model = model.copy(parent = command.parent)
            if (command is CatalogCommand.Find) model = model.copy(query = command.username)
            val session = directory
            fun load(): CatalogRequestHandle = when (route) {
                CatalogRoute.Libraries -> CatalogRequestHandle.directory(grant)
                CatalogRoute.Create -> model.preset?.let { requireNotNull(session).sources(it, model.parent) }
                    ?: requireNotNull(session).folders(model.parent)
                is CatalogRoute.Children -> requireNotNull(session).children(CatalogTarget(route.library, route.parent), route.scheme)
                is CatalogRoute.Titles -> if (managing) CatalogRequestHandle.directory(grant)
                    else if (model.animeProfile(route.library) != null) {
                        val shelf = if (model.seriesOrders) "series" else "films"
                        requireNotNull(session).browse(route.library, shelf, model.search)
                    }
                    else if (model.shelves.isNotEmpty()) requireNotNull(session).browse(route.library, model.shelf, model.search)
                    else requireNotNull(session).page(route.library, 12u)
                is CatalogRoute.Sharing -> requireNotNull(session).people(route.library, model.query)
                is CatalogRoute.Detail -> requireNotNull(session).detail(CatalogTarget(route.library, route.item))
                is CatalogRoute.Playing -> throw CatalogFailure()
            }
            fun first() = load().also {
                if (route !is CatalogRoute.Detail) {
                    savedPage = route
                    pages.clear()
                    pages.add(it)
                }
            }
            val request = when (command) {
                CatalogCommand.Next -> requireNotNull(next).also { pages.add(it) }
                CatalogCommand.Previous -> { check(pages.size > 1); pages.removeAt(pages.lastIndex); pages.last() }
                CatalogCommand.Scan -> {
                    require(managing && model.selected?.let { it in model.managed } == true && model.controls?.scan == true)
                    requireNotNull(session).scan((route as CatalogRoute.Titles).library)
                }
                is CatalogCommand.Share -> {
                    require(managing && model.selected?.let { it in model.managed } == true && command.account in model.people)
                    requireNotNull(session).share((route as CatalogRoute.Sharing).library, command.account, !command.account.shared)
                }
                is CatalogCommand.Create -> {
                    require(route == CatalogRoute.Create)
                    model.preset?.let {
                        require(it in model.controls?.presets.orEmpty())
                        requireNotNull(session).add(it, command.name, command.roots)
                    } ?: run {
                        require(model.controls?.create == true)
                        requireNotNull(session).create(command.name, command.roots)
                    }
                }
                is CatalogCommand.Room -> {
                    val detail = requireNotNull(model.detail)
                    require(command.room in detail.media?.rooms.orEmpty())
                    val remote = requireNotNull(session)
                    val to = command.destination
                    if (to != null) {
                        require(command.action == RoomAction.TRANSFER && to in detail.media?.rooms.orEmpty())
                        remote.transferRoom(detail.summary.target, command.room, to)
                    } else {
                        remote.room(detail.summary.target, command.room, command.action)
                    }
                }
                CatalogCommand.EpisodeTitles -> {
                    val detail = requireNotNull(model.detail)
                    require(detail.summary.kind == "tv.series")
                    val viewer = requireNotNull(detail.media?.viewer)
                    requireNotNull(session).episodeTitles(detail.summary.target, viewer, !viewer.hideEpisodeTitles)
                }
                is CatalogCommand.ChooseOrder -> {
                    val detail = requireNotNull(model.detail)
                    require(command.scheme in detail.orderings && detail.summary.kind in setOf("tv.series", "tv.franchise"))
                    requireNotNull(session).chooseOrder(detail.summary.target, requireNotNull(detail.media?.viewer), command.scheme)
                }
                is CatalogCommand.EditViewer -> {
                    val detail = requireNotNull(model.detail)
                    val viewer = requireNotNull(detail.media?.viewer)
                    requireNotNull(session).editViewer(detail.summary.target, viewer.revision,
                        command.favorite, command.rating, command.lyricOffsetMs, command.dialogue)
                }
                is CatalogCommand.Play -> lineup.playFromQueue(requireNotNull(session), requireNotNull(model.detail))
                CatalogCommand.Inspect -> null
                // Detail reads sit above the picker. Back revalidates the
                // exact grid page, including a non-initial cursor.
                CatalogCommand.Back -> if ((route is CatalogRoute.Titles || route is CatalogRoute.Children) &&
                    savedPage == route && pages.isNotEmpty()
                ) pages.last() else first()
                CatalogCommand.Check -> if ((route is CatalogRoute.Titles || route is CatalogRoute.Children) && model.page != null) {
                    val page = requireNotNull(model.page)
                    requireNotNull(session).changes(page.library, page.revision)
                } else load()
                else -> first()
            }
            var reply = request?.let {
                if (checking) probe(it) ?: return
                else network.send(it)
            }
            currentCoroutineContext().ensureActive()
            if (!current(token)) return
            var reload = false
            when (val value = reply?.value) {
                is CatalogValue.Managed -> when (val result = value.result) {
                    is CatalogManaged.Created -> {
                        clear("Created. Refreshing library access…", CatalogNoticeKind.Confirmation)
                        reverify(result.library)
                        return
                    }
                    is CatalogManaged.Scanned -> {
                        val report = result.report
                        val review = if (report.awaitingReview == 0uL) "" else " · ${report.awaitingReview} awaiting approval in Review"
                        model = model.copy(noticeKind = CatalogNoticeKind.Confirmation, notice = "Scan finished. ${report.published} changed · ${report.unchanged} unchanged · ${report.unavailable} unavailable · ${report.quarantined} skipped · ${report.warnings} warnings$review")
                        reload = true
                    }
                    is CatalogManaged.Shared -> {
                        model = model.copy(people = emptyList(), noticeKind = CatalogNoticeKind.Confirmation, notice = if (result.shared) "Access granted." else "Access revoked.")
                        reload = true
                    }
                    else -> Unit
                }
                is CatalogValue.Changes -> {
                    if (!value.changes.reset && value.changes.head == model.page?.revision) {
                        return
                    }
                    reload = true
                }
                else -> Unit
            }
            if (reload) {
                val read = load()
                reply = network.send(read)
                if (!current(token)) return
                pages.clear(); pages.add(read)
            }
            if (command is CatalogCommand.Play || command == CatalogCommand.Inspect) {
                val detail = requireNotNull(model.detail)
                val original = (reply?.value as? CatalogValue.Opened)?.plan
                val summary = original?.summary(grant)
                val plan = if (original != null && detail.summary.kind == "music.recording" &&
                    model.selected?.family == "music" && detail.media?.video == false) {
                    model.audioKbps?.let { original.listeningAt(grant, it) } ?: original
                } else original
                if (command is CatalogCommand.Play && summary?.target != detail.summary.target) throw CatalogFailure()
                if (plan != null && summary != null && !summary.filmTicket) {
                    val playback = plan.playback(grant)
                    if (playback.audioKbps != null) {
                        network.warm(plan, playback.part)
                        if (!current(token)) return
                    }
                    val textTracks = if (playback.video && model.selected?.family in setOf("music", "mixed_video")) {
                        network.textTracks(plan, playback.part)
                    } else emptyList()
                    if (!current(token)) return
                    val verifiedAt = android.os.SystemClock.elapsedRealtime()
                    val check = network.check(plan, playback.part)
                    if (!current(token)) return
                    val expiry = check.leaseExpiresMs ?: throw CatalogFailure(403)
                    if (expiry <= System.currentTimeMillis() ||
                        android.os.SystemClock.elapsedRealtime() - verifiedAt >= 7_000
                    ) throw CatalogFailure(403)
                    val move = lineup.claimMove(grant, plan)
                    val transferred = move?.let {
                        val answer = network.send(it).value as? CatalogValue.Queue ?: throw CatalogFailure()
                        answer.positionMs?.toLong() ?: throw CatalogFailure()
                    }
                    if (!current(token)) return
                    val target = summary.target
                    val playing = nav.push(token, CatalogRoute.Playing(target.library, target.item)) ?: return
                    val order = lineup.takeIf { model.controls?.resumeQueue == true && model.shelves.isNotEmpty() }
                    if (order != null && order.window(0u, 0u).total == 0u) order.insert(listOf(detail.summary), false)
                    val stream = CatalogStream(
                        network, plan, playback, (command as CatalogCommand.Play).replay,
                        check.length, check.type, expiry, verifiedAt,
                        (transferred ?: command.startMs)?.takeIf { ms -> playback.durationMs?.let { ms.toULong() < it } != false },
                        playingOrder = order, textTracks = textTracks,
                    )
                    mutable.value = model.copy(visit = playing, playback = stream, busy = false, order = window())
                } else {
                    val reference = requireNotNull(session).reference(grant, detail.summary)
                    val file = if (plan != null) {
                        require(summary?.partCount == 1u)
                        plan.parts(grant, 0u, 1u).single().asset
                    } else null
                    val player = seriesPlayer
                    if (model.seriesOrders && player != null && file != null && command is CatalogCommand.Play) {
                        require(detail.summary.kind == "tv.episode")
                        val started = player(reference, detail.summary.target.library, file, command.replay) { current(token) }
                        if (current(token)) mutable.value = if (started) model.copy(busy = false)
                            else model.copy(busy = false, noticeKind = failure, notice = "Episode changed or unavailable. Refresh and try again.")
                    } else if (ordinary(reference, detail.summary.target.library, file) { current(token) }) {
                        close()
                        dismiss()
                    } else if (current(token)) mutable.value = model.copy(busy = false, noticeKind = failure, notice = "Title unavailable. Refresh and try again.")
                }
                return
            }
            next = reply?.next
            model = when (val value = reply?.value) {
                is CatalogValue.Directory -> {
                    val controls = try { value.session.controls(grant) } catch (_: FeatureRequestException) { throw CatalogFailure(426) }
                    directory = value.session
                    model.copy(libraries = value.session.libraries(grant), controls = controls)
                }
                is CatalogValue.Children -> model.copy(page = requireNotNull(value.children.page))
                is CatalogValue.Page -> model.copy(page = value.page)
                is CatalogValue.Detail -> model.copy(detail = value.detail)
                is CatalogValue.Managed -> when (val result = value.result) {
                    is CatalogManaged.Folders -> model.copy(sources = result.entries, parent = result.parent)
                    is CatalogManaged.People -> model.copy(people = result.entries)
                    else -> throw CatalogFailure()
                }
                else -> throw CatalogFailure()
            }
            if (current(token)) {
                val updated = model.copy(more = next != null, earlier = pages.size > 1, busy = false)
                // A changed page retires old artwork requests and actions.
                if (updated != old) mutable.value = if (checking) updated.copy(visit = nav.refresh()) else updated
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            if (closed || nav.visit().serial != token) return
            when {
                !network.current() || error is CatalogFailure && error.expired -> revoke(failure)
                error is CatalogFailure && error.status == 426 -> clear()
                error is CatalogFailure && error.status == 409 -> {
                    clear("Library access or content changed. Refresh before trying again.", failure)
                    reverify(null)
                }
                command is CatalogCommand.Create && error is CatalogFailure &&
                    (error.status == null || error.status >= 500) -> {
                    clear("Creation was not confirmed. Check your libraries before trying again.", failure)
                    reverify(null)
                }
                error is FeatureRequestException -> mutable.value = model.copy(busy = false, noticeKind = failure, notice =
                    if (route == CatalogRoute.Create) "Check the name and choose separate folders." else "This action is not supported for this title.")
                else -> clear("The server could not confirm this request. Refresh to check the result.", failure)
            }
        }
    }
}

/** Preserve the ordinary watch ledger and planner. Never open a different
 * library or silently substitute another file for the reviewed rendition. */
internal suspend fun resolveCatalogViewing(
    resolver: com.ferrex.android.core.collections.CollectionOccurrenceResolver?,
    authority: com.ferrex.android.core.collections.CollectionAuthority,
    reference: ContentId,
    library: String,
    file: String?,
    current: () -> Boolean,
): com.ferrex.android.core.detail.DetailLoadResult? {
    if (!current()) return null
    val id = com.ferrex.android.core.collections.CollectionMediaId(reference.kind.name.lowercase(), reference.mediaId)
    val result = resolver?.resolve(authority, id)
    val detail = (result as? com.ferrex.android.core.api.ApiResult.Success)?.data ?: return null
    if (!current() || detail is com.ferrex.android.core.detail.DetailLoadResult.Missing ||
        detail.route.libraryId != library || detail.route.mediaId != id.id || detail.route.mediaType.routeValue != id.kind) return null
    if (file != null) {
        val resolved = when (detail) {
            is com.ferrex.android.core.detail.DetailLoadResult.Movie -> detail.detail.fileId
            is com.ferrex.android.core.detail.DetailLoadResult.Episode -> detail.detail.fileId
            else -> null
        }
        if (resolved != file) return null
    }
    return detail
}
