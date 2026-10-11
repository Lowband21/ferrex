package com.ferrex.android.qa

import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

class TvQaJournalStoreTest {
    @Test fun oldActivityDisposalCannotPublishOrClearTheNewScene() {
        val directory = Files.createTempDirectory("tv-qa-writer-fence").toFile()
        try {
            val store = TvQaJournalStore(directory)
            val old = store.claim("browse").apply { start() }
            assertTrue(old.publish("{\"scene\":\"browse\"}"))
            val current = store.claim("wide").apply { start() }
            assertTrue(current.publish("{\"scene\":\"wide\"}"))
            // This is the observed native order: new scene renders, then old controls dispose.
            assertFalse(old.publish("{\"scene\":\"browse\"}"))
            old.stop()
            old.close()
            old.start()
            assertFalse(old.isCurrent())
            assertTrue(current.isCurrent())
            assertTrue(current.publish("{\"scene\":\"wide\",\"ready\":true}"))
            assertEquals("{\"scene\":\"wide\",\"ready\":true}", directory.resolve("compact-tv-preview-journal.json").readText())
            assertFalse(directory.resolve("compact-tv-preview-history.jsonl").readText().contains("browse"))
            current.stop()
            assertFalse(current.publish("{\"stopped\":true}"))
            current.start()
            assertTrue(current.publish("{\"resumed\":true}"))
        } finally { directory.deleteRecursively() }
    }

    @Test fun concurrentReadsAlwaysSeeACompleteAtomicRecord() {
        val directory = Files.createTempDirectory("tv-qa-atomic-record").toFile()
        val failure = AtomicReference<Throwable?>()
        val start = CountDownLatch(1)
        val finished = CountDownLatch(1)
        var publisher: Thread? = null
        try {
            val writer = TvQaJournalStore(directory).claim("wide").apply { start() }
            val payload = "x".repeat(32768)
            fun record(index: Int) = "{\"sequence\":$index,\"payload\":\"$payload\"}"
            writer.publish(record(0))
            publisher = thread(name = "tv-qa-atomic-publisher") {
                try {
                    check(start.await(5, TimeUnit.SECONDS))
                    repeat(64) { check(writer.publish(record(it + 1))) }
                } catch (error: Throwable) { failure.set(error) }
                finally { finished.countDown() }
            }
            start.countDown()
            var reads = 0
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
            while (finished.count > 0 || reads < 64) {
                check(System.nanoTime() < deadline) { "Concurrent journal check exceeded its bound" }
                val value = Json.parseToJsonElement(directory.resolve("compact-tv-preview-journal.json").readText()).jsonObject
                assertEquals(payload, value.getValue("payload").jsonPrimitive.content)
                assertTrue(value.getValue("sequence").jsonPrimitive.content.toInt() in 0..64)
                reads++
            }
            publisher.join(1000)
            failure.get()?.let { throw AssertionError("Journal publisher failed", it) }
        } finally {
            start.countDown()
            publisher?.join(1000)
            directory.deleteRecursively()
        }
    }
}
