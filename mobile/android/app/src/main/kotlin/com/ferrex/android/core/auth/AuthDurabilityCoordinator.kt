package com.ferrex.android.core.auth

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch

/** Single process-owned reader/writer. Accepted commands do not belong to a view's coroutine. */
class AuthDurabilityCoordinator(
    private val storage: AuthStorage,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
) : AutoCloseable {
    private class Command(
        val current: () -> Boolean,
        val change: ((AuthSessionRecord) -> AuthSessionRecord)?,
        val completed: (Result<AuthSessionRecord>) -> Unit,
        val receipt: CompletableDeferred<Result<AuthSessionRecord>>,
        val rollbackIfSuperseded: Boolean,
    )

    private val commands = Channel<Command>(Channel.UNLIMITED)
    private val owner = SupervisorJob()
    private var committed: AuthSessionRecord? = null

    init {
        CoroutineScope(owner + dispatcher).launch {
            try {
                for (command in commands) {
                    var undo: AuthSessionRecord? = null
                    var result = runCatching {
                        check(command.current()) { "Auth operation superseded" }
                        val previous = committed ?: storage.readSession().also { committed = it }
                        val change = command.change
                        if (change == null) previous else {
                            val next = change(previous)
                            check(command.current()) { "Auth operation superseded" }
                            check(storage.commitSession(next)) { "Auth storage commit failed" }
                            if (command.rollbackIfSuperseded) {
                                undo = previous
                                check(command.current()) { "Auth operation superseded during commit" }
                            }
                            committed = next
                            next
                        }
                    }
                    fun rollback(failure: Throwable): Result<AuthSessionRecord> {
                        val previous = checkNotNull(undo)
                        return try {
                            check(storage.commitSession(previous)) { "Superseded auth rollback failed" }
                            committed = previous
                            Result.failure(failure)
                        } catch (rollbackFailure: Exception) {
                            committed = null // Do not treat either physical record as known durable state.
                            Result.failure(rollbackFailure)
                        } finally { undo = null }
                    }
                    if (result.isFailure && undo != null) result = rollback(result.exceptionOrNull()!!)
                    // This callback may briefly acquire the publication monitor, after all I/O.
                    val delivered = runCatching { command.completed(result) }
                    if (delivered.isFailure) result = if (undo != null) rollback(delivered.exceptionOrNull()!!)
                        else Result.failure(delivered.exceptionOrNull()!!)
                    command.receipt.complete(result)
                }
            } finally {
                owner.complete()
            }
        }
    }

    fun submit(
        current: () -> Boolean,
        change: ((AuthSessionRecord) -> AuthSessionRecord)? = null,
        completed: (Result<AuthSessionRecord>) -> Unit = {},
        rollbackIfSuperseded: Boolean = false,
    ): Deferred<Result<AuthSessionRecord>> {
        val receipt = CompletableDeferred<Result<AuthSessionRecord>>()
        if (commands.trySend(Command(current, change, completed, receipt, rollbackIfSuperseded)).isFailure) {
            receipt.complete(Result.failure(IllegalStateException("Auth storage owner closed")))
        }
        return receipt
    }

    /** Drain accepted clears instead of cancelling them during orderly owner disposal. */
    override fun close() {
        commands.close()
    }
}
