package com.ferrex.android.core.companion.wire

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

internal fun wireId(n: Int) = WireUuid("00000000-0000-0000-0000-${n.toString().padStart(12, '0')}")
internal fun ordinary() = PlaybackContext.Ordinary(OrdinaryViewingBinding(1, wireId(1), MediaId(MediaId.Kind.Episode, wireId(2)),
    CanonicalMediaKey.Episode(CanonicalProvider.Tmdb, 42, 2, 3), wireId(3), wireId(4), 5, 6, ProgressPolicy.Ordinary))
internal fun request() = SubmitCommand(1, wireId(20), "2026-10-14T02:00:00Z", "2026-10-14T02:00:30Z", wireId(21), 2,
    ExpectedPlayback(ReceiverFence(wireId(22), 3, 4), 5, ordinary()), Action.Seek(32_000))
internal fun snapshot() = ReceiverSnapshot(1, ReceiverFence(wireId(22), 3, 4), 5, ordinary(), RuntimeState.Playing,
    ConfirmedPosition(9, 30_000, 100_000), PlayerVolume(500, false), listOf(Track("audio:1", "English", "eng")),
    listOf(Track("sub:1", "English", "eng")), "audio:1", null, ReceiverCapabilities(listOf(ContextKind.Ordinary), emptyList()))

class ConnectedPlaybackWireTest {
    @Test fun personalRustFlattenedTicketRetainsPolicyCursorAndFullIdentity() {
        // Exact Rust field/tag shape, independent of Kotlin serializer output.
        val json = """{"kind":"personal_channel","mode_revision":7,"session_revision":8,"ticket":{
          "directive_id":"${wireId(1).value}","channel_id":"${wireId(2).value}","session_id":"${wireId(3).value}",
          "occurrence_id":"${wireId(4).value}","server_generation":5,"lease_epoch":null,"media_id":{"Episode":"${wireId(6).value}"},"resume_position_ms":1234,
          "viewing_binding":{"version":1,"turn_id":"${wireId(7).value}","source_id":"${wireId(8).value}","viewing_id":"${wireId(9).value}",
          "canonical_media_key":{"kind":"episode","provider":"tmdb","series_id":42,"season_number":2,"episode_number":3},
          "progress_policy":"independent","cursor_id":"${wireId(10).value}","cursor_cycle":11}}}"""
        val context = connectedJson.decodeFromString<PlaybackContext>(json) as PlaybackContext.PersonalChannel
        context.validate()
        assertEquals(ProgressPolicy.Independent, context.ticket.viewingBinding.progressPolicy)
        assertEquals(wireId(10), context.ticket.viewingBinding.cursorId)
        assertEquals(11L, context.ticket.viewingBinding.cursorCycle)
        assertEquals(MediaId.Kind.Episode, context.ticket.mediaId.kind)
        val encoded = connectedJson.encodeToJsonElement<PlaybackContext>(context).jsonObject
        assertEquals(7, encoded.getValue("mode_revision").jsonPrimitive.int)
        assertFalse(encoded.getValue("ticket").jsonObject.containsKey("ticket"))
        val missing = encoded.toMutableMap().apply {
            this["ticket"] = JsonObject(encoded.getValue("ticket").jsonObject.filterKeys { it != "viewing_binding" })
        }
        assertTrue(runCatching { connectedJson.decodeFromJsonElement<PlaybackContext>(JsonObject(missing)) }.isFailure)
    }
    @Test fun unknownVariantsInvalidIntegersAndNilIdentityCannotBecomeGenericPlaybackSuccess() {
        assertTrue(runCatching { connectedJson.decodeFromString<PlaybackContext>("""{"kind":"broadcast"}""") }.isFailure)
        assertTrue(runCatching { connectedJson.decodeFromString<Action>("""{"kind":"wake"}""") }.isFailure)
        assertTrue(runCatching { WireUuid("00000000-0000-0000-0000-000000000000") }.isFailure)
        assertTrue(runCatching { snapshot().copy(position = ConfirmedPosition(0, 0, null)).validate() }.isFailure)
        assertTrue(runCatching { snapshot().copy(context = null).validate() }.isFailure)
        assertTrue(runCatching { snapshot().copy(volume = PlayerVolume(1001, false)).validate() }.isFailure)
    }
    @Test fun preparedChannelRevisionsAndServerSuppliedDeliveryDigestRemainDistinctFacts() {
        val ticket = ChannelPlaybackTicket(wireId(1), wireId(2), wireId(3), wireId(4), 5, null, MediaId(MediaId.Kind.Movie, wireId(6)), 7)
        val prepared: PreparedPlayback = PreparedPlayback.FiniteChannel(8, 9, ticket, 12, 10)
        val encoded = connectedJson.encodeToJsonElement(prepared).jsonObject
        assertEquals(8, encoded.getValue("mode_revision").jsonPrimitive.int)
        assertEquals(9, encoded.getValue("session_revision").jsonPrimitive.int)
        assertEquals(12, encoded.getValue("initial_viewing_revision").jsonPrimitive.int)
        val issued: PreparedPlayback = PreparedPlayback.Ordinary(ordinary().binding, 57, 10)
        val issuedJson = connectedJson.encodeToJsonElement(issued).jsonObject
        assertEquals(57, issuedJson.getValue("initial_viewing_revision").jsonPrimitive.int)
        assertEquals(6, issuedJson.getValue("binding").jsonObject.getValue("revision").jsonPrimitive.int)
        assertTrue(runCatching { connectedJson.decodeFromJsonElement<PreparedPlayback>(
            JsonObject(issuedJson.filterKeys { it != "initial_viewing_revision" })) }.isFailure)
        val original = request()
        val receipt = CommandReceipt(1, original.operationId, 1, original.issuedAt, original.expiresAt, original.expected,
            original.action, Execution.Pending, null, null, null)
        val delivery = CommandDelivery(11, receipt, "server-supplied-digest")
        val roundtrip = connectedJson.decodeFromString<CommandDelivery>(connectedJson.encodeToString(delivery))
        assertEquals("server-supplied-digest", roundtrip.payloadDigest)
        assertEquals(roundtrip.payloadDigest, AcknowledgeDelivery(roundtrip.payloadDigest).payloadDigest)
        assertEquals(original.expected, roundtrip.receipt.expected)
    }
}
