package com.ferrex.android.core.connection

import com.ferrex.android.core.api.ServerConfig
import com.ferrex.connectivity.PhoneTvSetup
import com.ferrex.connectivity.TvSetupException
import com.ferrex.connectivity.TvSetupUpdate
import com.ferrex.connectivity.isTvSetupLink
import com.ferrex.connectivity.sendTvSetup
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Phone: one "Set up this TV" visit, from a scanned `ferrex://tv-setup` link to the TV's sign-in
 * request. Scanning never sends anything; the user confirms first. The TV's sign-in link goes to
 * the existing TV sign-in review, which still asks before approving.
 *
 * Confine every call to [scope]'s single-threaded dispatcher (the UI's).
 */
internal class PhoneTvSetupCoordinator(
    private val scope: CoroutineScope,
    /** This phone's server as it was saved: its connection link or HTTP address; blank with none. */
    private val server: () -> String,
    /** Opens the TV sign-in review for the TV's `ferrex://tv-authorize` link. */
    private val continueSignIn: (String) -> Unit,
    private val send: suspend (String, String) -> PhoneTvSetup = { invite, link -> sendTvSetup(invite, link) },
) {
    enum class Stage { Confirm, Sending, Connecting, SignedIn, Failed }

    data class State(
        val visible: Boolean = false,
        val stage: Stage = Stage.Confirm,
        val serverName: String = "",
        val message: String? = null,
    )

    private val mutable = MutableStateFlow(State())
    val state: StateFlow<State> = mutable.asStateFlow()
    private var invite: String? = null
    private var visit: Job? = null

    /** Ignores links that are not TV setup invites. */
    fun acceptLink(raw: String?) {
        val link = raw?.trim()?.takeIf { it.startsWith(PREFIX) && it.length <= MAX_INVITE && isTvSetupLink(it) } ?: return
        stopVisit()
        invite = link
        val saved = server()
        mutable.value = if (saved.isBlank()) {
            State(visible = true, stage = Stage.Failed, message = NO_SERVER)
        } else {
            State(visible = true, serverName = runCatching { ServerConfig.label(ServerConfig.identity(saved)) }.getOrDefault(saved))
        }
    }

    fun confirm() {
        val code = invite ?: return
        val link = server()
        if (mutable.value.stage != Stage.Confirm || link.isBlank()) return
        mutable.update { it.copy(stage = Stage.Sending, message = null) }
        visit = scope.launch {
            val setup = try {
                send(code, link)
            } catch (e: TvSetupException) {
                fail(e.message)
                return@launch
            }
            try {
                follow(setup)
            } catch (e: CancellationException) {
                throw e
            } catch (e: TvSetupException) {
                fail(e.message)
            } finally {
                setup.cancel()
                setup.destroy()
            }
        }
    }

    fun close() {
        stopVisit()
        invite = null
        mutable.value = State()
    }

    private suspend fun follow(setup: PhoneTvSetup) {
        while (true) {
            when (val update = setup.nextUpdate()) {
                null -> return fail(INTERRUPTED)
                TvSetupUpdate.Connecting -> mutable.update { it.copy(stage = Stage.Connecting) }
                is TvSetupUpdate.SignIn -> {
                    invite = null
                    mutable.value = State()
                    continueSignIn(update.authorize)
                    return
                }
                TvSetupUpdate.SignedIn -> return mutable.update { it.copy(stage = Stage.SignedIn) }
                is TvSetupUpdate.Failed -> return fail(update.message)
            }
        }
    }

    private fun fail(message: String?) {
        mutable.update { it.copy(stage = Stage.Failed, message = message?.takeIf { m -> m.isNotBlank() } ?: INTERRUPTED) }
    }

    private fun stopVisit() {
        visit?.cancel()
        visit = null
    }

    companion object {
        private const val PREFIX = "ferrex://tv-setup/"
        private const val MAX_INVITE = 1024
        const val NO_SERVER = "Connect this phone to your Ferrex server first, then scan the TV again."
        const val INTERRUPTED = "The TV stopped the setup. Scan the code on the TV again."
    }
}
