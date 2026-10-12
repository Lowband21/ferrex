package com.ferrex.android.core.browse

import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread

@OptIn(ExperimentalCoroutinesApi::class)
class LayoutPreferencePersistenceTest {
    private val scope = LayoutPreferenceScope("https://example.test", "server", "account")
    private val binding = RouteRestoreBinding(RouteRestoreIdentity(scope.origin, scope.account, "login", scope.server),
        "session", "grant", 1, setOf("library"))
    private fun root() = Files.createTempDirectory("layout-preferences-")
    private fun record(revision: Long = 1, choices: LayoutChoices = LayoutChoices(LayoutChoice.Wide, LayoutChoice.Posters)) =
        LayoutPreferenceRecord(scope = scope, revision = revision, choices = choices)

    @Test fun coldStoreReloadPreservesIndependentChoicesAndSeparatesEveryStableIdentity() = runTest {
        val root = root()
        try {
            val first = LayoutPreferenceStore(root)
            first.write(record()) { rename -> rename(); true }
            assertEquals(record(), LayoutPreferenceStore(root).read(scope).record)
            assertNull(LayoutPreferenceStore(root).read(scope).record!!.choices.channels)
            for (other in listOf(scope.copy(origin = "https://other.test"), scope.copy(server = "replacement"), scope.copy(account = "other"))) {
                assertNull(LayoutPreferenceStore(root).read(other).record)
                LayoutPreferenceStore(root).write(record().copy(scope = other, choices = LayoutChoices(collections = LayoutChoice.Wide))) { rename -> rename(); true }
                assertEquals(record(), LayoutPreferenceStore(root).read(scope).record)
            }
            val returned = LayoutPreferenceStore(root)
            returned.write(record(2, record().choices.copy(collections = LayoutChoice.Wide))) { rename -> rename(); true }
            assertEquals(LayoutChoice.Wide, LayoutPreferenceStore(root).read(scope).record!!.choices.browse)
            assertEquals(2L, LayoutPreferenceStore(root).read(scope).record!!.revision)
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun corruptOversizedUnsupportedDuplicateAndMalformedRecordsFallBackWithoutApplyingTemporaryData() = runTest {
        val root = root()
        try {
            val store = LayoutPreferenceStore(root); store.write(record()) { rename -> rename(); true }
            val path = root.resolve(store.namespace(scope)).resolve("record.json")
            val original = Files.readAllBytes(path)
            val corrupt = listOf("{broken", " ".repeat(8193), String(original).replace("\"version\":1", "\"version\":2"),
                String(original).replace("\"version\":1", "\"version\":1,\"version\":1"))
            for (text in corrupt) {
                Files.write(path, text.toByteArray())
                val loaded = LayoutPreferenceStore(root).read(scope)
                assertTrue(loaded.unreadable); assertNull(loaded.record)
            }
            Files.write(path, byteArrayOf(0xc3.toByte(), 0x28))
            assertTrue(LayoutPreferenceStore(root).read(scope).unreadable)
            Files.write(path, original)
            Files.write(path.resolveSibling("record.tmp"), "uncommitted".toByteArray())
            assertEquals(record(), LayoutPreferenceStore(root).read(scope).record)
            Files.delete(path); Files.createSymbolicLink(path, root.resolve("outside"))
            assertTrue(LayoutPreferenceStore(root).read(scope).unreadable)
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun revokedPublicationAndWriteOrRenameFailureKeepPriorCommittedRecord() = runTest {
        for (failure in listOf("write", "rename", "revoked")) {
            val root = root()
            try {
                LayoutPreferenceStore(root).write(record()) { rename -> rename(); true }
                var admitted = true
                val ops = object : LayoutFileOps() {
                    override fun writeSync(path: Path, bytes: ByteArray) {
                        if (failure == "write") throw IOException()
                        super.writeSync(path, bytes)
                        if (failure == "revoked") admitted = false
                    }
                    override fun rename(from: Path, to: Path) {
                        if (failure == "rename") throw IOException()
                        super.rename(from, to)
                    }
                }
                var failed = false
                try { LayoutPreferenceStore(root, ops).write(record(2)) { rename -> if (admitted) { rename(); true } else false } } catch (_: Exception) { failed = true }
                assertTrue(failed)
                assertEquals(record(), LayoutPreferenceStore(root).read(scope).record)
            } finally { root.toFile().deleteRecursively() }
        }
    }

    @Test fun delayedReadMergesUntouchedPreferencesButNeverOverwritesExplicitIntent() = runTest {
        val release = CompletableDeferred<Unit>()
        val writes = mutableListOf<LayoutPreferenceRecord>()
        val store = object : LayoutPreferenceStore({ error("fake store has no filesystem") }) {
            override suspend fun read(scope: LayoutPreferenceScope): LayoutPreferenceRead {
                release.await(); return LayoutPreferenceRead(record())
            }
            override suspend fun write(record: LayoutPreferenceRecord, publish: (() -> Unit) -> Boolean) {
                check(publish { writes.add(record) })
            }
        }
        val repo = LayoutPreferenceRepository(store, { binding }, backgroundScope)
        repo.bind(binding); runCurrent()
        assertTrue(repo.select(binding, LayoutView.Browse, LayoutChoice.Posters))
        assertNull(repo.state.value.durableIntentRevision)
        release.complete(Unit); runCurrent()
        assertEquals(LayoutChoice.Posters, repo.state.value.choices.browse)
        assertEquals(LayoutChoice.Posters, repo.state.value.choices.collections)
        assertEquals(repo.state.value.intentRevision, repo.state.value.durableIntentRevision)
        assertEquals(2L, writes.single().revision)
        repo.close()
    }

    @Test fun earlierWriteCompletionCannotAcknowledgeNewerIntentAndNewestChoiceWins() = runTest {
        val firstWrite = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val published = mutableListOf<LayoutPreferenceRecord>()
        var calls = 0
        val store = object : LayoutPreferenceStore({ error("fake store") }) {
            override suspend fun read(scope: LayoutPreferenceScope) = LayoutPreferenceRead()
            override suspend fun write(record: LayoutPreferenceRecord, publish: (() -> Unit) -> Boolean) {
                if (++calls == 1) { firstWrite.complete(Unit); withContext(NonCancellable) { release.await() } }
                check(publish { published.add(record) })
            }
        }
        val repo = LayoutPreferenceRepository(store, { binding }, backgroundScope)
        repo.bind(binding); runCurrent()
        repo.select(binding, LayoutView.Browse, LayoutChoice.Wide); runCurrent(); firstWrite.await()
        repo.select(binding, LayoutView.Browse, LayoutChoice.Posters)
        assertNull(repo.state.value.durableIntentRevision)
        release.complete(Unit); runCurrent()
        assertEquals(LayoutChoice.Posters, published.single().choices.browse)
        assertEquals(repo.state.value.intentRevision, repo.state.value.durableIntentRevision)
        repo.close()
    }

    @Test fun staleAccountReadAndReloginCallbacksCannotPublishOrAdmitOldChoices() = runTest {
        val release = CompletableDeferred<Unit>()
        var active: RouteRestoreBinding? = binding
        val store = object : LayoutPreferenceStore({ error("fake store") }) {
            override suspend fun read(scope: LayoutPreferenceScope): LayoutPreferenceRead {
                if (scope == this@LayoutPreferencePersistenceTest.scope) withContext(NonCancellable) { release.await() }
                return LayoutPreferenceRead(record().copy(scope = scope))
            }
            override suspend fun write(record: LayoutPreferenceRecord, publish: (() -> Unit) -> Boolean) { check(publish {}) }
        }
        val repo = LayoutPreferenceRepository(store, { active }, backgroundScope)
        repo.bind(binding); runCurrent()
        active = binding.copy(identity = binding.identity.copy(accountId = "other", loginGeneration = "new"), sessionKey = "new")
        repo.bind(active)
        assertFalse(repo.select(binding, LayoutView.Collections, LayoutChoice.Posters))
        release.complete(Unit); runCurrent()
        assertEquals("other", repo.state.value.binding!!.identity.accountId)
        val relogin = binding.copy(identity = binding.identity.copy(loginGeneration = "relogin"), sessionKey = "relogin", grantKey = "new-grant", epoch = 2)
        assertEquals(binding.layoutScope(), relogin.layoutScope())
        active = relogin; repo.bind(relogin); runCurrent()
        assertFalse(repo.select(binding, LayoutView.Browse, LayoutChoice.Posters))
        assertEquals(LayoutChoice.Wide, repo.state.value.choices.browse)
        repo.close()
    }

    @Test fun directorySyncFailureDoesNotClaimDurabilityAndExplicitRetryCanCommit() = runTest {
        val root = root()
        try {
            var fail = true
            val store = LayoutPreferenceStore(root, object : LayoutFileOps() {
                override fun sync(directory: Path) {
                    if (fail && Files.exists(directory.resolve("record.json"))) throw IOException()
                    super.sync(directory)
                }
            })
            val repo = LayoutPreferenceRepository(store, { binding }, backgroundScope)
            repo.bind(binding); runCurrent()
            repo.select(binding, LayoutView.Collections, LayoutChoice.Posters); runCurrent()
            assertTrue(repo.state.value.storageFailed)
            assertNull(repo.state.value.durableIntentRevision)
            assertEquals(LayoutChoice.Posters, repo.state.value.choices.collections)
            fail = false
            repo.select(binding, LayoutView.Collections, LayoutChoice.Posters); runCurrent()
            assertFalse(repo.state.value.storageFailed)
            assertEquals(repo.state.value.intentRevision, repo.state.value.durableIntentRevision)
            assertEquals(LayoutChoice.Posters, LayoutPreferenceStore(root).read(scope).record!!.choices.collections)
            repo.close()
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun finalRenameAndSelectBindOrCloseInvalidationHaveOnePublicationOrder() = runTest {
        for (invalidation in listOf("select", "bind", "close")) {
            val root = root()
            val entered = CountDownLatch(1)
            val release = CountDownLatch(1)
            val attempted = CountDownLatch(1)
            val finished = CountDownLatch(1)
            val failure = AtomicReference<Throwable?>()
            val active = AtomicReference(binding)
            val replacement = binding.copy(identity = binding.identity.copy(accountId = "other"))
            var first = true
            val store = LayoutPreferenceStore(root, object : LayoutFileOps() {
                override fun rename(from: Path, to: Path) {
                    if (first) {
                        first = false; entered.countDown()
                        check(release.await(2, TimeUnit.SECONDS))
                    }
                    super.rename(from, to)
                }
            })
            val repo = LayoutPreferenceRepository(store, { active.get() }, CoroutineScope(SupervisorJob() + Dispatchers.IO))
            var invalidator: Thread? = null
            fun awaitState(predicate: () -> Boolean) {
                val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(2)
                while (!predicate()) { check(System.nanoTime() < deadline); Thread.sleep(2) }
            }
            try {
                repo.bind(binding); awaitState { !repo.state.value.loading }
                assertTrue(repo.select(binding, LayoutView.Browse, LayoutChoice.Wide))
                assertTrue(entered.await(2, TimeUnit.SECONDS))
                val publishingIntent = repo.state.value.intentRevision
                invalidator = thread {
                    attempted.countDown()
                    try {
                        when (invalidation) {
                            "select" -> check(repo.select(binding, LayoutView.Browse, LayoutChoice.Posters))
                            "bind" -> { repo.bind(replacement); active.set(replacement) }
                            "close" -> repo.close()
                        }
                    } catch (error: Throwable) { failure.set(error) }
                    finally { finished.countDown() }
                }
                assertTrue(attempted.await(2, TimeUnit.SECONDS))
                // A rename paused after final admission cannot be overtaken by invalidation.
                assertFalse(finished.await(50, TimeUnit.MILLISECONDS))
                assertEquals(publishingIntent, repo.state.value.intentRevision)
                release.countDown()
                assertTrue(finished.await(2, TimeUnit.SECONDS)); assertNull(failure.get())
                if (invalidation == "select") {
                    awaitState { repo.state.value.durableIntentRevision == repo.state.value.intentRevision }
                    assertEquals(LayoutChoice.Posters, LayoutPreferenceStore(root).read(scope).record!!.choices.browse)
                } else {
                    assertEquals(LayoutChoice.Wide, LayoutPreferenceStore(root).read(scope).record!!.choices.browse)
                    if (invalidation == "bind") assertEquals(replacement, repo.state.value.binding)
                    else assertNull(repo.state.value.binding)
                }
            } finally {
                release.countDown(); invalidator?.join(2000); repo.close(); root.toFile().deleteRecursively()
            }
        }
    }
}
