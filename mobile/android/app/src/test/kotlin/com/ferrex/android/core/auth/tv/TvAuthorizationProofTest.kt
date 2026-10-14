package com.ferrex.android.core.auth.tv

import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.util.Base64
import java.util.UUID

class TvAuthorizationProofTest {
    @Test fun backendPublishedTranscriptsConformForAllFourOperations() {
        val v = tvJson.parseToJsonElement(javaClass.getResource("/tv-proof-v1.json")!!.readText()).jsonObject
        val i = v.getValue("input").jsonObject
        fun value(name: String) = i.getValue(name).jsonPrimitive.content
        fun base64(hex: String) = Base64.getEncoder().encodeToString(hex.chunked(2).map { it.toInt(16).toByte() }.toByteArray())
        val device = TvDevice(value("device_id"), "ed25519", base64(value("public_key_hex")), value("platform"), value("app_version"), value("device_name"), null, value("user_agent"), false)
        val create = TvCreate(value("server_id"), value("create_id"), value("issued_at_ms"), device, base64(value("poll_secret_hex")), "")
        fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }
        assertEquals(v.getValue("device_bytes_hex").jsonPrimitive.content, hex(TvProof.device(device)))
        for (kind in listOf("create", "redeem", "cancel", "abandon")) {
            val bytes = if (kind == "create") TvProof.create(create) else TvProof.action(kind, value("challenge_id"),
                TvAction(create.server_id, create.create_id, value("${kind}_id"), when(kind) { "cancel" -> "0"; "abandon" -> "2"; else -> "1" },
                    v.getValue("request_digest_hex").jsonPrimitive.content, create.poll_secret, "", if (kind == "abandon") value("redeem_id") else null))
            val expected = v.getValue("vectors").jsonObject.getValue(kind).jsonObject
            assertEquals(expected.getValue("message_hex").jsonPrimitive.content, hex(bytes))
            assertEquals(expected.getValue("sha256").jsonPrimitive.content, TvProof.digest(bytes))
        }
    }
    @Test fun qrCanOnlyPrefillTheCurrentlySelectedServerAndContainsNoRedirectOrSecrets() {
        val link = TvAuthorizationLink.encode(SERVER, "0123ABCD")
        assertEquals("0123ABCD", TvAuthorizationLink.parse(link)!!.code)
        assertTrue(TvAuthorizationLink.parse(link)!!.matches(server))
        assertFalse(TvAuthorizationLink.parse(link)!!.matches(server.copy(serverId=ACCOUNT)))
        assertNull(TvAuthorizationLink.parse(link + "&code=0123ABCD"))
        assertNull(TvAuthorizationLink.parse(link + "&origin=https://elsewhere.invalid"))
        assertNull(TvAuthorizationLink.parse(link.replace("0123ABCD", "%30" + "123ABCD")))
        assertFalse(link.contains("poll_secret"))
    }
    @Test fun noncanonicalInputsAndAbandonWithoutRedeemBindingAreRefused() {
        listOf("00", "-1", "9223372036854775808", "1.0").forEach { assertThrows(Exception::class.java) { decimal(it) } }
        assertThrows(Exception::class.java) { canonicalUuid("00112233-4455-6677-8899-AABBCCDDEEFF") }
        assertThrows(Exception::class.java) { TvProof.decode("AA==",32) }
        val id = "00112233-4455-6677-8899-aabbccddeeff"
        assertThrows(Exception::class.java) { TvProof.action("abandon", id, TvAction(id,id,id,"2","0".repeat(64),"", "")) }
        val v7 = UUID.fromString(uuidV7(1720000000000)); assertEquals(7,v7.version()); assertEquals(2,v7.variant())
        assertEquals("0123ABCD", normalizeTvCode("0123-abcd")); assertNull(normalizeTvCode("TV-4829")); assertNull(normalizeTvCode("IIIIIIII"))
    }
}
