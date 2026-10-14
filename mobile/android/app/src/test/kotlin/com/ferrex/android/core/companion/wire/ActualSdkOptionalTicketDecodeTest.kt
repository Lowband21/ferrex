package com.ferrex.android.core.companion.wire

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class ActualSdkOptionalTicketDecodeTest {
    @Test fun capturedFiniteAndPersonalOmittedLeaseDecodeWithoutRewritingSdkPacketOrRelaxingRequiredIdentity() {
        for (kind in listOf("finite_channel", "personal_channel")) {
            val bytes = javaClass.getResourceAsStream("/companion/actual-sdk-$kind-omitted-lease-eof.json")!!.use { it.readBytes() }
            val raw = connectedJson.parseToJsonElement(bytes.toString(Charsets.UTF_8)).jsonObject
            val packet = connectedJson.decodeFromJsonElement<SubmitQueueBoundary>(raw)
            val command = packet.eof.jsonObject.getValue("request").jsonObject.getValue("command").jsonObject
            val ticket = command.getValue("ticket").jsonObject
            assertFalse(ticket.containsKey("lease_epoch")); assertTrue(packet.hasFactualSourceEof()); assertTrue(packet.validForDispatch())
            when (val context = packet.snapshot.context) {
                is PlaybackContext.FiniteChannel -> {
                    val decoded = connectedJson.decodeFromJsonElement<ChannelPlaybackTicket>(ticket)
                    assertNull(decoded.leaseEpoch); assertEquals(context.ticket, decoded)
                    assertTrue(runCatching { connectedJson.decodeFromJsonElement<ChannelPlaybackTicket>(JsonObject(ticket - "directive_id")) }.isFailure)
                    assertTrue(runCatching { connectedJson.decodeFromJsonElement<ChannelPlaybackTicket>(JsonObject(ticket + ("unknown_identity" to JsonPrimitive(true)))) }.isFailure)
                }
                is PlaybackContext.PersonalChannel -> {
                    val decoded = connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(ticket)
                    assertNull(decoded.leaseEpoch); assertEquals(context.ticket, decoded)
                    assertTrue(runCatching { connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(JsonObject(ticket - "viewing_binding")) }.isFailure)
                    assertTrue(runCatching { connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(JsonObject(ticket + ("unknown_identity" to JsonPrimitive(true)))) }.isFailure)
                }
                else -> error("Captured channel absent")
            }
            val sent = connectedJson.parseToJsonElement(connectedJson.encodeToString(packet)).jsonObject
            assertEquals(raw.getValue("eof").toString(), sent.getValue("eof").toString())
        }
        val movieBytes = javaClass.getResourceAsStream("/companion/actual-sdk-personal-movie-omitted-optionals.json")!!.use { it.readBytes() }
        val movie = connectedJson.parseToJsonElement(movieBytes.toString(Charsets.UTF_8)).jsonObject
        val binding = movie.getValue("viewing_binding").jsonObject
        assertFalse(movie.containsKey("lease_epoch")); assertFalse(binding.containsKey("cursor_id")); assertFalse(binding.containsKey("cursor_cycle"))
        val decoded = connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(movie)
        assertNull(decoded.leaseEpoch); assertNull(decoded.viewingBinding.cursorId); assertNull(decoded.viewingBinding.cursorCycle)
        PlaybackContext.PersonalChannel(8, 8, decoded).validate()
        assertEquals(ProgressPolicy.Ordinary, decoded.viewingBinding.progressPolicy)
        assertTrue(runCatching { connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(JsonObject(movie - "channel_id")) }.isFailure)
        val invalid = decoded.copy(viewingBinding = decoded.viewingBinding.copy(progressPolicy = ProgressPolicy.Independent))
        assertTrue(runCatching { PlaybackContext.PersonalChannel(8, 8, invalid).validate() }.isFailure)
    }
}
