package com.ferrex.android.qa

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING
import java.util.UUID

/** Process-local ownership for the authored host's two QA files, never production state. */
internal class TvQaJournalStore(private val directory: File) {
    private val lock = Any()
    private var owner: Writer? = null
    private val latest = File(directory, "compact-tv-preview-journal.json")
    private val history = File(directory, "compact-tv-preview-history.jsonl")

    fun claim(invocationId: String): Writer = synchronized(lock) {
        Writer(invocationId, UUID.randomUUID().toString()).also {
            owner = it
            history.writeText("")
        }
    }

    inner class Writer internal constructor(val invocationId: String, val writerId: String) {
        private var started = false
        private var closed = false

        fun start() = synchronized(lock) { if (!closed) started = true }
        fun stop() = synchronized(lock) { started = false }
        fun close() = synchronized(lock) {
            started = false
            closed = true
            if (owner === this) owner = null
        }

        fun isCurrent(): Boolean = synchronized(lock) { owner === this && started && !closed }

        fun publish(record: String): Boolean = synchronized(lock) {
            if (owner !== this || !started || closed) return false
            val staging = File(directory, "compact-tv-preview-journal-$writerId.tmp")
            try {
                staging.writeText(record)
                // Readers observe one complete record. No partial-write fallback is permitted.
                Files.move(staging.toPath(), latest.toPath(), ATOMIC_MOVE, REPLACE_EXISTING)
                history.appendText(record + "\n")
            } finally {
                staging.delete()
            }
            true
        }
    }
}
