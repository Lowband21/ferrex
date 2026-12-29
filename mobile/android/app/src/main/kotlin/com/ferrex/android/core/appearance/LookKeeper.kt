package com.ferrex.android.core.appearance

import android.content.Context
import androidx.compose.ui.graphics.ImageBitmap
import com.ferrex.android.BuildConfig
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.LookColors
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.io.IOException

/**
 * Makes the app's [Look] the one of the account in use. It is chosen in the desktop app and kept by the server,
 * which is asked again and again while the app is in front. When that fails nobody hears of it: the look stays.
 *
 * All of it runs on the main thread, only [io] works with files and pictures.
 */
internal class LookKeeper(
    private val files: LookFiles,
    private val decode: (ByteArray) -> ImageBitmap?,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    /** The account whose look is shown, and what its folder holds. */
    private var account: String? = null
    private var kept: AccountLook? = null

    /** The account whose look the next start shows. */
    private var last: String? = null

    /** The name of [Look.picture], and what the server sent for it as long as that is not kept. */
    private var picture: String? = null
    private var unkept: ByteArray? = null

    /** Brings the kept picture to the screen. */
    private var reading: Job? = null

    /** Counts the times the app came to the front; null while it is not there. */
    private val visit = MutableStateFlow<Int?>(null)
    private var visits = 0

    /** The account and the visit in which its server knew nothing of looks. */
    private var without: Pair<String, Int>? = null

    /** False while the kept picture is on its way. */
    val ready: Boolean get() = reading?.isActive != true

    /** Before the first window: shows the look of the account that was in use last, also when nobody is signed in now. */
    fun start() {
        last = files.last()
        last?.let(::show)
        scope.launch(io) { files.deleteOutdated() }
    }

    fun inFront(now: Boolean) {
        visit.value = if (now) ++visits else null
    }

    /** Asks for as long as somebody is signed in and the app is in front. A renewed [credential] ends a long wait. */
    suspend fun follow(sessions: Flow<LookSession?>, server: LookTransport, credential: StateFlow<Long>) {
        combine(sessions, visit) { session, visit -> session to visit }.distinctUntilChanged().collectLatest { (session, visit) ->
            if (session == null) return@collectLatest
            if (session.account != account) show(session.account)
            if (session.account != last && written { files.use(session.account) }) last = session.account
            if (!session.confirmed || visit == null || without == session.account to visit) return@collectLatest
            var wait = EVERY
            while (true) {
                val sent = credential.value
                wait = when (ask(session, server)) {
                    LookReply.Missing -> {
                        without = session.account to visit
                        return@collectLatest
                    }
                    LookReply.Failed -> minOf(wait * 2, LONGEST)
                    is LookReply.Found -> EVERY
                }
                withTimeoutOrNull(wait) { credential.first { it != sent } }
            }
        }
    }

    /** What is kept of an account counts at once, or the shipped look when that is nothing. */
    private fun show(next: String) {
        reading?.cancel()
        account = next
        val look = files.look(next)
        kept = look
        Look.colors = look?.let { LookColors.of(it.colors) } ?: LookColors.Shipped
        Look.picture = null
        picture = null
        unkept = null
        val name = look?.picture ?: return
        reading = scope.launch {
            val image = withContext(io) { files.picture(next, name)?.let(decode) } ?: return@launch
            Look.picture = image
            picture = name
        }
    }

    private suspend fun ask(session: LookSession, server: LookTransport): LookReply {
        // A picture that is gone means that the look has changed since: ask for that once more.
        repeat(2) {
            val reply = server.get(session, PATH)
            if (reply !is LookReply.Found) return reply
            val look = AccountLook.answered(reply.body.decodeToString()) ?: return LookReply.Failed
            Look.colors = LookColors.of(look.colors)
            reading?.join()
            // The picture on the screen stays until the new one is here.
            keep(session, look.copy(picture = picture))
            val name = look.picture
            if (name == null || name == picture) return reply
            when (val found = server.get(session, "$PATH/pictures/$name")) {
                LookReply.Failed -> return found
                LookReply.Missing -> Unit
                is LookReply.Found -> {
                    Look.picture = withContext(io) { decode(found.body) } ?: return LookReply.Failed
                    picture = name
                    unkept = found.body
                    keep(session, look)
                    return found
                }
            }
        }
        return LookReply.Failed
    }

    /** Keeps what is on the screen. When that fails, the next answer tries it again. */
    private suspend fun keep(session: LookSession, look: AccountLook) {
        if (look == kept) return
        kept = null
        if (written { files.keep(session.account, look, unkept) }) {
            kept = look
            unkept = null
        }
    }

    /** False when the disk is full, for example. Then the next start shows an older look. */
    private suspend fun written(write: () -> Unit): Boolean = withContext(io) {
        try {
            write()
            true
        } catch (_: IOException) {
            false
        }
    }

    companion object {
        private const val PATH = "/api/v1/users/me/look"
        private const val EVERY = 15_000L
        private const val LONGEST = 5 * 60_000L

        fun android(context: Context): LookKeeper {
            val screen = context.resources.displayMetrics.run {
                LookScreen(widthPixels, heightPixels, turns = BuildConfig.FLAVOR != "tv")
            }
            return LookKeeper(LookFiles.android(context), { decodeLookPicture(it, screen) },
                CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate))
        }
    }
}
