package com.ferrex.android.core.channels

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

class ChannelPendingFileStoreTest {
    @Test fun recoveryKeepsExactBytesAndScopeAndRefusesAnIdentityRewrite() = runBlocking {
        val root = Files.createTempDirectory("ferrex-channels-")
        try {
            val binding = channelBinding(); val scope = ChannelJournalScope.from(binding)
            val record = ChannelPendingRecord(scope, 1, 2, personalSkip(), true)
            ChannelPendingFileStore({ root }).write(record)
            val reopened = ChannelPendingFileStore({ root })
            assertEquals(record.mutation.body, reopened.read(scope)!!.mutation.body)
            assertEquals(record.mutation.operationId, reopened.read(scope)!!.mutation.operationId)
            assertTrue(reopened.read(scope)!!.hadUncertainDelivery)
            assertNull(reopened.read(scope.copy(login = "other-login")))
            val changed = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE,
                PersonalCommand.SkipTurn(personalTicket(), PersonalObservation(personalTicket(), 1, 8, 1, 1000))), ChannelNegotiation(true, true))
            assertTrue(runCatching { reopened.write(record.copy(mutation = changed)) }.isFailure)
            assertTrue(runCatching { reopened.write(record.copy(hadUncertainDelivery = false)) }.isFailure)
            assertEquals(record.mutation.body, reopened.read(scope)!!.mutation.body)
            assertTrue(runCatching { reopened.clear(scope, CH_SESSION) }.isFailure)
            reopened.clear(scope, CH_OPERATION); assertNull(reopened.read(scope))
        } finally { Files.walk(root).use { it.sorted(Comparator.reverseOrder()).forEach(Files::delete) } }
    }
    @Test fun corruptJournalFailsVisiblyAndIsPreserved() = runBlocking {
        val root = Files.createTempDirectory("ferrex-channels-")
        try {
            val scope = ChannelJournalScope.from(channelBinding()); val store = ChannelPendingFileStore({ root })
            store.write(ChannelPendingRecord(scope, 1, 2, personalSkip(), true))
            val target = Files.list(root).use { it.filter { p -> p.toString().endsWith(".json") }.findFirst().get() }
            Files.write(target, "broken".toByteArray())
            assertTrue(runCatching { store.read(scope) }.isFailure); assertEquals("broken", String(Files.readAllBytes(target), Charsets.UTF_8))
        } finally { Files.walk(root).use { it.sorted(Comparator.reverseOrder()).forEach(Files::delete) } }
    }
}
