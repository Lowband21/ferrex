package com.ferrex.android.core.appearance

import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class BackgroundRepositoryTest {
    @Test fun hueFailureBeforeJournalCanBeRetriedWithExactOperation() {
        for (partial in listOf(false, true)) {
            val files = EarlyHueWriteFault(partial)
            RuntimeFixture(files = files).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedImage != null }
                repo.setHue(14564)
                eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.NotPublished }
                val exact = repo.state.value.hueSave!!.operationId
                assertFalse(Files.exists(fixture.root.resolve("hue-operation.json")))
                assertFalse(Files.exists(fixture.root.resolve("appearance.json")))
                repo.retryOperation(BackgroundRecordKind.Hue, exact)
                eventually { repo.state.value.hueSave?.status in setOf(BackgroundSaveStatus.Durable, BackgroundSaveStatus.Blocked) }
                assertEquals(BackgroundSaveStatus.Durable, repo.state.value.hueSave!!.status)
                assertEquals(exact, repo.state.value.hueSave!!.operationId)
                assertEquals(2, files.journals.size)
                assertArrayEquals(files.journals[0], files.journals[1])
                fixture.stop()
                val restored = BackgroundStore({ fixture.root }, TEST_SCOPE).restore()
                assertEquals(14564, restored.hue!!.hue)
                assertEquals(1, restored.hue.revision)
                assertEquals(exact, restored.hue.operationId)
            }
        }
    }

    @Test fun retryWorkCanRetryKnownUnpublishedHueAndNewHueSupersedesItSafely() {
        RuntimeFixture(files = EarlyHueWriteFault(true)).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            repo.setHue(14564)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.NotPublished }
            val exact = repo.state.value.hueSave!!.operationId
            repo.checkOperation(BackgroundRecordKind.Hue, exact)
            eventually { repo.state.value.hueSave?.message?.contains("explicit retry") == true }
            assertEquals(BackgroundSaveStatus.NotPublished, repo.state.value.hueSave!!.status)
            repo.retryWork()
            eventually(3000) { repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
            assertEquals(exact, repo.state.value.hueSave!!.operationId)
            repo.setHue(27307)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
            repo.retryOperation(BackgroundRecordKind.Hue, exact)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Blocked }
            fixture.stop()
            assertEquals(27307, BackgroundStore({ fixture.root }, TEST_SCOPE).restore().hue!!.hue)
            assertEquals(27307, repo.state.value.hue)
        }
        RuntimeFixture(files = EarlyHueWriteFault(false)).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            repo.setHue(14564)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.NotPublished }
            val obsolete = repo.state.value.hueSave!!.operationId
            repo.setHue(27307)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
            repo.retryOperation(BackgroundRecordKind.Hue, obsolete)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Blocked }
            fixture.stop()
            assertEquals(27307, BackgroundStore({ fixture.root }, TEST_SCOPE).restore().hue!!.hue)
        }
    }

    @Test fun retryWorkDoesNotReplayUncertainHueAndExactRetryPreservesLatestHue() {
        val files = FaultFiles()
        RuntimeFixture(files = files).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            files.fail.set("Hue:publish")
            repo.setHue(14564)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Uncertain }
            val exact = repo.state.value.hueSave!!.operationId
            val journal = Files.readAllBytes(fixture.root.resolve("hue-operation.json"))
            repo.retryWork(); repo.setHue(27307)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Blocked }
            repo.retryWork(); repo.checkOperation(BackgroundRecordKind.Hue, exact)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Uncertain }
            assertArrayEquals(journal, Files.readAllBytes(fixture.root.resolve("hue-operation.json")))
            repo.retryOperation(BackgroundRecordKind.Hue, exact)
            eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable && repo.state.value.selectedRenderedHue == 27307 }
            fixture.stop()
            val restored = BackgroundStore({ fixture.root }, TEST_SCOPE).restore()
            assertEquals(27307, restored.hue!!.hue)
            assertEquals(2, restored.hue.revision)
            assertEquals(27307, repo.state.value.hue)
        }
    }
    @Test fun earlyHueSurvivesRestoreAndCancelWithoutAnyViewSubscriber() {
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        val once = AtomicBoolean()
        RuntimeFixture(beforeAsset = {
            if (once.compareAndSet(false, true)) { entered.countDown(); check(release.await(10, TimeUnit.SECONDS)) }
        }).use { fixture ->
            assertTrue(fixture.threads.isEmpty()) // Construction performs no asset/file/Bitmap work.
            val repo = fixture.repository
            repo.start(); assertTrue(entered.await(5, TimeUnit.SECONDS))
            repo.setHue(14564)
            assertEquals(14564, repo.state.value.hue)
            repo.regenerate(); assertTrue(repo.cancelCandidate())
            assertEquals(14564, repo.state.value.hue)
            release.countDown()
            eventually { repo.state.value.selectedRenderedHue == 14564 && repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
            assertNull(repo.state.value.candidate)
            assertEquals(1, fixture.draws.get())
            fixture.stop()
            assertEquals(14564, BackgroundStore({ fixture.root }, TEST_SCOPE).restore().hue!!.hue)
        }
    }

    @Test fun useWaitsForPackedCandidateAndRecolorRestoresReadiness() {
        val armed = AtomicBoolean(false)
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        RuntimeFixture(beforeBitmap = {
            if (armed.compareAndSet(true, false)) { entered.countDown(); check(release.await(10, TimeUnit.SECONDS)) }
        }).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            armed.set(true); repo.regenerate()
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            val candidate = repo.state.value.candidate!!
            assertNull(candidate.renderedHue)
            assertFalse(repo.useCandidate(candidate.pattern.identity))
            release.countDown()
            eventually { repo.state.value.candidateRenderedHue == 0 }
            repo.setHue(27307)
            assertNull(repo.state.value.candidate!!.renderedHue)
            assertFalse(repo.useCandidate(candidate.pattern.identity))
            eventually { repo.state.value.candidateRenderedHue == 27307 && repo.state.value.selectedRenderedHue == 27307 }
            assertEquals(27307, repo.state.value.candidate!!.renderedHue)
            assertTrue(repo.useCandidate(candidate.pattern.identity))
            eventually { repo.state.value.patternSave?.status == BackgroundSaveStatus.Durable }
            assertEquals(candidate.pattern.identity, repo.state.value.selected!!.identity)
        }
    }

    @Test fun acceptedUseFinishesWithoutSubscribersAndPreservesHueChangedDuringIo() {
        val armed = AtomicBoolean(false)
        val entered = CountDownLatch(1); val release = CountDownLatch(1)
        val files = object : BackgroundFileOps() {
            override fun syncDirectory(path: Path, phase: String) {
                if (phase == "Pattern:publish" && armed.compareAndSet(true, false)) { entered.countDown(); check(release.await(10, TimeUnit.SECONDS)) }
                super.syncDirectory(path, phase)
            }
        }
        RuntimeFixture(files = files).use { fixture ->
            val repo = fixture.repository
            repo.start(); eventually { repo.state.value.selectedImage != null }
            repo.regenerate(); eventually { repo.state.value.candidateRenderedHue == 0 }
            val identity = repo.state.value.candidate!!.pattern.identity
            armed.set(true)
            assertTrue(repo.useCandidate(identity)); assertTrue(entered.await(5, TimeUnit.SECONDS))
            assertFalse(repo.cancelCandidate())
            assertFalse(repo.regenerate())
            repo.setHue(14564); repo.setHue(27307)
            assertEquals(27307, repo.state.value.hue)
            release.countDown()
            eventually { repo.state.value.selected!!.identity == identity && repo.state.value.selectedRenderedHue == 27307 && repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable }
            assertFalse(repo.state.value.acceptedUse)
            assertEquals(1, fixture.draws.get())
            fixture.stop()
            val restored = BackgroundStore({ fixture.root }, TEST_SCOPE).restore()
            assertEquals(identity, restored.pattern!!.structureIdentity)
            assertEquals(27307, restored.hue!!.hue)
        }
    }

    @Test fun uncertainPatternAllowsDurableHueThenExactRetryAndProcessRestore() {
        val root = Files.createTempDirectory("background-repository-restart")
        try {
            val files = FaultFiles()
            val probe = RuntimeProbe()
            var identity = ""
            RuntimeFixture(root, probe, files, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedImage != null }
                repo.regenerate(); eventually { repo.state.value.candidateRenderedHue == 0 }
                identity = repo.state.value.candidate!!.pattern.identity
                files.fail.set("Pattern:publish")
                assertTrue(repo.useCandidate(identity))
                eventually { repo.state.value.patternSave?.status == BackgroundSaveStatus.Uncertain }
                val exactOperation = repo.state.value.patternSave!!.operationId
                repo.setHue(14564)
                eventually { repo.state.value.hueSave?.status == BackgroundSaveStatus.Durable && repo.state.value.selectedRenderedHue == 14564 }
                assertTrue(repo.state.value.acceptedUse)
                assertFalse(repo.cancelCandidate())
                repo.checkOperation(BackgroundRecordKind.Pattern, exactOperation)
                eventually { repo.state.value.patternSave?.message?.contains("visible") == true }
                repo.retryOperation(BackgroundRecordKind.Pattern, exactOperation)
                eventually { repo.state.value.selected!!.identity == identity && repo.state.value.selectedRenderedHue == 14564 && !repo.state.value.acceptedUse }
                assertEquals(exactOperation, repo.state.value.patternSave!!.operationId)
                assertEquals(BackgroundSaveStatus.Durable, repo.state.value.patternSave!!.status)
                assertEquals(1, fixture.draws.get())
            }
            val restoredProbe = RuntimeProbe()
            RuntimeFixture(root = root, probe = restoredProbe, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedRenderedHue == 14564 }
                assertEquals(identity, repo.state.value.selected!!.identity)
                assertEquals(14564, repo.state.value.hue)
                assertNull(repo.state.value.candidate)
                assertFalse(repo.state.value.acceptedUse)
                assertTrue(restoredProbe.structureSeeds.isEmpty())
                assertTrue(restoredProbe.materialHues.isEmpty())
                assertEquals(0, fixture.draws.get())
            }
        } finally { deleteTree(root) }
    }

    @Test fun processRestartDoesNotRestoreUnacceptedCandidate() {
        val root = Files.createTempDirectory("background-unaccepted")
        try {
            var selected = ""
            RuntimeFixture(root = root, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedImage != null }
                selected = repo.state.value.selected!!.identity
                repo.regenerate(); eventually { repo.state.value.candidateRenderedHue == 0 }
            }
            RuntimeFixture(root = root, deleteRoot = false).use { fixture ->
                val repo = fixture.repository
                repo.start(); eventually { repo.state.value.selectedImage != null }
                assertEquals(selected, repo.state.value.selected!!.identity)
                assertNull(repo.state.value.candidate)
                assertEquals(0, fixture.draws.get())
            }
        } finally { deleteTree(root) }
    }
}

/** Failure before journal rename: either create itself fails or only a partial temp exists. */
internal class EarlyHueWriteFault(private val partial: Boolean) : BackgroundFileOps() {
    private val once = AtomicBoolean()
    val journals = java.util.concurrent.CopyOnWriteArrayList<ByteArray>()
    override fun write(path: Path, bytes: java.nio.ByteBuffer, checkpoint: () -> Unit) {
        if (path.fileName.toString() == "hue-operation.json.next") {
            val input = bytes.duplicate(); val captured = ByteArray(input.remaining()); input.get(captured)
            journals.add(captured)
            if (once.compareAndSet(false, true)) {
                if (partial) Files.write(path, captured.copyOf(32))
                throw java.io.IOException("Injected hue journal ${if (partial) "partial write" else "create"} failure")
            }
        }
        super.write(path, bytes, checkpoint)
    }
}
