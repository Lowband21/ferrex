package com.ferrex.android.core.browse

import android.content.Context
import android.os.SystemClock
import com.ferrex.android.core.auth.EncryptedAuthStorage
import com.ferrex.android.core.playback.service.MusicOutput
import com.ferrex.connectivity.*
import com.ferrex.presentation.ffi.CatalogProgressHandle
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal data class DeviceCopies(
    val account: String = "", val generation: String = "",
    val entries: List<CatalogDownloadEntry> = emptyList(),
    val lists: List<CatalogLocalList> = emptyList(), val selected: String? = null,
    val page: Int = 0, val more: Boolean = false, val transferring: Boolean = false,
    val notice: String? = null, val percent: Int? = null,
    val limitGib: Int = 16, val reservedMib: ULong = 0uL,
    val limitsGib: List<UShort> = emptyList(),
) {
    override fun toString() = "DeviceCopies"
}

/** One open encrypted store per remembered login. A transfer may outlive
 * navigation. It never outlives sign-out or changes its authenticated host. */
internal object SavedMedia {
    private val worker = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val state = MutableStateFlow(DeviceCopies())
    val copies = state.asStateFlow()
    private val access = Mutex()
    private val refresh = Mutex()
    private val issuing = Any()
    private var epoch = 0L
    private var job: Job? = null
    @Volatile private var handle: CatalogStorageHandle? = null

    fun signedOut() {
        val old = synchronized(issuing) {
            epoch++
            job?.cancel()
            job = null
            val previous = handle
            handle = null
            state.value = DeviceCopies()
            previous
        } ?: return
        worker.launch {
            withContext(Dispatchers.Main.immediate) {
                MusicOutput.offline.value?.takeIf { it.input.value.store === old }?.let { MusicOutput.stop(it) }
            }
            runCatching { old.erase() }
            old.close()
        }
    }

    fun owns(storage: CatalogStorageHandle) = storage === handle

    private suspend fun acquire(
        context: Context, account: String, generation: String, server: String?, create: Boolean,
    ): CatalogStorageHandle? = access.withLock {
        val stamp = synchronized(issuing) { epoch }
        val record = EncryptedAuthStorage(context).downloads(generation, account, server, create) ?: return null
        try {
            handle?.let { current ->
                return current.takeIf { record.device == it.installation() && owns(it) }
            }
            val root = context.noBackupFilesDir.absolutePath
            val fresh = CatalogStorageHandle(root, record.secret, record.device, record.server, account,
                256uL * 1024uL * 1024uL * 1024uL)
            synchronized(issuing) {
                if (stamp != epoch) {
                    runCatching { fresh.erase() }
                    fresh.close()
                    return null
                }
                handle = fresh
                state.value = DeviceCopies(account, generation)
            }
            fresh
        } finally { record.secret.fill(0) }
    }

    private inline fun update(storage: CatalogStorageHandle, next: (DeviceCopies) -> DeviceCopies) {
        synchronized(issuing) {
            if (owns(storage)) state.value = next(state.value)
        }
    }

    private fun publish(storage: CatalogStorageHandle, page: Int = state.value.page, list: String? = state.value.selected) {
        val offset = page.coerceIn(0, 655) * 50
        val result = storage.page(list, offset.toUInt(), 51u)
        if (result.rows.isEmpty() && offset > 0) return publish(storage, 0, result.selected)
        update(storage) { it.copy(entries = result.rows.take(50), lists = result.lists,
            selected = result.selected, page = offset / 50, more = result.rows.size > 50,
            limitGib = (result.limitBytes shr 30).toInt(), limitsGib = result.limitsGib,
            reservedMib = (result.reservedBytes + 1_048_575uL) shr 20) }
    }

    fun page(number: Int, list: String? = state.value.selected) {
        val store = handle ?: return
        worker.launch { runCatching { publish(store, number, list) } }
    }

    fun changeLimit(copies: DeviceCopies, gib: UShort) {
        val store = handle ?: return
        if (copies.account != state.value.account || copies.generation != state.value.generation) return
        worker.launch {
            if (!owns(store) || state.value.transferring || gib !in state.value.limitsGib) return@launch
            try {
                store.setLimit(gib)
                publish(store)
                update(store) { it.copy(notice = "Download limit set to " + gib + " GiB.") }
            } catch (_: Exception) {
                update(store) { it.copy(notice = "Could not change the download limit. Check the space reserved for saved items.") }
            }
        }
    }

    fun removeList(id: String) {
        val store = handle ?: return
        worker.launch {
            try {
                if (state.value.transferring) return@launch
                store.removeList(id)
                publish(store, 0, null)
            } catch (_: Exception) { update(store) { it.copy(notice = "Could not remove list.") } }
        }
    }

    suspend fun order(copies: DeviceCopies, index: Int, key: String) = withContext(Dispatchers.IO) {
        val store = handle ?: return@withContext null
        if (copies.generation != state.value.generation || copies.account != state.value.account) return@withContext null
        runCatching { store.order(copies.selected, (copies.page * 50 + index).toUInt(), key) }.getOrNull()
    }

    private suspend fun current(store: CatalogStorageHandle, network: CatalogNetwork): CatalogSessionHandle {
        val grant = network.grant
        val directory = network.send(CatalogRequestHandle.directory(grant)).value as CatalogValue.Directory
        val session = directory.session
        val controls = session.controls(grant)
        val enabled = session.libraries(grant).filter {
            it.enabled && !it.isPrivate && (it.family == "music" || it.family == "mixed_video" ||
                (controls.profileDownloads && it.id in controls.animeProfiles))
        }
        store.reconcile(grant, enabled.map { it.id }, controls.offlineDays)
        if (!owns(store) || !network.current()) throw CatalogFailure(403)
        return session
    }

    suspend fun attach(context: Context, account: String, generation: String, network: CatalogNetwork?) =
        withContext(Dispatchers.IO) {
            val store = try {
                acquire(context.applicationContext, account, generation, network?.binding?.route?.identity?.serverId, false)
            } catch (_: Exception) { null } ?: return@withContext
            try {
                if (network != null) refresh.withLock {
                    val directory = current(store, network)
                    publish(store)
                    var deferred = false
                    while (owns(store) && network.current()) {
                        val event = store.pending() ?: break
                        val request = directory.synchronize(network.grant, event)
                        val report = try {
                            network.send(request)
                        } catch (failure: CatalogFailure) {
                            val code = failure.status ?: throw failure
                            if (!owns(store) || !network.current() || code !in 100..599) throw failure
                            store.deferUnavailable(event.operationId, code.toUShort())
                            deferred = true
                            continue
                        }
                        if (!owns(store) || !network.current()) throw CatalogFailure(403)
                        store.acknowledge((report.value as CatalogValue.Synced).receipt)
                    }
                    if (deferred) update(store) {
                        it.copy(notice = "Some plays are waiting for unavailable media. Reconnect to retry.")
                    }
                }
                publish(store)
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) {
                runCatching { publish(store) }
                update(store) { it.copy(notice = "Could not sync downloads. Reconnect to retry.") }
            }
        }

    fun cancel() = synchronized(issuing) { job?.cancel() }

    fun remove(key: String) {
        val store = handle ?: return
        worker.launch {
            try {
                if (state.value.transferring) return@launch
                store.remove(key)
                publish(store)
                update(store) { it.copy(notice = null) }
            } catch (_: Exception) { update(store) { it.copy(notice = "Could not remove download.") } }
        }
    }

    fun transfer(context: Context, network: CatalogNetwork, title: CatalogTitle?, kbps: UShort?, album: Boolean,
                 playlist: CatalogPlaylist? = null) {
        val identity = network.binding.route.identity
        val app = context.applicationContext
        synchronized(issuing) {
            if (job?.isCompleted == false || !network.current()) return
            job = worker.launch {
                val store = try {
                    acquire(app, identity.accountId, identity.loginGeneration, identity.serverId, true)
                } catch (_: Exception) { null }
                if (store == null) {
                    synchronized(issuing) {
                        if (network.current()) state.value = DeviceCopies(identity.accountId, identity.loginGeneration,
                            notice = "Cannot open secure storage on this device.")
                    }
                    return@launch
                }
                update(store) { it.copy(transferring = true, notice = "Preparing download…", percent = 0) }
                var notice = "Saved to this device."
                try {
                    val session = refresh.withLock { current(store, network) }
                    if (!album && playlist == null) saveOne(store, network, session, requireNotNull(title), kbps)
                    else {
                        val done = mutableMapOf<String, String>()
                        val order = mutableListOf<String>()
                        var page: CatalogRequestHandle? = if (playlist != null)
                            session.playlists(playlist.library, CatalogListAction.Read(playlist))
                        else session.children(requireNotNull(title).target, "album")
                        while (page != null) {
                            val result = network.send(page)
                            val tracks = if (playlist != null) {
                                (result.value as CatalogValue.Playlists).page.entries.map { it.title }
                            } else (result.value as CatalogValue.Children).children.page?.titles ?: throw CatalogFailure()
                            if (tracks.isEmpty()) throw CatalogFailure()
                            for (track in tracks) {
                                currentCoroutineContext().ensureActive()
                                if (order.size >= 32_768) throw CatalogFailure()
                                val key = done[track.target.item] ?: saveOne(store, network, session, track, kbps)
                                done[track.target.item] = key
                                order.add(key)
                            }
                            page = result.next
                        }
                        currentCoroutineContext().ensureActive()
                        if (playlist != null && owns(store) && network.current()) {
                            store.saveList(playlist.library, playlist.id, playlist.name, order, playlist.access?.recordListens != false)
                        }
                    }
                } catch (_: CancellationException) { notice = "Download paused. Resume from Downloads." }
                catch (_: Exception) { notice = "Download interrupted. Check access, free space and the download limit." }
                finally {
                    runCatching { publish(store) }
                    update(store) { it.copy(transferring = false, notice = notice, percent = null) }
                }
            }
        }
    }

    private suspend fun saveOne(store: CatalogStorageHandle, network: CatalogNetwork, session: CatalogSessionHandle,
                                title: CatalogTitle, kbps: UShort?): String {
        currentCoroutineContext().ensureActive()
        val grant = network.grant
        val detail = (network.send(session.detail(title.target)).value as CatalogValue.Detail).detail
        val initial = (network.send(session.forDownload(detail)).value as CatalogValue.Opened).plan
        val plan = if (kbps != null && title.kind == "music.recording" && detail.media?.video == false)
            initial.listeningAt(grant, kbps) else initial
        val play = plan.playback(grant)
        if (play.audioKbps != null) network.warm(plan, play.part)
        val request = session.download(grant, plan, detail, store.installation(), System.currentTimeMillis())
        val manifest = (network.send(request).value as CatalogValue.Download).copy
        val art = if (detail.summary.coverPath == null) null else runCatching { network.cover(session, detail.summary) }.getOrNull()
        currentCoroutineContext().ensureActive()
        if (!owns(store) || !network.current()) throw CatalogFailure()
        val saved = mutableListOf<CatalogSavedSubtitle>()
        if (play.video) {
            var remaining = 12 * 1024 * 1024
            for (track in network.textTracks(plan, play.part)) {
                currentCoroutineContext().ensureActive()
                if (!owns(store) || !network.current()) throw CatalogFailure()
                val body = try { runInterruptible(Dispatchers.IO) { network.textFile(plan, play.part, track.id) } }
                    catch (invalid: CatalogFailure) {
                        if (invalid.status == 401 || invalid.status == 403 || invalid.status == 410) throw invalid
                        continue
                    }
                if (body.isEmpty() || body.size > remaining) continue
                remaining -= body.size
                saved.add(CatalogSavedSubtitle(track.id, track.format, track.language, track.title,
                    track.preferred, track.forced, track.commentary, track.sdh,
                    body.decodeToString(throwOnInvalidSequence = true)))
            }
        }
        currentCoroutineContext().ensureActive()
        if (!owns(store) || !network.current()) throw CatalogFailure()
        val row = store.beginWithSubtitles(manifest, art, saved)
        publish(store)
        var offset = row.received.toLong()
        val total = row.byteLen.toLong()
        val block = store.blockSize().toLong()
        while (offset < total) {
            currentCoroutineContext().ensureActive()
            update(store) { it.copy(notice = title.title, percent = (offset * 100 / total).toInt()) }
            val last = minOf(total, offset + block) - 1
            val result = network.range(plan, play.part, offset, last)
            currentCoroutineContext().ensureActive()
            if (!owns(store) || !network.current() || result.length != total || result.type != manifest.mediaType ||
                result.bytes.size.toLong() != last - offset + 1) throw CatalogFailure()
            offset = store.append(row.key, manifest.permit, offset.toULong(), result.bytes).toLong()
        }
        return row.key
    }

    suspend fun open(step: CatalogLocalStep): SavedInput? = withContext(Dispatchers.IO) {
        val store = handle ?: return@withContext null
        try {
            val item = store.openItem(step)
            SavedInput(store, step, item, store.subtitles(step.key, item.permit)).takeIf { it.current() }
        } catch (_: Exception) {
            update(store) { it.copy(notice = "Copy unavailable. Renew or remove it when online.") }
            null
        }
    }
}

/** No network or redirect path exists for the local player. */
internal class SavedInput(
    val store: CatalogStorageHandle, private val step: CatalogLocalStep, val item: CatalogDownload,
    private val saved: List<CatalogSavedSubtitle> = emptyList(),
) : CatalogInput {
    val key get() = step.key
    override val textTracks = saved.map {
        CatalogText(it.id, it.format, it.language, it.title, it.preferred, it.forced, it.sdh, it.commentary)
    }
    override fun textFile(track: CatalogText): ByteArray {
        if (!current() || track !in textTracks) throw CatalogFailure(403)
        return saved.single { it.id == track.id }.contents.toByteArray()
    }
    private val active = AtomicBoolean(true)
    private val writing = Mutex()
    private val clock = CatalogProgressHandle(item.playback.revision, item.playback.durationMs, item.playback.resumeMs)
    private var lastSave = 0L
    private var settled = false
    override val playback = item.playback
    override val length = item.byteLen.toLong()
    override val type = item.mediaType
    override val replay = false
    override val startMs = item.playback.resumeMs?.toLong()
    override fun current() = active.get() && SavedMedia.owns(store) &&
        System.currentTimeMillis() < item.expiresMs && runCatching { store.valid(key, item.permit) }.getOrDefault(false)
    override suspend fun confirm() = current()
    override fun stop() { active.set(false) }
    override fun finished() { if (current()) clock.finish() }
    override fun discontinuity() = clock.discontinuity()
    override fun observe(ms: Long) {
        if (ms >= 0 && current()) clock.rendered(ms.toULong(), (SystemClock.elapsedRealtimeNanos() / 1000).toULong())
    }
    override fun chunk(first: Long, last: Long): CatalogChunk {
        if (!current()) throw CatalogFailure(403)
        return CatalogChunk(store.read(key, item.permit, first.toULong(), (last - first + 1).toUInt()),
            length, type, item.expiresMs)
    }
    override suspend fun save(flush: Boolean, retry: Boolean) = write(flush, false)
    suspend fun settle() = write(true, true)

    private suspend fun write(flush: Boolean, settle: Boolean): Boolean = writing.withLock {
        if (settled) return true
        if (!current()) return false
        val now = SystemClock.elapsedRealtime()
        if (!flush && now - lastSave < 5_000) return true
        val sample = clock.localSample() ?: return true
        if (sample.finished && !settle) return true
        try {
            withContext(Dispatchers.IO + NonCancellable) {
                if (!current()) throw CatalogFailure(403)
                store.checkpoint(step, item.permit, sample.sourceMs, sample.playedMs, sample.finished, settle)
                settled = settle
                lastSave = now
            }
            true
        } catch (_: Exception) { false }
    }
}
