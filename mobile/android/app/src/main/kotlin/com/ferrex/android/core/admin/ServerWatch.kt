package com.ferrex.android.core.admin

import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.JsonElement

/** What is known of one part of the server, and why it is not more. */
internal data class ServerPart<out T>(
    val known: T? = null,
    /** An older server, which has no such answer. */
    val missing: Boolean = false,
    /** This account may not see it, as the server put it. */
    val denied: String? = null,
    /** Failures in a row. */
    val failed: Int = 0,
    val trouble: ServerTrouble? = null,
) {
    /** Asking once more would come to the same. */
    val over: Boolean get() = missing || denied != null
}

internal enum class ServerTrouble { Failed, NotUnderstood }

/** The server does not answer. What is known is from this time, if anything is. */
internal data class ServerLoss(val since: Long?)

/** How something ended that somebody pressed a button for. */
internal data class ServerNotice(val text: String, val wrong: Boolean, val number: Int)

/**
 * The server as its administrator watches it from a phone. One belongs to one sign-in, and the
 * Server screen shares it with the sign that leads there.
 *
 * Nothing is asked by itself: [follow] and [glance] ask as long as their caller lets them.
 */
internal class ServerWatch(
    private val transport: AdminTransport,
    private val identity: AdminIdentity,
    val now: () -> Long = System::currentTimeMillis,
) : ViewModel() {
    private val healthFeed = Feed("/admin/health", 15_000, ServerHealth.serializer())
    private val playbackFeed = Feed("/admin/playback", 5_000, ServerPlayback.serializer())
    private val librariesFeed = Feed("/admin/libraries", 5_000, ServerLibraries.serializer())
    private val jobsFeed = Feed("/admin/jobs", 5_000, ServerJobs.serializer())
    private val feeds = listOf(healthFeed, playbackFeed, librariesFeed, jobsFeed)

    val health: ServerPart<ServerHealth> get() = healthFeed.part
    val playback: ServerPart<ServerPlayback> get() = playbackFeed.part
    val libraries: ServerPart<ServerLibraries> get() = librariesFeed.part
    val jobs: ServerPart<ServerJobs> get() = jobsFeed.part

    /** How many things need somebody, for the sign. */
    val calls: Int by derivedStateOf { health.known?.needs.orEmpty().count { it.calls } }

    var loss by mutableStateOf<ServerLoss?>(null)
        private set
    private var answeredAt: Long? = null

    /**
     * Where the browser finds a page of the console: at the address that this app uses too. No
     * browser can use a direct connection, and then the server may name an address that it can.
     */
    fun console(page: String? = null): String? =
        consoleAddress(identity.origin, page) ?: health.known?.address?.let { consoleAddress(it, page) }

    /** Somebody answers there, but not with a console. */
    val hasNoConsole: Boolean get() = deserted != null && deserted == console()
    private var deserted by mutableStateOf<String?>(null)

    var refreshing by mutableStateOf(false)
        private set

    /** Whom to stop, while that waits for a yes. */
    var question by mutableStateOf<ServerViewer?>(null)
        private set

    /** What was pressed and is not done yet. */
    private var underway by mutableStateOf(emptySet<String>())
    var notice by mutableStateOf<ServerNotice?>(null)
        private set
    private var notices = 0

    /** Asks again and again while the screen is open. */
    suspend fun follow() = coroutineScope {
        // How something ended while nobody looked is on the screen anyway.
        notice = null
        feeds.forEach { feed -> launch { feed.follow() } }
        // One answer is enough for an address while the screen is open.
        launch { snapshotFlow { console() }.collectLatest { while (!findConsole()) delay(SLOWEST) } }
    }

    /** Asks for the sign: once when the app comes to the front, and then every few minutes. */
    suspend fun glance() {
        // An account that may not see it is not asked about again until it opens the screen.
        while (health.denied == null) {
            val told = healthFeed.toldAt
            if (told == null || now() - told >= RECENTLY) healthFeed.look()
            // An older server is asked again when the app comes back, in case it was updated.
            if (health.over) return
            delay(GLANCE)
        }
    }

    /** Asks for everything at once, also for what was refused before. */
    fun refresh() {
        if (refreshing) return
        refreshing = true
        viewModelScope.launch {
            try {
                (feeds.map { launch { it.look() } } + launch { findConsole() }).joinAll()
            } finally {
                refreshing = false
            }
        }
    }

    /** False if nobody answered. Then nothing is known, and it stays as it was. */
    private suspend fun findConsole(): Boolean {
        val address = console() ?: return true
        val status = transport.visit(address) ?: return false
        deserted = address.takeIf { status == 404 }
        return true
    }

    fun isLooking(): Boolean = LOOK in underway
    fun isStopping(viewer: ServerViewer): Boolean = about(viewer) in underway
    fun isOrdered(library: ServerLibrary): Boolean = about(library) in underway
    fun isTrying(failure: ServerFailure): Boolean = about(failure) in underway

    /** Has the server look again, once somebody did something about [need]. */
    fun lookAgain(need: ServerNeed) = act(LOOK, "/admin/health/look", null, healthFeed) {
        // Without a word it would seem that the button does nothing.
        "It is still the same".takeIf { health.known?.needs.orEmpty().any { it.key == need.key } }
    }

    fun ask(viewer: ServerViewer) {
        if (viewer.key != null && !isStopping(viewer)) question = viewer
    }

    fun no() { question = null }

    fun yes() {
        val viewer = question ?: return
        question = null
        act(about(viewer), "/admin/playback/stop", viewer.key, playbackFeed) { "Stopped" }
    }

    fun order(library: ServerLibrary, order: ScanOrder) =
        act(about(library), "/admin/libraries/${library.id}/scan", payload("do" to order.wire), librariesFeed) { null }

    fun tryAgain(failure: ServerFailure) =
        act(about(failure), "/admin/jobs/try-again", failure.which, jobsFeed) { "It is being tried again" }

    /** Something went wrong outside of the server. */
    fun tell(text: String) { notice = ServerNotice(text, wrong = true, number = ++notices) }

    /** Whoever drew a notice has shown it. */
    fun heard(shown: ServerNotice) { if (notice == shown) notice = null }

    private fun about(viewer: ServerViewer) = "stop ${viewer.key}"
    private fun about(library: ServerLibrary) = "scan ${library.id}"
    private fun about(failure: ServerFailure) = "again ${failure.which}"

    private fun act(about: String, path: String, body: JsonElement?, feed: Feed<*>, done: () -> String?) {
        if (about in underway) return
        underway = underway + about
        viewModelScope.launch {
            val failure = attempt { transport.request(identity, path, "POST", body) }.exceptionOrNull()
            // The list tells what came of it. Until then it is still on its way.
            feed.look()
            underway = underway - about
            val text = if (failure == null) done() else said(failure)
            if (text != null) notice = ServerNotice(text, wrong = failure != null, number = ++notices)
        }
    }

    private fun said(failure: Throwable): String {
        val answer = (failure as? AdminFailure)?.takeIf { it.status != null }
            ?: return "The server did not answer. This screen shows whether it was done."
        return answer.message.trimEnd().let { if (it.endsWith('.')) it else "$it." }
    }

    private inner class Feed<T>(private val path: String, private val every: Long, private val type: KSerializer<T>) {
        var part by mutableStateOf(ServerPart<T>())
            private set
        var toldAt: Long? = null
            private set
        private var asked = 0L
        private var shown = 0L

        suspend fun follow() {
            look()
            while (true) {
                // Whoever does not answer is asked less and less often.
                delay((every shl (part.failed - 1).coerceIn(0, 3)).coerceAtMost(maxOf(every, SLOWEST)))
                if (!part.over) look()
            }
        }

        suspend fun look() {
            val number = ++asked
            val answer = attempt {
                val data = transport.request(identity, path)
                withContext(Dispatchers.Default) { ServerJson.decodeFromJsonElement(type, data) }
            }
            // An answer can be overtaken by that to a later question.
            if (number < shown) return
            shown = number
            take(answer)
        }

        private fun take(answer: Result<T>) {
            answer.onSuccess {
                part = ServerPart(it)
                toldAt = now()
                answeredAt = toldAt
                loss = null
            }.onFailure { failure ->
                val status = (failure as? AdminFailure)?.status
                val failed = part.failed + 1
                // One lost answer is not worth telling, unless there is nothing else to show. An
                // expired sign-in is renewed by the connection a moment later.
                val tell = failed >= 2 || part.known == null && status != 401
                when {
                    status == 404 -> { part = ServerPart(missing = true); loss = null }
                    status == 403 -> { part = ServerPart(denied = failure.message.orEmpty()); loss = null }
                    failure is AdminFailure && status == null -> {
                        part = part.copy(failed = failed, trouble = null)
                        if (tell) loss = loss ?: ServerLoss(answeredAt)
                    }
                    else -> part = part.copy(failed = failed, trouble = when {
                        !tell -> null
                        failure is SerializationException || status in 200..299 -> ServerTrouble.NotUnderstood
                        else -> ServerTrouble.Failed
                    })
                }
            }
        }
    }

    private suspend fun <R> attempt(run: suspend () -> R): Result<R> = try {
        Result.success(run())
    } catch (stopped: CancellationException) {
        throw stopped
    } catch (failure: Exception) {
        Result.failure(failure)
    }

    private companion object {
        const val LOOK = "look again"
        const val SLOWEST = 30_000L
        const val GLANCE = 5 * 60_000L
        const val RECENTLY = 60_000L
    }
}
