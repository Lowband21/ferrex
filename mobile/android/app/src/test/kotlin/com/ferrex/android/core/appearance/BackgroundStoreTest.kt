package com.ferrex.android.core.appearance

import com.ferrex.android.core.appearance.background.*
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
        assertEquals(BackgroundSaveStatus.Durable, store.commitPattern(first, 0).status)
        files.fail.set("Pattern:publish")
        val replacement = pattern(blob, 2, "use-exact")
        assertEquals(BackgroundSaveStatus.Uncertain, store.commitPattern(replacement, 1).status)
        // The rename happened: claiming that the prior selection necessarily survived is false.
        assertEquals(replacement, store.restore().pattern)
        assertEquals(BackgroundSaveStatus.Durable, store.persistHue(14564, 0, "hue-one").status)
        assertEquals(BackgroundSaveStatus.Durable, store.persistHue(27307, 1, "hue-two").status)
        val reopened = BackgroundStore({ root }, TEST_SCOPE)
        assertEquals("use-exact", reopened.restore().pending.single().operationId)
        assertEquals(BackgroundSaveStatus.Uncertain, reopened.reconcile(BackgroundRecordKind.Pattern, "use-exact", false).status)
        assertEquals(BackgroundSaveStatus.Uncertain, reopened.reconcile(BackgroundRecordKind.Pattern, "wrong-operation", true).status)
        assertEquals(BackgroundSaveStatus.Durable, reopened.reconcile(BackgroundRecordKind.Pattern, "use-exact", true).status)
        assertEquals(27307, reopened.restore().hue!!.hue)
        assertEquals(replacement, reopened.restore().pattern)
        assertTrue(reopened.restore().pending.isEmpty())
    }

    @Test fun bothJournalsSurviveAndCanFinalizeIndependently() = withFiles { root ->
        val files = FaultFiles()
        val store = BackgroundStore({ root }, TEST_SCOPE, files)
        val blob = installOpaque(store, 23)
        files.fail.set("Hue:publish")
        assertEquals(BackgroundSaveStatus.Uncertain, store.persistHue(14564, 0, "hue-pending").status)
        files.fail.set("Pattern:publish")
        assertEquals(BackgroundSaveStatus.Uncertain, store.commitPattern(pattern(blob, 1, "pattern-pending"), 0).status)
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
        val store = BackgroundStore({ root }, TEST_SCOPE, cap = 2L * BACKGROUND_RGBA_BYTES + 256 * 1024)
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
        assertEquals(BackgroundSaveStatus.Durable, store.commitPattern(record, 0).status)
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
