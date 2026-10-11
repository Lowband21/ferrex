package com.ferrex.android.core.appearance

import com.ferrex.android.core.appearance.background.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.Paths
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/** Real kernel jobs and real files; only the Android Bitmap syscall port is replaced. */
class BackgroundWorkerTest {
    @Test fun initializationRetryDoesNotReplayUncertainDefaultPublication() {
        val files = FaultFiles().apply { fail.set("Pattern:publish") }
        val bitmapFault = AtomicBoolean()
        val probe = RuntimeProbe()
        RuntimeFixture(probe = probe, files = files, beforeBitmap = {
            if (bitmapFault.compareAndSet(false, true)) error("Injected initial bitmap allocation failure")
        }).use { fixture ->
            val repo = fixture.repository
            repo.start()
            eventually { repo.state.value.initializationRetryAvailable && repo.state.value.selectedImage != null }
            val journal = Files.readAllBytes(fixture.root.resolve("pattern-operation.json"))
            val selection = Files.readAllBytes(fixture.root.resolve("selection.json"))
            val exact = repo.state.value.patternSave!!.operationId
            assertEquals(BackgroundSaveStatus.Uncertain, repo.state.value.patternSave!!.status)
            assertTrue(repo.state.value.selectedFallback)
            repo.retryWork()
            eventually { repo.state.value.initialized && !repo.state.value.selectedFallback }
            assertEquals(BackgroundSaveStatus.Uncertain, repo.state.value.patternSave!!.status)
            assertTrue(repo.state.value.acceptedUse)
            assertArrayEquals(journal, Files.readAllBytes(fixture.root.resolve("pattern-operation.json")))
            assertArrayEquals(selection, Files.readAllBytes(fixture.root.resolve("selection.json")))
            repo.retryOperation(BackgroundRecordKind.Pattern, exact)
            eventually { repo.state.value.patternSave?.status == BackgroundSaveStatus.Durable && !repo.state.value.acceptedUse }
            assertEquals(exact, repo.state.value.patternSave!!.operationId)
            assertEquals(0, fixture.draws.get())
            assertTrue(probe.structureSeeds.isEmpty())
            assertEquals(1, fixture.threadIds.size)
        }
    }
    @Test fun initializationFaultsKeepFallbackAndRecoverOnExplicitRetry() {
        for (fault in listOf("create", "sync", "default-write")) {
            val root = Files.createTempDirectory("background-initialization-$fault")
            val once = AtomicBoolean()
            val files = object : BackgroundFileOps() {
                override fun write(path: Path, bytes: ByteBuffer, checkpoint: () -> Unit) {
                    if (fault == "default-write" && path.parent.fileName.toString() == "objects" && once.compareAndSet(false, true)) {
                        Files.write(path, byteArrayOf(1, 2, 3))
                        throw java.io.IOException("Injected initial default partial write")
                    }
                    super.write(path, bytes, checkpoint)
                }
                override fun syncDirectory(path: Path, phase: String) {
                    if (fault == "sync" && phase == "store:create-root" && once.compareAndSet(false, true)) throw java.io.IOException("Injected initial namespace sync")
                    super.syncDirectory(path, phase)
                }
            }
            if (fault == "create") Files.write(root.resolve("objects"), byteArrayOf(1))
            val probe = RuntimeProbe()
            RuntimeFixture(root = root, probe = probe, files = files).use { fixture ->
                val repo = fixture.repository
                repo.start()
                eventually { repo.state.value.issue?.contains("initialization failed") == true }
                eventually(1000) { repo.state.value.selectedImage != null }
                assertFalse(repo.state.value.initialized)
                assertTrue(repo.state.value.initializationRetryAvailable)
                assertTrue(repo.state.value.selectedFallback)
                assertFalse(Files.exists(root.resolve("selection.json")))
                assertFalse(Files.exists(root.resolve("pattern-operation.json")))
                repo.setHue(27307)
                assertEquals(27307, repo.state.value.hue)
                if (fault == "create") Files.delete(root.resolve("objects"))
                repo.retryWork()
                eventually { repo.state.value.initialized && repo.state.value.selectedRenderedHue == 27307 && repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
                assertFalse(repo.state.value.selectedFallback)
                assertFalse(repo.state.value.initializationRetryAvailable)
                assertNull(repo.state.value.issue)
                assertEquals(listOf(104729L), probe.structureSeeds.toList())
                assertEquals(0, fixture.draws.get())
                assertEquals(1, fixture.threadIds.size)
                fixture.stop()
                val restored = BackgroundStore({ root }, TEST_SCOPE).restore()
                assertEquals(27307, restored.hue!!.hue)
                assertEquals(DEFAULT_TRANSPORTED, restored.pattern!!.transported)
                assertTrue(restored.pending.isEmpty())
            }
        }
    }
    @Test fun coalescesHueForBothTargetsOnOneThreadWithoutRerolling() {
        val probe = RuntimeProbe()
        RuntimeFixture(probe = probe).use { fixture ->
            val repo = fixture.repository
            repo.start(); repo.start()
            eventually { repo.state.value.selectedImage != null }
            val gate = probe.gateStructure(7)
            assertTrue(repo.regenerate())
            assertTrue(gate.entered.await(5, TimeUnit.SECONDS))
            repo.setHue(14564); repo.setHue(27307)
            gate.release.countDown()
            eventually { repo.state.value.selectedRenderedHue == 27307 && repo.state.value.candidateRenderedHue == 27307 }
            assertEquals(1, fixture.draws.get())
            assertEquals("00000007", repo.state.value.candidate!!.pattern.structure.seed)
            assertEquals(BackgroundSaveStatus.Durable, repo.state.value.hueSave!!.status)
            assertTrue(probe.structureSeeds.all { it == 7L || it == 104729L })
            assertEquals(setOf("FerrexBackground"), fixture.threads.toSet())
            assertTrue(probe.materialHues.contains(27307))
            assertFalse(probe.materialHues.contains(14564))
        }
    }

    @Test fun cancelDiscardsLateRealCompletionAndKeepsHue() {
        val probe = RuntimeProbe()
        RuntimeFixture(probe = probe).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            val selected = repo.state.value.selected!!.identity
            val gate = probe.gateStructure(7, atFinish = true)
            repo.regenerate(); assertTrue(gate.entered.await(5, TimeUnit.SECONDS))
            repo.setHue(14564); assertTrue(repo.cancelCandidate())
            gate.release.countDown()
            eventually { repo.state.value.selectedRenderedHue == 14564 && repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
            assertNull(repo.state.value.candidate)
            assertNull(repo.state.value.candidateImage)
            assertEquals(selected, repo.state.value.selected!!.identity)
            assertEquals(14564, repo.state.value.hue)
            fixture.stop()
            assertEquals(14564, BackgroundStore({ fixture.root }, TEST_SCOPE).restore().hue!!.hue)
        }
    }

    @Test fun failureFromCancelledJobDoesNotPoisonReplacement() {
        val probe = RuntimeProbe()
        RuntimeFixture(probe = probe).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            val gate = probe.gateStructure(7, fail = true)
            repo.regenerate(); assertTrue(gate.entered.await(5, TimeUnit.SECONDS))
            repo.cancelCandidate(); repo.regenerate()
            gate.release.countDown()
            eventually { repo.state.value.candidateRenderedHue == 0 }
            assertEquals("00000008", repo.state.value.candidate!!.pattern.structure.seed)
            assertNull(repo.state.value.issue)
            assertTrue(probe.closes.get() > 0)
        }
    }

    @Test fun deadlineClosesJobAndDoesNotPublishCandidate() {
        val ticks = AtomicLong(0)
        val probe = RuntimeProbe()
        RuntimeFixture(probe = probe, clock = { ticks.getAndAdd(TimeUnit.SECONDS.toNanos(21)) }).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            val before = repo.state.value.selected
            repo.regenerate()
            eventually { repo.state.value.issue?.contains("deadline") == true }
            assertNull(repo.state.value.candidate)
            assertEquals(before, repo.state.value.selected)
            assertEquals(1, probe.structureSeeds.size)
            assertEquals(1, probe.closes.get())
        }
    }

    @Test fun unsupportedSavedAlgorithmDisplaysVerifiedBytesButCannotRecolor() {
        val root = Files.createTempDirectory("background-historical")
        try {
            val store = BackgroundStore({ root }, TEST_SCOPE)
            val normal = runtimeAsset("background-default/source-flow-fixed-v1/normal.rgba", BACKGROUND_RGBA_BYTES)
            val reduced = runtimeAsset("background-default/source-flow-fixed-v1/reduced.rgba", BACKGROUND_RGBA_BYTES)
            store.writeBlob(ByteBuffer.wrap(normal), DEFAULT_NORMAL); store.writeBlob(ByteBuffer.wrap(reduced), DEFAULT_REDUCED)
            val record = BackgroundWorker.defaultRecord(TEST_SCOPE).copy(structure = StructureRecipe.create(7).copy(algorithm = "historical-flow"), transported = DEFAULT_NORMAL)
            seedPattern(root, record)
            val probe = RuntimeProbe()
            RuntimeFixture(root = root, probe = probe, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedImage != null }
                assertFalse(repo.state.value.selectedFallback)
                assertEquals(0, probe.structureSeeds.size)
                repo.setHue(27307)
                eventually { repo.state.value.issue?.contains("Unsupported structure") == true && repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
                assertEquals(27307, repo.state.value.hue)
                assertEquals(0, repo.state.value.selectedRenderedHue)
                assertEquals(record.structureIdentity, repo.state.value.selected!!.identity)
                assertEquals(0, probe.structureSeeds.size)
            }
        } finally { deleteTree(root) }
    }

    @Test fun corruptTransportRecoversOnlyExactSavedRecipeAndHash() {
        val root = Files.createTempDirectory("background-exact-recovery")
        try {
            RuntimeFixture(root = root, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedImage != null }
                repo.setHue(14564)
                eventually { repo.state.value.selectedRenderedHue == 14564 }
            }
            Files.write(root.resolve("objects/$DEFAULT_TRANSPORTED.rgba"), byteArrayOf(0))
            val probe = RuntimeProbe()
            RuntimeFixture(root = root, probe = probe, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedRenderedHue == 14564 }
                repo.setHue(27307)
                eventually { repo.state.value.selectedRenderedHue == 27307 }
                assertEquals(listOf(104729L), probe.structureSeeds.toList())
                assertEquals(0, fixture.draws.get())
                assertEquals(DEFAULT_TRANSPORTED, repo.state.value.selected!!.transported)
                assertNull(repo.state.value.issue)
                fixture.stop()
                val store = BackgroundStore({ root }, TEST_SCOPE)
                assertEquals(DEFAULT_TRANSPORTED, backgroundSha256(store.readBlob(DEFAULT_TRANSPORTED)))
                assertEquals(27307, store.restore().hue!!.hue)
                assertEquals(1, store.restore().pattern!!.revision)
            }
        } finally { deleteTree(root) }
    }

    @Test fun legacyAfterAndCorruptJournalUseMarkedFallbackWithoutNumericalWorkOrHueRollback() {
        val root = Files.createTempDirectory("background-unavailable-prior")
        try {
            val original = interruptedPattern(root)
            val before = backgroundTestJson.decodeFromString<BackgroundPatternRecord>(original.beforeRecord!!)
            val after = backgroundTestJson.decodeFromString<BackgroundPatternRecord>(original.record)
            for (corrupt in listOf(false, true)) {
                writeLegacyPattern(root, before, after, afterVisible = true)
                if (corrupt) writeBackgroundText(root.resolve("pattern-operation.json"), "{\"schema\":99}")
                val evidence = Files.readAllBytes(root.resolve("pattern-operation.json"))
                val probe = RuntimeProbe()
                RuntimeFixture(root = root, probe = probe, deleteRoot = false).use { fixture ->
                    val repo = fixture.repository
                    repo.start(); eventually { repo.state.value.selectedImage != null }
                    assertTrue(repo.state.value.priorSelectionUnavailable)
                    assertTrue(repo.state.value.selectedFallback)
                    assertNull(repo.state.value.selected)
                    assertNull(repo.state.value.displayedPattern)
                    assertNull(repo.state.value.selectedRenderedHue)
                    assertEquals(DEFAULT_NORMAL, repo.state.value.selectedImage!!.identity.substringAfterLast(':'))
                    assertEquals(after.structureIdentity, repo.state.value.observedSelection!!.identity)
                    repo.setHue(if (corrupt) 27307 else 14564)
                    eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
                    repo.retryWork()
                    repo.checkOperation(BackgroundRecordKind.Pattern, after.operationId)
                    eventually { repo.state.value.patternSave?.message != null }
                    assertArrayEquals(evidence, Files.readAllBytes(root.resolve("pattern-operation.json")))
                    assertTrue(probe.structureSeeds.isEmpty())
                    assertTrue(probe.materialHues.isEmpty())
                    assertEquals(0, fixture.draws.get())
                    assertEquals(1, fixture.threadIds.size)
                    if (!corrupt) {
                        repo.retryOperation(BackgroundRecordKind.Pattern, after.operationId)
                        eventually { repo.state.value.patternSave?.status == BackgroundSaveStatus.Durable && repo.state.value.selectedRenderedHue == 14564 }
                        assertEquals(after.structureIdentity, repo.state.value.displayedPattern!!.identity)
                        assertFalse(repo.state.value.priorSelectionUnavailable)
                        assertTrue(probe.structureSeeds.isEmpty())
                    } else assertEquals(BackgroundSaveStatus.Blocked, repo.state.value.patternSave!!.status)
                }
            }
        } finally { deleteTree(root) }
    }

    @Test fun legacyBeforeRecolorsExactPriorAndUpgradesSameOperationBeforeRepublishing() {
        val root = Files.createTempDirectory("background-legacy-before")
        try {
            val original = interruptedPattern(root)
            val before = backgroundTestJson.decodeFromString<BackgroundPatternRecord>(original.beforeRecord!!)
            val after = backgroundTestJson.decodeFromString<BackgroundPatternRecord>(original.record)
            writeLegacyPattern(root, before, after, afterVisible = false)
            val legacy = Files.readAllBytes(root.resolve("pattern-operation.json"))
            val files = FaultFiles()
            val probe = RuntimeProbe()
            RuntimeFixture(root = root, probe = probe, files = files, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedImage != null }
                assertEquals(before.structureIdentity, repo.state.value.displayedPattern!!.identity)
                assertTrue(repo.state.value.recovery!!.legacy)
                assertTrue(repo.state.value.issue!!.contains("did not record"))
                repo.checkOperation(BackgroundRecordKind.Pattern, original.operationId)
                eventually { repo.state.value.patternSave?.message?.contains("Prior record") == true }
                assertArrayEquals(legacy, Files.readAllBytes(root.resolve("pattern-operation.json")))
                assertTrue(probe.structureSeeds.isEmpty())
                repo.setHue(14564)
                eventually { repo.state.value.selectedRenderedHue == 14564 && repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
                assertEquals(listOf(104729L), probe.structureSeeds.toList())
                assertEquals(0, fixture.draws.get())
                val actualPreview = repo.state.value.selectedImage!!.identity.substringAfterLast(':')
                files.fail.set("Pattern:upgrade")
                repo.retryOperation(BackgroundRecordKind.Pattern, original.operationId)
                eventually { repo.state.value.patternSave?.message?.contains("Pattern:upgrade") == true }
                val upgraded = backgroundTestJson.decodeFromString<BackgroundPatternPendingRecord>(readBackgroundText(root.resolve("pattern-operation.json")))
                assertEquals(original.operationId, upgraded.operationId)
                assertEquals(original.after, upgraded.after)
                assertEquals(actualPreview, upgraded.beforeDisplay.image)
                assertEquals(14564, upgraded.beforeDisplay.material.hueTurnU16)
                assertEquals(before.structureIdentity, repo.state.value.selected!!.identity)
                assertFalse(repo.state.value.recovery!!.legacy)
                repo.retryOperation(BackgroundRecordKind.Pattern, original.operationId)
                eventually { repo.state.value.patternSave?.status == BackgroundSaveStatus.Durable && repo.state.value.displayedPattern?.identity == after.structureIdentity && repo.state.value.selectedRenderedHue == 14564 }
                assertEquals(listOf(104729L), probe.structureSeeds.toList())
                assertEquals(1, fixture.threadIds.size)
            }
        } finally { deleteTree(root) }
    }

    @Test fun explicitOwnerStopIsObservedBetweenBlobChunks() {
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        val once = AtomicBoolean()
        val files = object : BackgroundFileOps() {
            override fun write(path: Path, bytes: ByteBuffer, checkpoint: () -> Unit) {
                super.write(path, bytes) {
                    if (path.parent.fileName.toString() == "objects" && once.compareAndSet(false, true)) {
                        entered.countDown(); check(release.await(10, TimeUnit.SECONDS))
                    }
                    checkpoint()
                }
            }
        }
        RuntimeFixture(files = files).use { fixture ->
            fixture.repository.start(); assertTrue(entered.await(5, TimeUnit.SECONDS))
            fixture.repository.close(); release.countDown()
            assertTrue(fixture.repository.awaitStopped())
            assertFalse(Files.exists(fixture.root.resolve("selection.json")))
            assertNull(fixture.repository.state.value.selectedImage)
        }
    }
}

internal const val TEST_SCOPE = "com.ferrex.android.test"
internal fun eventually(timeout: Long = 15000, condition: () -> Boolean) {
    val end = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeout)
    while (!condition()) {
        if (System.nanoTime() >= end) throw AssertionError("Timed out waiting for background state")
        Thread.sleep(5)
    }
}
internal fun deleteTree(root: Path) { Files.walk(root).use { it.sorted(Comparator.reverseOrder()).forEach(Files::deleteIfExists) } }
internal fun runtimeAsset(name: String, length: Int): ByteArray {
    val stream = BackgroundWorkerTest::class.java.classLoader!!.getResourceAsStream(name)
    val bytes = if (stream != null) stream.use { it.readBytes() } else {
        var directory: Path? = Paths.get("").toAbsolutePath()
        var found: Path? = null
        while (directory != null && found == null) {
            for (relative in listOf("src/main/assets", "app/src/main/assets", "mobile/android/app/src/main/assets")) {
                val path = directory.resolve(relative).resolve(name)
                if (Files.isRegularFile(path)) { found = path; break }
            }
            directory = directory.parent
        }
        Files.readAllBytes(requireNotNull(found) { "Missing product asset $name" })
    }
    require(bytes.size == length) { "Asset length $name" }
    return bytes
}

internal class RuntimeGate(val seed: Long, val atFinish: Boolean, val fail: Boolean) {
    val entered = CountDownLatch(1); val release = CountDownLatch(1)
    val used = AtomicBoolean(false)
    fun hold() { entered.countDown(); check(release.await(10, TimeUnit.SECONDS)); if (fail) error("Old controlled job failure") }
}
internal class RuntimeProbe {
    val structureSeeds = CopyOnWriteArrayList<Long>()
    val materialHues = CopyOnWriteArrayList<Int>()
    val closes = AtomicInteger()
    var gate: RuntimeGate? = null
    fun gateStructure(seed: Long, atFinish: Boolean = false, fail: Boolean = false) = RuntimeGate(seed, atFinish, fail).also { gate = it }
    fun engine(asset: (String, Int) -> ByteArray, thread: () -> Unit): BackgroundEngine {
        val real = KernelBackgroundEngine(asset)
        fun <T> task(realTask: BackgroundTask<T>, hold: RuntimeGate?): BackgroundTask<T> = object : BackgroundTask<T> {
            override fun advance(): BackgroundProgress { thread(); if (hold != null && !hold.atFinish && hold.used.compareAndSet(false, true)) hold.hold(); return realTask.advance() }
            override fun finish(): T { thread(); if (hold != null && hold.atFinish && hold.used.compareAndSet(false, true)) hold.hold(); return realTask.finish() }
            override fun close() { thread(); closes.incrementAndGet(); realTask.close() }
        }
        return object : BackgroundEngine {
            override fun structure(recipe: StructureRecipe): BackgroundTask<TransportedSource> {
                thread(); structureSeeds.add(recipe.seedValue())
                return task(real.structure(recipe), gate?.takeIf { it.seed == recipe.seedValue() })
            }
            override fun material(source: TransportedSource, hue: Int): BackgroundTask<BackgroundMaterialPixels> {
                thread(); materialHues.add(hue); return task(real.material(source, hue), null)
            }
        }
    }
}
internal class TestPixelSurface(private val thread: () -> Unit = {}) : BackgroundPixelSurface {
    override val image = Any()
    override val allocationBytes = BACKGROUND_RGBA_BYTES.toLong()
    var rows = 0; var first = 0; var last = 0; var discarded = false
    override fun row(y: Int, argb: IntArray) { thread(); require(!discarded); require(y == rows++); if (y == 0) first = argb[0]; last = argb.last() }
    override fun discardUnpublished() { thread(); discarded = true }
}
internal class RuntimeFixture(
    val root: Path = Files.createTempDirectory("background-runtime"),
    probe: RuntimeProbe = RuntimeProbe(), files: BackgroundFileOps? = null,
    clock: () -> Long = System::nanoTime, private val deleteRoot: Boolean = true,
    beforeAsset: (String) -> Unit = {}, beforeBitmap: () -> Unit = {},
) : AutoCloseable {
    val threads = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()
    val threadIds = java.util.concurrent.ConcurrentHashMap.newKeySet<Long>()
    val draws = AtomicInteger()
    private fun thread() { threads.add(Thread.currentThread().name); threadIds.add(Thread.currentThread().id) }
    val repository = BackgroundRepository(TEST_SCOPE, { events -> BackgroundWorker(scope = TEST_SCOPE,
        storeFactory = { checkpoint -> thread(); BackgroundStore({ thread(); root }, TEST_SCOPE, files ?: object : BackgroundFileOps() {
            override fun write(path: Path, bytes: ByteBuffer, checkpoint: () -> Unit) { thread(); super.write(path, bytes, checkpoint) }
            override fun rename(from: Path, to: Path) { thread(); super.rename(from, to) }
            override fun syncDirectory(path: Path, phase: String) { thread(); super.syncDirectory(path, phase) }
            override fun delete(path: Path) { thread(); super.delete(path) }
        }, checkpoint = checkpoint) },
        asset = { name, length -> thread(); beforeAsset(name); runtimeAsset(name, length) }, events = events,
        bitmapFactory = { thread(); BackgroundBitmapAdapter({ beforeBitmap(); thread(); TestPixelSurface(::thread) }, limitBytes = 96L * 1024 * 1024) },
        engineFactory = { probe.engine(it, ::thread) }, clock = clock,
    ) }, seed = { 6L + draws.incrementAndGet() })
    fun stop() { repository.close(); check(repository.awaitStopped()) }
    override fun close() { stop(); if (deleteRoot) deleteTree(root) }
}

internal fun interruptedPattern(root: Path): BackgroundPatternPendingRecord {
    val files = FaultFiles()
    RuntimeFixture(root = root, files = files, deleteRoot = false).use { fixture ->
        val repo = fixture.repository
        repo.start(); eventually { repo.state.value.selectedImage != null }
        repo.regenerate(); eventually { repo.state.value.candidateRenderedHue == 0 }
        files.fail.set("Pattern:publish")
        check(repo.useCandidate(repo.state.value.candidate!!.pattern.identity))
        eventually { repo.state.value.recovery != null }
    }
    return backgroundTestJson.decodeFromString(readBackgroundText(root.resolve("pattern-operation.json")))
}
