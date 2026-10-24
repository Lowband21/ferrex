package com.ferrex.android.core.home

import kotlinx.serialization.*
import org.junit.Test
import org.junit.Assert.*
import java.nio.file.*
import java.io.IOException

class HomePendingStoreTest {
    private fun withRoot(block: (Path) -> Unit) {
        val parent = Files.createTempDirectory("home-store-")
        try { block(parent.resolve("v1")) } finally { parent.toFile().deleteRecursively() }
    }
    private val scope = HomeScope("https://example.test", HOME_SERVER, HOME_ACCOUNT)
    @Test fun platformAppDirectoryAliasPreservesExistingJournal() = withRoot { root ->
        val appDirectory = Files.createDirectories(root.parent.resolve("data/app/no_backup"))
        val userDirectory = Files.createDirectory(root.parent.resolve("user"))
        Files.createSymbolicLink(userDirectory.resolve("0"), root.parent.resolve("data"))
        val existingRoot = appDirectory.resolve("ferrex/home-pending/v1")
        val record = HomePendingStore(existingRoot).admit(scope, homeLayoutCommand(), 1)
        val journal = existingRoot.resolve(HomePendingStore(existingRoot).namespace(scope)).resolve("record.json")
        val original = Files.readAllBytes(journal)
        val platformDirectory = userDirectory.resolve("0/app/no_backup")
        val reopened = HomePendingStore(homePendingRoot(platformDirectory))
        assertEquals(HomeStored.Record(record), reopened.read(scope))
        assertArrayEquals(original, Files.readAllBytes(journal))
        val otherAppDirectory = Files.createDirectory(root.parent.resolve("other_no_backup"))
        Files.createSymbolicLink(otherAppDirectory.resolve("ferrex"), appDirectory.resolve("ferrex"))
        assertTrue(HomePendingStore(homePendingRoot(otherAppDirectory)).read(scope) is HomeStored.Blocked)
    }
    @Test fun reconstructExactPendingThenResolvedCleanupWithoutReplaying() = withRoot { root ->
        val store = HomePendingStore(root)
        val record = store.admit(scope, homeLayoutCommand(), 1)
        val restored = HomePendingStore(root)
        assertEquals(HomeStored.Record(record), restored.read(scope))
        assertThrows(Exception::class.java) { restored.admit(scope, homeLayoutCommand(), 2) }
        restored.resolve(record, HomeResolution("layout", HOME_OPERATION, 1, "catalog-1"))
        val third = HomePendingStore(root)
        assertEquals(HomeRecordState.Resolved, (third.read(scope) as HomeStored.Record).value.state)
        third.cleanup(scope); assertEquals(HomeStored.Empty, HomePendingStore(root).read(scope))
        assertEquals(0, Files.list(root).use { it.count() }.toInt())
    }
    @Test fun eightUnresolvedScopesNeverEvictAndNamespaceIncludesOriginServerAccount() = withRoot { root ->
        val store = HomePendingStore(root)
        repeat(8) { n -> store.admit(scope.copy(account = "20000000-0000-0000-0000-%012d".format(n)), homeLayoutCommand(), 1) }
        assertThrows(Exception::class.java) { store.admit(scope.copy(account = HOME_OPERATION), homeLayoutCommand(), 2) }
        assertEquals(8, Files.list(root).use { it.count() }.toInt())
        assertEquals(HomeStored.Empty, HomePendingStore(root).read(scope.copy(origin = "https://other.test")))
        assertNotEquals(store.namespace(scope), store.namespace(scope.copy(server = HOME_COLLECTION)))
        assertNotEquals(store.namespace(scope), store.namespace(scope.copy(origin = "https://example.test/base")))
    }
    @Test fun corruptTempUnsupportedOversizeSymlinkAndNinthEntryFailClosed() = withRoot { root ->
        val store = HomePendingStore(root); store.admit(scope, homeLayoutCommand(), 1)
        val dir = root.resolve(store.namespace(scope)); val record = dir.resolve("record.json"); val bytes = Files.readAllBytes(record)
        Files.write(record, bytes + ByteArray(65536 - bytes.size) { 32 })
        assertTrue(HomePendingStore(root).read(scope) is HomeStored.Record)
        val corruptions = listOf("{bad", String(bytes).replace("\"version\":1", "\"version\":2"), String(bytes).replace("\"version\":1", "\"version\":1,\"version\":1"), " ".repeat(65537))
        for (text in corruptions) {
            Files.write(record, text.toByteArray()); assertTrue(HomePendingStore(root).read(scope) is HomeStored.Blocked)
        }
        Files.write(record, byteArrayOf(0xc3.toByte(), 0x28)); assertTrue(HomePendingStore(root).read(scope) is HomeStored.Blocked)
        Files.write(record, bytes); Files.write(dir.resolve("record.tmp"), bytes)
        assertTrue(HomePendingStore(root).read(scope) is HomeStored.Blocked)
        Files.delete(record); assertTrue(HomePendingStore(root).read(scope) is HomeStored.Blocked) // temp alone
        Files.delete(dir.resolve("record.tmp")); Files.createSymbolicLink(record, root.parent.resolve("outside"))
        assertTrue(HomePendingStore(root).read(scope) is HomeStored.Blocked); Files.delete(record)
        Files.write(record, bytes)
        repeat(8) { Files.createDirectory(root.resolve("%064d".format(it))) }
        assertTrue(HomePendingStore(root).read(scope) is HomeStored.Blocked)
    }
    @Test fun depthDuplicateKeysTypedLimitsAndExactRequestByteBoundary() = withRoot { root ->
        assertThrows(Exception::class.java) { HomeJsonBounds.check("[".repeat(17) + "0" + "]".repeat(17)) }
        assertThrows(Exception::class.java) { HomeJsonBounds.check("{\"a\":1,\"\\u0061\":2}") }
        val command = homeLayoutCommand()
        val exact = command.copy(body = command.body + " ".repeat(32768 - command.body.toByteArray().size))
        exact.validate(); HomePendingStore(root).admit(scope, exact, 1)
        assertEquals(32768, (HomePendingStore(root).read(scope) as HomeStored.Record).value.command.body.toByteArray().size)
        assertThrows(Exception::class.java) { exact.copy(body = exact.body + " ").validate() }
        assertThrows(Exception::class.java) { command.copy(body = command.body.replace("\"schema_version\":1", "\"schema_version\":1,\"schema_version\":1")).validate() }
        assertThrows(Exception::class.java) { HomeCommand.copy("x", HomeCopyRequest(request_id = HOME_OPERATION, expected_catalog_revision = "x", title = "x".repeat(1025))).validate() }
        assertThrows(Exception::class.java) { homePreferences(List(34) { HomePreference("row_$it", true, false, it) }) }
    }
    @Test fun writeRenameDirectorySyncAndResolutionFailuresPreserveEvidence() {
        for (stage in listOf("write", "fileSync", "rename", "sync")) withRoot { root ->
            val ops = object : HomeFileOps() {
                override fun writeSync(path: Path, bytes: ByteArray) { if (stage == "write") throw IOException(); super.writeSync(path, bytes) }
                override fun syncFile(channel: java.nio.channels.FileChannel) { if (stage == "fileSync") throw IOException(); super.syncFile(channel) }
                override fun rename(from: Path, to: Path) { if (stage == "rename") throw IOException(); super.rename(from, to) }
                override fun sync(directory: Path) { if (stage == "sync" && Files.exists(directory.resolve("record.json"))) throw IOException(); super.sync(directory) }
            }
            val store = HomePendingStore(root, ops)
            assertThrows(Exception::class.java) { store.admit(scope, homeLayoutCommand(), 1) }
            assertTrue(store.read(scope) is HomeStored.Blocked)
            val restored = HomePendingStore(root).read(scope)
            if (stage == "rename" || stage == "fileSync") assertTrue(restored is HomeStored.Blocked)
            if (stage == "sync") assertEquals(HomeRecordState.Pending, (restored as HomeStored.Record).value.state)
        }
        withRoot { root ->
            var fail = false
            val ops = object : HomeFileOps() { override fun writeSync(path: Path, bytes: ByteArray) { if (fail) throw IOException(); super.writeSync(path, bytes) } }
            val store = HomePendingStore(root, ops); val record = store.admit(scope, homeLayoutCommand(), 1); fail = true
            assertThrows(Exception::class.java) { store.resolve(record, HomeResolution("layout", HOME_OPERATION, 1, "catalog-1")) }
            assertEquals(HomeStored.Record(record), HomePendingStore(root).read(scope))
        }
    }
    @Test fun resolvedDeleteFailureNeverConvertsBackToReplayAndRecordCeilingIsEnforced() = withRoot { root ->
        val store = HomePendingStore(root, object : HomeFileOps() { override fun delete(path: Path) { throw IOException() } })
        val record = store.admit(scope, homeLayoutCommand(), 1); store.resolve(record, HomeResolution("layout", HOME_OPERATION, 1, "catalog-1"))
        assertThrows(Exception::class.java) { store.cleanup(scope) }
        val reconstructed = HomePendingStore(root)
        assertEquals(HomeRecordState.Resolved, (reconstructed.read(scope) as HomeStored.Record).value.state)
        reconstructed.cleanup(scope)
        // Valid whitespace in a 32KiB request can expand past the 64KiB encoded record ceiling.
        val base = homeLayoutCommand(); val tooLarge = base.copy(body = base.body + "\t".repeat(32768-base.body.length))
        assertThrows(Exception::class.java) { HomePendingStore(root).admit(scope, tooLarge, 2) }
        assertEquals(HomeStored.Empty, HomePendingStore(root).read(scope))
    }
    @Test fun cleanupDirectorySyncUncertaintyRetainsResolvedStateForExplicitLocalRetry() = withRoot { root ->
        var fail = false
        val store = HomePendingStore(root, object : HomeFileOps() {
            override fun sync(directory: Path) { if (fail) throw IOException(); super.sync(directory) }
        })
        val record = store.admit(scope, homeLayoutCommand(), 1)
        store.resolve(record, HomeResolution("layout", HOME_OPERATION, 1, "catalog-1")); fail = true
        assertThrows(Exception::class.java) { store.cleanup(scope) }
        assertEquals(HomeRecordState.Resolved, (store.read(scope) as HomeStored.Record).value.state)
        assertThrows(Exception::class.java) { store.admit(scope, homeLayoutCommand(), 2) }
        fail = false; store.cleanup(scope); assertEquals(HomeStored.Empty, store.read(scope))
    }

    /** The opt-in plain-string fast path must accept and reject exactly what the default path does. */
    @Test fun plainStringFastPathMatchesTheStrictPathOnEveryInput() {
        fun str(value: String) = "\"" + value + "\""
        fun obj(vararg entries: Pair<String, String>) = entries.joinToString(",", "{", "}") { (k, v) -> str(k) + ":" + v }
        val bs = "\\"
        val cases = buildList {
            add(str("")); add(str("plain")); add(str("tab\there")); add(str("line\nbreak")); add(str("ctl\u0001"))
            for (escape in listOf("n", "t", "\"", bs, "/", "b", "f", "r", "u0041", "u00e9", "uD83D" + bs + "uDE00", "uD800", "uDC00",
                "u12G4", "u12", "x", "'", "U0041", "u0000")) add(str("a" + bs + escape + "z"))
            add(str("raw\uD83D\uDE00pair")); add(str("lone\uD800high")); add(str("lone\uDC00low")); add(str("end\uD800"))
            add("\"unterminated"); add("\"trailing" + bs + "\""); add(str("x") + " "); add(str("x") + "x")
            for ((unit, width) in listOf("a" to 1, "é" to 2, "東" to 3, "\uD83C\uDFAC" to 4)) for (bytes in listOf(32766, 32767, 32768, 32769, 32770, 32772)) {
                val count = bytes / width
                add(str(unit.repeat(count) + "a".repeat(bytes - count * width)))
            }
            add(str("é".repeat(16384)) ); add(str("é".repeat(16384) + "a")); add(str("\uD800" + "a".repeat(32767)))
            add(str("é".repeat(10923) + "\uD800"))
            add(obj("a" to "1", "a" to "2")); add(obj("a" to "1", bs + "u0061" to "2")); add(obj(bs + "u0061" to "1", "a" to "2"))
            add(obj(bs + "u0061" to "1", bs + "u0061" to "2")); add(obj("a" + bs + "nb" to "1", "a\nb" to "2"))
            add(obj("k".repeat(128) to "1")); add(obj("k".repeat(129) to "1")); add(obj("é".repeat(128) to "1")); add(obj("é".repeat(129) to "1"))
            add(obj(*Array(64) { "k$it" to "$it" })); add(obj(*Array(65) { "k$it" to "$it" }))
            add(obj("key" to str("é".repeat(16385)))); add(obj("key" + bs + "u00e9" to str("v")))
            for (depth in listOf(15, 16, 17)) { add("[".repeat(depth) + "0" + "]".repeat(depth)); add("[".repeat(depth - 1) + str("x") + "]".repeat(depth - 1)) }
            add("{\"a\":".repeat(15) + "1" + "}".repeat(15)); add("{\"a\":".repeat(16) + "1" + "}".repeat(16))
            for (size in listOf(2048, 2049)) { add(List(size) { "0" }.joinToString(",", "[", "]")); add(List(size) { str("v$it") }.joinToString(",", "[", "]")) }
            add("[1,]"); add("{\"a\"}"); add("{\"a\":1,}"); add("{,}"); add("[\"a\" \"b\"]"); add("{\"a\" 1}"); add("[" + str("x") + ","); add("")
            add(obj("items" to List(3) { obj("media_id" to obj("kind" to str("movie"), "id" to str("00000000-0000-0000-0000-00000000000$it")), "library_id" to str("lib")) }.joinToString(",", "[", "]")))
        }
        var accepted = 0; var rejected = 0
        for (text in cases) for ((maxString, maxArray) in listOf(32768 to 2048, 2048 to 4, 8 to 64, 32768 to 100_000)) {
            val strict = runCatching { HomeJsonBounds.check(text, maxString, maxArray) }.isSuccess
            val fast = runCatching { HomeJsonBounds.check(text, maxString, maxArray, plainStringFastPath = true) }.isSuccess
            assertEquals("maxString=$maxString maxArray=$maxArray ${text.take(80)}", strict, fast)
            if (strict) accepted++ else rejected++
        }
        assertTrue(accepted > 100 && rejected > 100)
        HomeJsonBounds.check(str("a".repeat(32768)), plainStringFastPath = true)
        assertThrows(Exception::class.java) { HomeJsonBounds.check(str("é".repeat(16384) + "a"), plainStringFastPath = true) }
        assertThrows(Exception::class.java) { HomeJsonBounds.check(str("a" + bs + "u12G4"), plainStringFastPath = true) }
        assertThrows(Exception::class.java) { HomeJsonBounds.check(obj("a" to "1", bs + "u0061" to "2"), plainStringFastPath = true) }
    }
}
