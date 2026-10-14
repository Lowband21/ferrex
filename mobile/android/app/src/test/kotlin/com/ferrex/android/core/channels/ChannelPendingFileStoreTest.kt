package com.ferrex.android.core.channels

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import com.ferrex.android.core.collections.CollectionMediaId

class ChannelPendingFileStoreTest {
    @Test fun originalFollowCaptureSurvivesRestartAndCannotBeRetargetedWithTheSameHttpBytes() = runBlocking {
        val root = Files.createTempDirectory("ferrex-follow-")
        try {
            val binding = channelBinding(); val scope = ChannelJournalScope.from(binding)
            val target = ChannelFollowTarget(CollectionMediaId("series", CH_MEDIA), CanonicalSeriesKey("tmdb", 999))
            val record = ChannelPendingRecord(scope, binding.policyRevision, binding.corpusRevision,
                ChannelMutation.follow(target, ChannelNegotiation(true, true), CH_OPERATION), true)
            ChannelPendingFileStore({ root }).write(record)
            val reopened = ChannelPendingFileStore({ root }); val original = reopened.read(scope)!!
            assertEquals(record.mutation.body, original.mutation.body); assertEquals(target, original.mutation.followTarget)
            assertEquals(record.mutation.endpoint, original.mutation.endpoint); assertTrue(original.hadUncertainDelivery)
            val retargeted = ChannelMutation.follow(target.copy(canonicalSeriesKey = CanonicalSeriesKey("tmdb", 888)), record.mutation.negotiation, CH_OPERATION)
            assertEquals(original.mutation.body, retargeted.body)
            assertTrue(runCatching { reopened.write(record.copy(mutation = retargeted)) }.isFailure)
            assertEquals(target, reopened.read(scope)!!.mutation.followTarget)
            reopened.clear(scope, original.mutation.operationId); assertNull(reopened.read(scope))
        } finally { Files.walk(root).use { it.sorted(Comparator.reverseOrder()).forEach(Files::delete) } }
    }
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
