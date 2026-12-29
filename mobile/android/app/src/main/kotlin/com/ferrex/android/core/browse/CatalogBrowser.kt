package com.ferrex.android.core.browse

import com.ferrex.connectivity.*
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.presentation.core.CatalogVisit
import com.ferrex.presentation.ffi.CatalogNavigationHandle
import com.ferrex.presentation.ffi.CatalogProgressHandle
import kotlinx.coroutines.CancellationException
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
    data class Go(val route: CatalogRoute) : CatalogCommand
    data class Play(val replay: Boolean) : CatalogCommand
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
    val more: Boolean = false,
    val earlier: Boolean = false,
    val busy: Boolean = false,
    val notice: String? = null,
    val noticeKind: CatalogNoticeKind = CatalogNoticeKind.FailedAction,
    val playback: CatalogStream? = null,
) {
    val personalLibraries: List<CatalogFolder> get() = if (controls == null) emptyList() else
        libraries.filter { it.enabled && it.isPrivate && it.family == "personal_videos" }
    val selected: CatalogFolder? get() {
        val id = when (val route = visit.route) {
            is CatalogRoute.Titles -> route.library
            is CatalogRoute.Detail -> route.library
            is CatalogRoute.Playing -> route.library
            is CatalogRoute.Sharing -> route.library
            else -> return null
        }
        return personalLibraries.singleOrNull { it.id == id }
    }
    val managed get() = personalLibraries.filter { it.id in controls?.owned.orEmpty() }
    override fun toString() = "CatalogScreen"
}

internal class CatalogStream(
    val network: CatalogNetwork,
    val plan: CatalogPlanHandle,
    val playback: CatalogPlayback,
    val replay: Boolean,
    val length: Long,
    val type: String,
    private val leaseExpiresMs: Long,
    verifiedAt: Long,
) {
    private val valid = AtomicBoolean(true)
    private val journal = CatalogProgressHandle(playback.revision, playback.durationMs, playback.resumeMs)
    private val sending = Mutex()
    // The loader, player, writer and remote share a deadline, including
    // across device sleep or a delayed foreground callback.
    @Volatile private var lastVerified = verifiedAt
    fun current() = valid.get() && System.currentTimeMillis() < leaseExpiresMs &&
        android.os.SystemClock.elapsedRealtime() - lastVerified in 0L until 7_000L && network.current()

    suspend fun confirm(): Boolean {
        if (!current()) return false
        val start = android.os.SystemClock.elapsedRealtime()
        val probe = network.check(plan, playback.part)
        if (!current() || probe.length != length || probe.type != type || probe.leaseExpiresMs != leaseExpiresMs) return false
        lastVerified = start
        return current()
    }
    fun stop() { valid.set(false) }
    fun observe(ms: Long) { if (ms >= 0 && current()) journal.observe(ms.toULong()) }

    /** A periodic save and the final flush share one writer. A lost response
     * retains the command UUID. A conflicting position is never overwritten. */
    suspend fun save(flush: Boolean, retry: Boolean = false): Boolean = sending.withLock {
        if (!current()) throw CatalogFailure(403)
        val next = if (retry) journal.retry() else journal.prepare(UUID.randomUUID().toString(),
            (System.nanoTime() / 1000).toULong(), flush)
        if (next == null) return@withLock !flush || !journal.unsettled()
        try {
            val result = plan.saveTime(network.grant, next.operationId, next.expectedRevision, next.sourceMs)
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
    private val nav = CatalogNavigationHandle()
    private val grant = network.grant
    private val mutable = MutableStateFlow(CatalogScreen(nav.visit()))
    val state = mutable.asStateFlow()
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
        mutable.value = CatalogScreen(nav.reset(), old.controls, old.libraries)
    }

    suspend fun select(folder: CatalogFolder) {
        if (!network.current() || closed || folder !in state.value.personalLibraries || state.value.playback != null) return
        deselect()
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
        val route = CatalogRoute.Detail(title.target.library, title.target.item)
        act(shown, CatalogCommand.Go(route))
        val detail = state.value
        if (play && detail.visit.serial == shown.serial + 1uL && detail.visit.route == route &&
            detail.detail?.summary?.target == title.target && detail.detail.summary.available &&
            detail.detail.choices.any { it.playable }) act(detail.visit, CatalogCommand.Play(false))
    }

    fun close() {
        closed = true
        clear()
    }
    private fun clear(notice: String? = null, kind: CatalogNoticeKind = CatalogNoticeKind.Warning) {
        mutable.value.playback?.stop()
        mutable.value = CatalogScreen(nav.reset(), notice = notice, noticeKind = kind)
        directory = null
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

    suspend fun start() {
        if (nav.visit().route == CatalogRoute.Libraries) act(nav.visit(), CatalogCommand.Refresh, background = true)
    }

    suspend fun act(shown: CatalogVisit, command: CatalogCommand, background: Boolean = false) {
        if (closed || shown != nav.visit()) return
        val failure = if (background || command == CatalogCommand.Check) CatalogNoticeKind.Warning else CatalogNoticeKind.FailedAction
        if (!network.current()) { revoke(failure); return }
        val old = state.value
        val back = command == CatalogCommand.Back
        val checking = command == CatalogCommand.Check
        if (!back && (old.busy || old.playback != null)) return
        // Keep the editor on its current page. A probe must never discard
        // text input or repeat an in-flight creation or membership change.
        if (checking && (shown.route == CatalogRoute.Create || shown.route is CatalogRoute.Sharing)) {
            val read = pages.lastOrNull() ?: return
            try {
                network.send(read)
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
        var model = if (route != shown.route) CatalogScreen(visit, old.controls, old.libraries)
            else old.copy(visit = visit, notice = if (checking) old.notice else null, noticeKind = if (checking) old.noticeKind else CatalogNoticeKind.FailedAction)
        if (!checking) mutable.value = model.copy(busy = true)
        try {
            if (command is CatalogCommand.Folders) model = model.copy(parent = command.parent)
            if (command is CatalogCommand.Find) model = model.copy(query = command.username)
            val session = directory
            fun load(): CatalogRequestHandle = when (route) {
                CatalogRoute.Libraries -> CatalogRequestHandle.directory(grant)
                CatalogRoute.Create -> requireNotNull(session).folders(model.parent)
                is CatalogRoute.Children -> requireNotNull(session).children(CatalogTarget(route.library, route.parent), route.scheme)
                is CatalogRoute.Titles -> if (managing) CatalogRequestHandle.directory(grant)
                    else requireNotNull(session).page(route.library, 12u)
                is CatalogRoute.Sharing -> requireNotNull(session).people(route.library, model.query)
                is CatalogRoute.Detail -> requireNotNull(session).detail(CatalogTarget(route.library, route.item))
                is CatalogRoute.Playing -> throw CatalogFailure()
            }
            fun first() = load().also {
                if (route !is CatalogRoute.Detail) {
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
                    require(route == CatalogRoute.Create && model.controls?.create == true)
                    requireNotNull(session).create(command.name, command.roots)
                }
                is CatalogCommand.Play -> requireNotNull(session).play(requireNotNull(model.detail), null)
                CatalogCommand.Inspect -> null
                // Detail reads sit above the picker. Back revalidates the
                // exact grid page, including a non-initial cursor.
                CatalogCommand.Back -> if (route is CatalogRoute.Titles &&
                    route.library == (shown.route as? CatalogRoute.Detail)?.library && pages.isNotEmpty()
                ) pages.last() else first()
                CatalogCommand.Check -> if ((route is CatalogRoute.Titles || route is CatalogRoute.Children) && model.page != null) {
                    val page = requireNotNull(model.page)
                    requireNotNull(session).changes(page.library, page.revision)
                } else load()
                else -> first()
            }
            var reply = request?.let { network.send(it) }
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
                        model = model.copy(noticeKind = CatalogNoticeKind.Confirmation, notice = "Scan finished. ${report.published} changed · ${report.unchanged} unchanged · ${report.unavailable} unavailable · ${report.quarantined} skipped · ${report.warnings} warnings")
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
                val plan = (reply?.value as? CatalogValue.Opened)?.plan
                val summary = plan?.summary(grant)
                if (command is CatalogCommand.Play && summary?.target != detail.summary.target) throw CatalogFailure()
                if (plan != null && summary != null && !summary.filmTicket) {
                    val playback = plan.playback(grant)
                    val verifiedAt = android.os.SystemClock.elapsedRealtime()
                    val check = network.check(plan, playback.part)
                    if (!current(token)) return
                    val expiry = check.leaseExpiresMs ?: throw CatalogFailure(403)
                    if (expiry <= System.currentTimeMillis() ||
                        android.os.SystemClock.elapsedRealtime() - verifiedAt >= 7_000
                    ) throw CatalogFailure(403)
                    val target = summary.target
                    val playing = nav.push(token, CatalogRoute.Playing(target.library, target.item)) ?: return
                    val stream = CatalogStream(
                        network, plan, playback, (command as CatalogCommand.Play).replay,
                        check.length, check.type, expiry, verifiedAt,
                    )
                    mutable.value = model.copy(visit = playing, playback = stream, busy = false)
                } else {
                    val reference = requireNotNull(session).reference(grant, detail.summary)
                    val file = if (plan != null) {
                        require(summary?.partCount == 1u)
                        plan.parts(grant, 0u, 1u).single().asset
                    } else null
                    if (ordinary(reference, detail.summary.target.library, file) { current(token) }) {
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
