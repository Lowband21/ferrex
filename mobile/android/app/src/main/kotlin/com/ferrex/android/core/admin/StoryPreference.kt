package com.ferrex.android.core.admin

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** No library or playable file is required to withdraw consent. Only the
 * full-session GET grants an actionable status. A PIN, older server or
 * unrecognized response cannot expose a switch. Nothing is persisted here. */
internal class StoryPreference(
    private val transport: AdminTransport,
    private val identity: AdminIdentity,
) {
    enum class State { Hidden, Off, On, Confirm, Saving, Uncertain }
    var state by mutableStateOf(State.Hidden)
        private set
    private var busy = false
    @Volatile private var closed = false
    private fun current() = !closed && transport.isCurrent(identity)
    val visible get() = state != State.Hidden && current()

    fun close() {
        closed = true
        state = State.Hidden
    }

    fun askErase() {
        if (current() && state == State.On) state = State.Confirm
    }

    fun keep() {
        if (state == State.Confirm) state = State.On
    }

    suspend fun read() {
        if (state == State.Hidden || state == State.Uncertain) request(null)
    }

    suspend fun enable() {
        if (state == State.Off) request(true)
    }

    suspend fun erase() {
        if (state == State.Confirm) request(false)
    }

    private suspend fun request(setting: Boolean?) {
        if (busy || !current()) return
        busy = true
        val uncertain = setting != null || state == State.Uncertain
        if (uncertain) state = State.Saving
        try {
            val path = "/story/settings"
            val reply = if (setting == null) transport.request(identity, path)
                else transport.request(identity, path, "PUT", payload("enabled" to setting))
            val enabled = when ((reply as? JsonObject)?.get("enabled")) {
                JsonPrimitive(true) -> true
                JsonPrimitive(false) -> false
                else -> null
            }
            state = when {
                !current() -> State.Hidden
                enabled == null || setting != null && enabled != setting ->
                    if (uncertain) State.Uncertain else State.Hidden
                enabled == true -> State.On
                else -> State.Off
            }
        } catch (cancelled: CancellationException) {
            state = if (uncertain && current()) State.Uncertain else State.Hidden
            throw cancelled
        } catch (problem: Exception) {
            // A lost write may already have been committed. Never repeat
            // it implicitly, or display server-supplied errors.
            val denied = problem is AdminFailure && problem.status in listOf(401, 403, 404, 405, 410)
            state = if (uncertain && current() && !denied) State.Uncertain else State.Hidden
        } finally {
            busy = false
        }
    }
}
