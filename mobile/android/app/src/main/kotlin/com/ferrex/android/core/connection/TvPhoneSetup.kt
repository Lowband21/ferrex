package com.ferrex.android.core.connection

import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.auth.tv.TvAuthorizationLink
import com.ferrex.connectivity.TvSetupException
import com.ferrex.connectivity.TvSetupListener
import com.ferrex.connectivity.TvSetupRequest
import com.ferrex.connectivity.TvSetupUpdate
import com.ferrex.connectivity.startTvSetup
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * TV: "Set up with your phone". While the server chooser is shown, the TV shows an invite as a QR
 * code. A phone on the same network that scans it sends its server link; the TV connects to it
 * like typed chooser input, then hands its sign-in code back so the phone can review it.
 *
 * Confine every call to [scope]'s single-threaded dispatcher (the UI's).
 */
class TvPhoneSetup(
    private val scope: CoroutineScope,
    /** The chooser's own connect, so a phone's link is treated exactly like typed input. */
    private val connect: suspend (String) -> ConnectResult,
    private val listen: suspend () -> TvSetupListener = { startTvSetup() },
    private val retryMillis: Long = 10_000,
    private val finishMillis: Long = 120_000,
) {
    data class State(
        /** The QR payload while the chooser shows one. */
        val invite: String? = null,
        /** Why no QR code can be shown, such as no local network. */
        val unavailable: String? = null,
        /** A phone's request is being acted on. */
        val phoneActive: Boolean = false,
        /** The TV chose the phone's server; its sign-in code may now go to the phone. */
        val connected: Boolean = false,
    )

    private val mutable = MutableStateFlow(State())
    val state: StateFlow<State> = mutable.asStateFlow()
    private var listening: Job? = null
    private var request: TvSetupRequest? = null
    private var deadline: Job? = null

    /** The chooser is visible: show an invite, renewing it when it expires. */
    fun show() {
        if (listening?.isActive == true) return
        listening = scope.launch { listenUntilHidden() }
    }

    /** The chooser left. A request already accepted keeps going until sign-in. */
    fun hide() {
        listening?.cancel()
        listening = null
        mutable.update { it.copy(invite = null, unavailable = null) }
    }

    /** The TV's sign-in shows [code]: the phone continues with the TV's review link. */
    fun signInCode(serverId: String, code: String) {
        val active = request?.takeIf { mutable.value.connected } ?: return
        val link = runCatching { TvAuthorizationLink.encode(serverId, code) }.getOrNull() ?: return
        finish(active, TvSetupUpdate.SignIn(link))
    }

    /** The TV has a session (it already knew this server and account). */
    fun signedIn() {
        request?.let { finish(it, TvSetupUpdate.SignedIn) }
    }

    /** The TV left phone sign-in (for example to type a password); the phone stops waiting. */
    fun abandon(message: String) {
        request?.let { finish(it, TvSetupUpdate.Failed(message)) }
    }

    private suspend fun listenUntilHidden() {
        while (true) {
            val listener = try {
                listen()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                // Includes a missing native library: the chooser still works without the QR code.
                val reason = (e as? TvSetupException)?.message ?: NO_NETWORK
                mutable.update { it.copy(invite = null, unavailable = reason) }
                delay(retryMillis)
                continue
            }
            try {
                mutable.update { it.copy(invite = listener.invite(), unavailable = null) }
                while (true) accept(listener.nextRequest())
            } catch (_: TvSetupException) {
                // Expired: show a new invite.
            } finally {
                listener.stop()
                listener.destroy()
            }
        }
    }

    private fun accept(next: TvSetupRequest) {
        if (request != null) {
            scope.launch { report(next, TvSetupUpdate.Failed(BUSY)) }
            return
        }
        request = next
        mutable.update { it.copy(phoneActive = true, connected = false) }
        deadline = scope.launch {
            delay(finishMillis)
            if (request === next) finish(next, TvSetupUpdate.Failed(TIMED_OUT))
        }
        scope.launch {
            try {
                next.report(TvSetupUpdate.Connecting)
            } catch (_: TvSetupException) {
                // The phone left; the TV still connects to what it chose.
            }
            when (val result = connect(next.link())) {
                is ConnectResult.Success -> if (request === next) mutable.update { it.copy(connected = true) }
                is ConnectResult.Error -> if (request === next) finish(next, TvSetupUpdate.Failed(result.message))
            }
        }
    }

    private fun finish(active: TvSetupRequest, update: TvSetupUpdate) {
        if (request !== active) return
        request = null
        deadline?.cancel()
        deadline = null
        mutable.update { it.copy(phoneActive = false, connected = false) }
        scope.launch { report(active, update) }
    }

    private suspend fun report(target: TvSetupRequest, update: TvSetupUpdate) {
        try {
            target.report(update)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // The phone already left.
        } finally {
            target.destroy()
        }
    }

    companion object {
        const val NO_NETWORK = "Connect this TV to your network to set it up with your phone."
        const val BUSY = "This TV is already being set up from another phone."
        const val TIMED_OUT = "The TV couldn't finish connecting. Try again from the TV."
    }
}
