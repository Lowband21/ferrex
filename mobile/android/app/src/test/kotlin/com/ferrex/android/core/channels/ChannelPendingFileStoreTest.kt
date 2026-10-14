package com.ferrex.android.core.channels

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import com.ferrex.android.core.collections.CollectionMediaId

class ChannelPendingFileStoreTest {
    @Test fun sourceJournalPreservesOriginalPeerIdentityAndOnlyMonotonicDispositionAcrossReopen() = runBlocking {
        val root = Files.createTempDirectory("ferrex-source-")
        try {
            val binding = channelBinding(); val scope = ChannelJournalScope.from(binding); val sample = PersonalObservation(personalTicket(), 5, 7, 900, 1000)
            val mutation = ChannelMutation.personal(CH_CHANNEL, PersonalCommandRequest(CH_OPERATION, 3, 2, 1, CH_DEVICE,
                PersonalCommand.CompleteItem(personalTicket(), sample)), ChannelNegotiation(true, true))
            val captured = ChannelPendingRecord(scope, 1, 2, mutation, source = ChannelSourceAdmission(ChannelSourcePurpose.Eof, CH_SOURCE))
            val store = ChannelPendingFileStore({ root }); store.write(captured)
            val wrongChannel = ChannelMutation.personal(CH_SESSION, channelRequestJson.decodeFromString<PersonalCommandRequest>(mutation.body), mutation.negotiation)
            assertEquals(mutation.body, wrongChannel.body)
            assertTrue(runCatching { store.write(captured.copy(mutation = wrongChannel)) }.isFailure)
            val external = captured.copy(hadUncertainDelivery = true, source = captured.source!!.copy(phase = ChannelSourcePhase.External)); store.write(external)
            val reopened = ChannelPendingFileStore({ root }); val recovered = reopened.read(scope)!!
            assertEquals(external.mutation.body, recovered.mutation.body); assertEquals(CH_SOURCE, recovered.source!!.operationId)
            assertTrue(runCatching { reopened.write(external.copy(source = external.source!!.copy(operationId = CH_TURN))) }.isFailure)
            assertTrue(runCatching { reopened.write(captured) }.isFailure)
            val delegated = external.copy(source = external.source!!.copy(phase = ChannelSourcePhase.NormalDelegated,
                normalDecisionJson = """{"version":1,"operation_id":"$CH_SOURCE"}""")); reopened.write(delegated)
            assertTrue(runCatching { reopened.write(external) }.isFailure)
            val accepted = delegated.copy(source = delegated.source!!.copy(phase = ChannelSourcePhase.Canonical,
                canonicalFactJson = """{"version":1,"operation_id":"$CH_SOURCE","eof_accepted":true}""")); reopened.write(accepted)
            assertEquals(accepted.source, ChannelPendingFileStore({ root }).read(scope)!!.source)
            assertTrue(runCatching { reopened.write(accepted.copy(source = accepted.source!!.copy(canonicalFactJson = """{"version":1,"operation_id":"$CH_SOURCE","eof_accepted":false}"""))) }.isFailure)
            reopened.clear(scope, CH_OPERATION)
            // Prior records with no source field remain decodable with the same format/path/writer.
            val legacy = ChannelPendingRecord(scope, 1, 2, personalSkip(), true); reopened.write(legacy)
            assertNull(ChannelPendingFileStore({ root }).read(scope)!!.source)
        } finally { Files.walk(root).use { it.sorted(Comparator.reverseOrder()).forEach(Files::delete) } }
    }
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
