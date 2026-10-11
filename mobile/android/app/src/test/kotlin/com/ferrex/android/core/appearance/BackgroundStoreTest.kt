package com.ferrex.android.core.appearance

import com.ferrex.android.core.appearance.background.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

class BackgroundStoreTest {
    @Test fun independentJournalsPreserveLatestHueDuringExactPatternRecovery() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val blob = installOpaque(store, 12)
        val first = pattern(blob, 1, "first")
        seedPattern(root, first)
        files.fail.set("Pattern:publish")
        val replacement = pattern(blob, 2, "use-exact")
        assertEquals(BackgroundSaveStatus.Uncertain, store.commitPattern(replacement, 1, beforeDisplay = display(first)).status)
        // The observed rename and the preview held for unresolved Use are separate.
        assertEquals(first, store.restore().pattern)
        assertEquals(replacement, store.restore().observedPattern)
        assertEquals(BackgroundSaveStatus.Durable, store.persistHue(14564, 0, "hue-one").status)
        assertEquals(BackgroundSaveStatus.Durable, store.persistHue(27307, 1, "hue-two").status)
        val reopened = BackgroundStore({ root }, TEST_SCOPE)
        assertEquals("use-exact", reopened.restore().pending.single().operationId)
        assertEquals(BackgroundSaveStatus.Uncertain, reopened.reconcile(BackgroundRecordKind.Pattern, "use-exact", false).status)
        assertEquals(BackgroundSaveStatus.Blocked, reopened.reconcile(BackgroundRecordKind.Pattern, "wrong-operation", true).status)
        assertEquals(BackgroundSaveStatus.Durable, reopened.reconcile(BackgroundRecordKind.Pattern, "use-exact", true).status)
        assertEquals(27307, reopened.restore().hue!!.hue)
        assertEquals(replacement, reopened.restore().pattern)
        assertTrue(reopened.restore().pending.isEmpty())
    }

    @Test fun bothJournalsSurviveAndCanFinalizeIndependently() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val blob = installOpaque(store, 23)
        val first = pattern(blob, 1, "first")
        seedPattern(root, first)
        files.fail.set("Hue:publish")
        assertEquals(BackgroundSaveStatus.Uncertain, store.persistHue(14564, 0, "hue-pending").status)
        files.fail.set("Pattern:publish")
        assertEquals(BackgroundSaveStatus.Uncertain, store.commitPattern(pattern(blob, 2, "pattern-pending"), 1, beforeDisplay = display(first)).status)
        assertEquals(2, store.restore().pending.size)
        assertTrue(Files.exists(root.resolve("hue-operation.json")))
        assertTrue(Files.exists(root.resolve("pattern-operation.json")))
        val restored = BackgroundStore({ root }, TEST_SCOPE)
        assertEquals(BackgroundSaveStatus.Durable, restored.reconcile(BackgroundRecordKind.Pattern, "pattern-pending", true).status)
        assertEquals(BackgroundRecordKind.Hue, restored.restore().pending.single().kind)
        assertEquals(14564, restored.restore().hue!!.hue)
        assertEquals(BackgroundSaveStatus.Durable, restored.reconcile(BackgroundRecordKind.Hue, "hue-pending", true).status)
        assertEquals(BackgroundSaveStatus.Durable, restored.persistHue(27307, 1, "hue-latest").status)
        assertEquals("pattern-pending", restored.restore().pattern!!.operationId)
    }

    @Test fun prePublicationFailureRetriesSameBytesAndUnexpectedManifestBlocksOverwrite() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        files.fail.set("Hue:journal")
        assertEquals(BackgroundSaveStatus.NotPublished, store.persistHue(22, 0, "exact-hue").status)
        assertNull(store.restore().hue)
        assertEquals(BackgroundSaveStatus.Durable, store.reconcile(BackgroundRecordKind.Hue, "exact-hue", true).status)
        assertEquals(22, store.restore().hue!!.hue)
        files.fail.set("Hue:publish")
        assertEquals(BackgroundSaveStatus.Uncertain, store.persistHue(33, 1, "next-hue").status)
        Files.write(root.resolve("appearance.json"), "unexpected bytes".toByteArray())
        val journal = Files.readAllBytes(root.resolve("hue-operation.json"))
        assertEquals(BackgroundSaveStatus.Blocked, store.reconcile(BackgroundRecordKind.Hue, "next-hue", true).status)
        assertArrayEquals(journal, Files.readAllBytes(root.resolve("hue-operation.json")))
        assertEquals("unexpected bytes", Files.readAllBytes(root.resolve("appearance.json")).decodeToString())
        assertEquals(BackgroundSaveStatus.Blocked, store.persistHue(44, 1, "do-not-overwrite").status)
    }

    @Test fun rejectsCorruptObjectsAndRecordsWithoutDeletingEvidence() = withFiles { root ->
        val store = BackgroundStore({ root }, TEST_SCOPE)
        val blob = installOpaque(store, 34)
        val path = root.resolve("objects/$blob.rgba")
        Files.write(path, byteArrayOf(1, 2, 3))
        assertThrows(IllegalArgumentException::class.java) { store.readBlob(blob) }
        val nonopaque = opaquePixels(34).apply { this[3] = 0 }
        assertThrows(IllegalArgumentException::class.java) { store.writeBlob(ByteBuffer.wrap(nonopaque), backgroundSha256(nonopaque)) }
        val wrongHash = opaquePixels(35)
        assertThrows(IllegalArgumentException::class.java) { store.writeBlob(ByteBuffer.wrap(wrongHash), blob) }
        val record = root.resolve("selection.json")
        Files.write(record, "x".repeat(BackgroundStore.MAX_RECORD_BYTES + 1).toByteArray())
        val before = Files.readAllBytes(record)
        assertTrue(store.restore().issues.any { it.startsWith("Pattern record:") })
        assertEquals(BackgroundSaveStatus.Blocked, store.commitPattern(pattern(blob, 1, "new"), 0).status)
        assertArrayEquals(before, Files.readAllBytes(record))
        Files.write(root.resolve("hue-operation.json"), "{\"schema\":9}".toByteArray())
        assertEquals(BackgroundSaveStatus.Blocked, store.restore().pending.single().status)
        assertTrue(Files.exists(root.resolve("hue-operation.json")))
        assertEquals(3, Files.size(path).toInt())
    }

    @Test fun blobCapProtectsPinnedGenerationsAndReservesIndependentHueSpace() = withFiles { root ->
        val store = BackgroundStore({ root }, TEST_SCOPE, cap = 2L * BACKGROUND_RGBA_BYTES + 768 * 1024)
        val one = installOpaque(store, 45)
        val two = installOpaque(store, 46)
        store.protect(setOf(one, two))
        val extra = opaquePixels(47)
        assertThrows(IOException::class.java) { store.writeBlob(ByteBuffer.wrap(extra), backgroundSha256(extra)) }
        assertArrayEquals(opaquePixels(45), store.readBlob(one))
        assertArrayEquals(opaquePixels(46), store.readBlob(two))
        assertEquals(BackgroundSaveStatus.Durable, store.persistHue(27307, 0, "hue-at-cap").status)
    }

    @Test fun derivedCacheFailureCannotChangeSelectionOrHueAndStoreIsLazyAndConfined() = withFiles { root ->
        val called = AtomicInteger()
        val files = FaultFiles()
        val store = BackgroundStore({ called.incrementAndGet(); root }, TEST_SCOPE, files)
        assertEquals(0, called.get())
        val blob = installOpaque(store, 56)
        val record = pattern(blob, 1, "selected")
        seedPattern(root, record)
        assertEquals(BackgroundSaveStatus.Durable, store.persistHue(12, 0, "hue").status)
        val cache = BackgroundMaterialCache(scope = TEST_SCOPE, selectionRevision = 1, structureIdentity = record.structureIdentity,
            material = MaterialRecipe.create(12), normal = blob, reduced = blob)
        files.fail.set("cache:publish")
        assertThrows(IOException::class.java) { store.cacheMaterial(cache, 12) }
        assertEquals(record, store.restore().pattern)
        assertEquals(12, store.restore().hue!!.hue)
        assertTrue(store.restore().pending.isEmpty())
        val beforeCache = Files.readAllBytes(root.resolve("material-cache.json"))
        var checks = 0
        assertThrows(IllegalStateException::class.java) { store.cacheMaterial(cache, 12) { ++checks < 2 } }
        assertArrayEquals(beforeCache, Files.readAllBytes(root.resolve("material-cache.json")))
        assertEquals(BackgroundSaveStatus.Blocked, store.persistHue(14, 0, "stale").status)
        val failure = AtomicReference<Throwable>()
        Thread { try { store.restore() } catch (error: Throwable) { failure.set(error) } }.apply { start(); join() }
        assertTrue(failure.get() is IllegalStateException)
        assertEquals(1, called.get())
        val otherScope = BackgroundStore({ root }, "other.install")
        assertTrue(otherScope.restore().issues.any { it.startsWith("Pattern record:") })
        assertEquals(BackgroundSaveStatus.Blocked, otherScope.persistHue(15, 0, "other").status)
    }

    @Test fun v2PinsExactPriorRecordAndActualPreviewThroughRestartAndQuotaChurn() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val hashes = (61..67).map { installOpaque(store, it) }
        val prior = pattern(hashes[0], 1, "prior").copy(normal = hashes[1], reduced = hashes[2])
        val encodedPrior = backgroundTestJson.encodeToString(prior)
        val exactPrior = "\n" + encodedPrior + " ".repeat(BackgroundStore.MAX_RECORD_BYTES - encodedPrior.toByteArray().size - 2) + "\n"
        seedPattern(root, prior, exactPrior)
        val preview = display(prior).copy(image = hashes[3], material = MaterialRecipe.create(14564), variant = BackgroundVariant.Reduced)
        val next = pattern(hashes[4], 2, "original-use").copy(normal = hashes[5], reduced = hashes[6])
        files.fail.set("Pattern:publish")
        assertEquals(BackgroundSaveStatus.Uncertain, store.commitPattern(next, 1, beforeDisplay = preview).status)
        val bytes = Files.readAllBytes(root.resolve("pattern-operation.json"))
        val journal = backgroundTestJson.decodeFromString<BackgroundPatternPendingRecord>(bytes.decodeToString())
        assertEquals(exactPrior, journal.beforeRecord)
        assertEquals(backgroundSha256(exactPrior.toByteArray()), journal.before)
        assertEquals(preview, journal.beforeDisplay)
        assertEquals(4, journal.beforeBlobs.size)
        assertEquals(7, (journal.beforeBlobs + journal.blobs).toSet().size)
        assertTrue(bytes.size <= BackgroundStore.MAX_PATTERN_JOURNAL_BYTES)
        val reopened = BackgroundStore({ root }, TEST_SCOPE)
        assertEquals(prior, reopened.restore().pattern)
        assertEquals(next, reopened.restore().observedPattern)
        assertEquals(preview, reopened.restore().recovery!!.display)
        assertEquals(BackgroundManifestLocation.After, reopened.restore().recovery!!.location)
        // More than the disk cap cumulatively is admitted only by pruning unpinned garbage.
        (68..72).forEach { installOpaque(reopened, it) }
        hashes.forEach { assertEquals(BACKGROUND_RGBA_BYTES.toLong(), Files.size(root.resolve("objects/$it.rgba"))) }
        val disk = Files.walk(root).use { paths -> paths.filter(Files::isRegularFile).mapToLong(Files::size).sum() }
        assertTrue(disk <= 64L * 1024 * 1024 - BackgroundStore.METADATA_RESERVE_BYTES)
        assertEquals(BackgroundSaveStatus.Durable, reopened.persistHue(27307, 0, "independent-latest").status)
        val hueBytes = Files.readAllBytes(root.resolve("appearance.json"))
        assertEquals(BackgroundSaveStatus.Uncertain, reopened.reconcile(BackgroundRecordKind.Pattern, next.operationId, false).status)
        assertArrayEquals(bytes, Files.readAllBytes(root.resolve("pattern-operation.json")))
        assertEquals(BackgroundSaveStatus.Durable, reopened.reconcile(BackgroundRecordKind.Pattern, next.operationId, true).status)
        assertArrayEquals(journal.record.toByteArray(), Files.readAllBytes(root.resolve("selection.json")))
        assertArrayEquals(hueBytes, Files.readAllBytes(root.resolve("appearance.json")))
    }

    @Test fun beforeVisibleRetryRepublishesOriginalAfterBytesAndReadOnlyCheckKeepsJournal() = withFiles { root ->
        val once = java.util.concurrent.atomic.AtomicBoolean(true)
        val files = object : BackgroundFileOps() {
            override fun rename(from: Path, to: Path) {
                if (to.fileName.toString() == "selection.json" && once.compareAndSet(true, false)) throw IOException("Before selection rename")
                super.rename(from, to)
            }
        }
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val hash = installOpaque(store, 81)
        val prior = pattern(hash, 1, "before")
        seedPattern(root, prior)
        val after = pattern(hash, 2, "same-after")
        assertEquals(BackgroundSaveStatus.Uncertain, store.commitPattern(after, 1, beforeDisplay = display(prior)).status)
        val bytes = Files.readAllBytes(root.resolve("pattern-operation.json"))
        val reopened = BackgroundStore({ root }, TEST_SCOPE)
        assertEquals(BackgroundManifestLocation.Before, reopened.restore().recovery!!.location)
        assertEquals(BackgroundSaveStatus.Uncertain, reopened.reconcile(BackgroundRecordKind.Pattern, after.operationId, false).status)
        assertArrayEquals(bytes, Files.readAllBytes(root.resolve("pattern-operation.json")))
        assertEquals(prior, reopened.restore().observedPattern)
        assertEquals(BackgroundSaveStatus.Durable, reopened.persistHue(14564, 0, "latest-before-retry").status)
        assertEquals(BackgroundSaveStatus.Durable, reopened.reconcile(BackgroundRecordKind.Pattern, after.operationId, true).status)
        val journal = backgroundTestJson.decodeFromString<BackgroundPatternPendingRecord>(bytes.decodeToString())
        assertArrayEquals(journal.record.toByteArray(), Files.readAllBytes(root.resolve("selection.json")))
        assertEquals(14564, reopened.restore().hue!!.hue)
    }

    @Test fun legacyBeforeUpgradesOnlyOnExplicitRetryAndLegacyAfterCannotInventPrior() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val hash = installOpaque(store, 82)
        val orphan = installOpaque(store, 83)
        val prior = pattern(hash, 1, "legacy-prior")
        val after = pattern(hash, 2, "legacy-original")
        writeLegacyPattern(root, prior, after, afterVisible = false)
        val v1 = Files.readAllBytes(root.resolve("pattern-operation.json"))
        assertTrue(store.restore().recovery!!.legacy)
        assertEquals(prior, store.restore().pattern)
        assertEquals(BackgroundSaveStatus.Uncertain, store.reconcile(BackgroundRecordKind.Pattern, after.operationId, false).status)
        assertArrayEquals(v1, Files.readAllBytes(root.resolve("pattern-operation.json")))
        files.fail.set("Pattern:upgrade")
        assertEquals(BackgroundSaveStatus.Uncertain, store.reconcile(BackgroundRecordKind.Pattern, after.operationId, true).status)
        val upgraded = backgroundTestJson.decodeFromString<BackgroundPatternPendingRecord>(readBackgroundText(root.resolve("pattern-operation.json")))
        assertEquals(after.operationId, upgraded.operationId)
        assertEquals(prior, store.restore().observedPattern)
        assertEquals(BackgroundSaveStatus.Durable, store.reconcile(BackgroundRecordKind.Pattern, after.operationId, true).status)
        writeLegacyPattern(root, prior, after, afterVisible = true)
        val reopened = BackgroundStore({ root }, TEST_SCOPE)
        val unavailable = reopened.restore()
        assertTrue(unavailable.priorUnavailable && unavailable.patternWorkBlocked)
        assertNull(unavailable.pattern)
        assertEquals(after, unavailable.observedPattern)
        assertNull(unavailable.recovery!!.display)
        val extra = opaquePixels(84)
        assertThrows(IllegalStateException::class.java) { reopened.writeBlob(ByteBuffer.wrap(extra), backgroundSha256(extra)) }
        assertTrue(Files.exists(root.resolve("objects/$orphan.rgba")))
        assertEquals(BackgroundSaveStatus.Durable, reopened.persistHue(27307, 0, "legacy-latest").status)
        assertEquals(BackgroundSaveStatus.Durable, reopened.reconcile(BackgroundRecordKind.Pattern, after.operationId, true).status)
        assertEquals(after, reopened.restore().pattern)
        assertEquals(27307, reopened.restore().hue!!.hue)
    }

    @Test fun corruptOrUnexpectedPatternStateKeepsEvidenceAndIndependentHue() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val hash = installOpaque(store, 85)
        val prior = pattern(hash, 1, "prior")
        val next = pattern(hash, 2, "pending")
        seedPattern(root, prior)
        files.fail.set("Pattern:publish")
        assertEquals(BackgroundSaveStatus.Uncertain, store.commitPattern(next, 1, beforeDisplay = display(prior)).status)
        val journal = Json.parseToJsonElement(readBackgroundText(root.resolve("pattern-operation.json"))).jsonObject
        val invalid = listOf(
            JsonObject(journal + ("before" to JsonPrimitive("0".repeat(64)))).toString(),
            JsonObject(journal - "beforeDisplay").toString(),
            JsonObject(journal + ("scope" to JsonPrimitive("other.install"))).toString(),
            JsonObject(journal + ("schema" to JsonPrimitive(9))).toString(),
            " ".repeat(BackgroundStore.MAX_PATTERN_JOURNAL_BYTES + 1),
            "[".repeat(9) + "]".repeat(9),
        )
        invalid.forEachIndexed { index, value ->
            writeBackgroundText(root.resolve("pattern-operation.json"), value)
            val reopened = BackgroundStore({ root }, TEST_SCOPE)
            val restored = reopened.restore()
            assertTrue(restored.priorUnavailable && restored.patternWorkBlocked)
            assertNull(restored.pattern)
            assertEquals(BackgroundSaveStatus.Blocked, restored.pending.single().status)
            assertEquals(BackgroundSaveStatus.Blocked, reopened.reconcile(BackgroundRecordKind.Pattern, "pending", true).status)
            assertEquals(value, readBackgroundText(root.resolve("pattern-operation.json")))
            assertEquals(BackgroundSaveStatus.Durable, reopened.persistHue(index, index.toLong(), "corrupt-hue-$index").status)
            val extra = opaquePixels(86)
            assertThrows(IllegalStateException::class.java) { reopened.writeBlob(ByteBuffer.wrap(extra), backgroundSha256(extra)) }
            assertTrue(Files.exists(root.resolve("objects/$hash.rgba")))
        }
        writeBackgroundText(root.resolve("pattern-operation.json"), journal.toString())
        val unexpected = prior.copy(revision = 3, operationId = "external")
        seedPattern(root, unexpected)
        val reopened = BackgroundStore({ root }, TEST_SCOPE)
        assertTrue(reopened.restore().patternWorkBlocked)
        assertEquals(BackgroundManifestLocation.Unexpected, reopened.restore().recovery!!.location)
        assertEquals(prior, reopened.restore().pattern)
        assertEquals(unexpected, reopened.restore().observedPattern)
        assertEquals(BackgroundSaveStatus.Blocked, reopened.reconcile(BackgroundRecordKind.Pattern, "pending", true).status)
        assertEquals(unexpected, reopened.restore().observedPattern)
    }

    @Test fun metadataAndEntryBoundsRejectBeforePublicationWithoutDeletingEvidence() = withFiles { root ->
        val store = BackgroundStore({ root }, TEST_SCOPE)
        val hash = installOpaque(store, 92)
        val prior = pattern(hash, 1, "prior")
        val tooLarge = backgroundTestJson.encodeToString(prior) + " ".repeat(BackgroundStore.MAX_RECORD_BYTES)
        seedPattern(root, prior, tooLarge)
        assertEquals(BackgroundSaveStatus.Blocked, store.commitPattern(pattern(hash, 2, "rejected"), 1, beforeDisplay = display(prior)).status)
        assertEquals(tooLarge, readBackgroundText(root.resolve("selection.json")))
        assertFalse(Files.exists(root.resolve("pattern-operation.json")))
        seedPattern(root, prior)
        // Include both namespace and files in the existing 1024-entry admission bound.
        repeat(1021) { Files.write(root.resolve("evidence-$it"), byteArrayOf(1)) }
        val extra = opaquePixels(93)
        val extraHash = backgroundSha256(extra)
        assertThrows(IllegalArgumentException::class.java) { store.writeBlob(ByteBuffer.wrap(extra), extraHash) }
        assertFalse(Files.exists(root.resolve("objects/$extraHash.next")))
        assertFalse(Files.exists(root.resolve("objects/$extraHash.rgba")))
        assertEquals(BackgroundSaveStatus.NotPublished, store.persistHue(14564, 0, "full-entry-hue").status)
        assertTrue(Files.exists(root.resolve("evidence-0")))
        assertTrue(Files.exists(root.resolve("objects/$hash.rgba")))
    }

    @Test fun failedCleanupDirectorySyncKeepsAllJournalDependenciesPinnedUntilDeletionIsDurable() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val hashes = (101..107).map { installOpaque(store, it) }
        val prior = pattern(hashes[0], 1, "cleanup-prior").copy(normal = hashes[1], reduced = hashes[2])
        seedPattern(root, prior)
        val preview = display(prior).copy(image = hashes[3])
        val next = pattern(hashes[4], 2, "cleanup-durable").copy(normal = hashes[5], reduced = hashes[6])
        files.fail.set("Pattern:journal-cleanup")
        val outcome = store.commitPattern(next, 1, beforeDisplay = preview)
        assertEquals(BackgroundSaveStatus.Durable, outcome.status)
        assertTrue(outcome.message!!.contains("journal-cleanup"))
        assertFalse(Files.exists(root.resolve("pattern-operation.json")))
        // Directory sync failed after unlink: crash may resurrect that old journal.
        // Force actual byte-cap pruning before retrying cleanup.
        (108..112).forEach { installOpaque(store, it) }
        hashes.forEach { assertTrue("Cleanup debt must pin $it", Files.exists(root.resolve("objects/$it.rgba"))) }
        assertEquals(next, store.restore().pattern)
        assertEquals(BackgroundSaveStatus.Durable, store.persistHue(27307, 0, "cleanup-hue").status)
        val hue = Files.readAllBytes(root.resolve("appearance.json"))
        assertEquals(BackgroundSaveStatus.Durable, store.reconcile(BackgroundRecordKind.Pattern, next.operationId, true).status)
        assertArrayEquals(hue, Files.readAllBytes(root.resolve("appearance.json")))
        (113..117).forEach { installOpaque(store, it) }
        assertTrue(hashes.take(4).any { !Files.exists(root.resolve("objects/$it.rgba")) })
        hashes.drop(4).forEach { assertTrue(Files.exists(root.resolve("objects/$it.rgba"))) }
    }

    private fun display(record: BackgroundPatternRecord) = BackgroundDisplayRecord(record.structureIdentity, record.revision, record.normal, record.material)
    private fun pattern(blob: String, revision: Long, operation: String) = BackgroundWorker.defaultRecord(TEST_SCOPE).copy(
        revision = revision, operationId = operation, transported = blob, normal = blob, reduced = blob)
    private fun installOpaque(store: BackgroundStore, red: Int): String {
        val bytes = opaquePixels(red); val hash = backgroundSha256(bytes)
        store.writeBlob(ByteBuffer.wrap(bytes), hash); return hash
    }
    private fun withFiles(body: (Path) -> Unit) { val root = Files.createTempDirectory("background-store"); try { body(root) } finally { deleteTree(root) } }
}

internal class FaultFiles : BackgroundFileOps() {
    val fail = AtomicReference<String?>(null)
    override fun syncDirectory(path: Path, phase: String) {
        val expected = fail.get()
        if (expected == phase && fail.compareAndSet(expected, null)) throw IOException("Injected $phase directory sync failure after rename")
        super.syncDirectory(path, phase)
    }
}

// Existing durable state is a fixture, not a user Use with an invented null preimage.
internal fun seedPattern(root: Path, record: BackgroundPatternRecord, exact: String = backgroundTestJson.encodeToString(record)) {
    Files.write(root.resolve("selection.json"), exact.toByteArray())
}
internal val backgroundTestJson = Json { encodeDefaults = true }
internal fun writeLegacyPattern(root: Path, before: BackgroundPatternRecord, after: BackgroundPatternRecord, afterVisible: Boolean) {
    val prior = backgroundTestJson.encodeToString(before)
    val next = backgroundTestJson.encodeToString(after)
    seedPattern(root, if (afterVisible) after else before)
    val pending = BackgroundPendingRecord(scope = TEST_SCOPE, kind = BackgroundRecordKind.Pattern, operationId = after.operationId,
        before = backgroundSha256(prior.toByteArray()), after = backgroundSha256(next.toByteArray()), record = next,
        blobs = listOf(after.transported, after.normal, after.reduced).distinct())
    Files.write(root.resolve("pattern-operation.json"), backgroundTestJson.encodeToString(pending).toByteArray())
}

internal fun readBackgroundText(path: Path) = Files.readAllBytes(path).decodeToString()
internal fun writeBackgroundText(path: Path, value: String) { Files.write(path, value.toByteArray()) }
