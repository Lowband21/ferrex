package com.ferrex.android.core.remote

import java.nio.file.Files
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import org.junit.Assert.*
import org.junit.Test

class RemoteWireGoldenFixtureTest {
    @Test fun trackIntentIsOptionalOnOldWireAndPortableOnNewWire() {
        val id = Id("00000000-0000-0000-0000-000000000001")
        val old = Load(id, OwnerRev(1u), Item(id, Kind.Video), From.Start, Start.Playing, emptyList())
        val encoded = RemoteWire.json.encodeToString(old)
        assertFalse(encoded.contains("track_intent"))
        assertNull(RemoteWire.json.decodeFromString<Load>(encoded).track_intent)
        val explicit = old.copy(track_intent = TrackIntent(TrackSubtitleMode.Off, "ja", null))
        assertEquals(explicit, RemoteWire.json.decodeFromString<Load>(RemoteWire.json.encodeToString(explicit)))
        assertTrue(RemoteWire.json.encodeToString(explicit).contains("\"subtitle_mode\":\"off\""))
    }
    @Test
    fun sharedRustWireFixturesDecodeInKotlin() {
        val directory = Files.createTempDirectory("ferrex-remote-golden").toFile()
        try {
            for (name in listOf("client-v1", "receipts-v1", "server-v1", "unknown-fields", "invalid-variants", "play-session-v1")) {
                val bytes = requireNotNull(javaClass.classLoader?.getResourceAsStream("remote/$name.json")).use { it.readBytes() }
                directory.resolve("$name.json").writeBytes(bytes)
            }
            com.ferrex.remote.fixture.main(arrayOf(directory.absolutePath))
        } finally {
            directory.deleteRecursively()
        }
    }
    @Test fun channelPhaseCommandsMatchExistingRustUuidV5WireIdentity() {
        val controller=DeviceKey(Id("00000000-0000-0000-0000-000000000064"),Id("00000000-0000-0000-0000-000000000001"))
        val intent=IntentKey(controller,Id("00000000-0000-0000-0000-000000000320"))
        val boot=Id("00000000-0000-0000-0000-0000000003e7")
        val expected=mapOf(
            "exit-channel" to "c83edd16-4e4b-5cb2-9cb8-815dcfe0f0de",
            "load-channel" to "43dad744-7e7a-5953-b475-0a437e84e596",
            "cancel-channel" to "dc769a77-534a-53de-a1d4-9824d8d2767d",
            "restore-channel" to "3b2315ed-1aeb-5565-ae72-4cc7f3aadf7b")
        for((phase,id) in expected) org.junit.Assert.assertEquals(phase,Id(id),assignedCommandId(boot,intent,phase))
    }

}
