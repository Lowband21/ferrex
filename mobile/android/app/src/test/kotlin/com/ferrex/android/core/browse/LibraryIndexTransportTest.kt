package com.ferrex.android.core.browse

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class LibraryIndexTransportTest {
    @Test
    fun decodesRkyvArchivedIndicesResponseShape() {
        val bytes = byteArrayOf(
            0x01, 0x00, 0x00, 0x00,
            0x02, 0x00, 0x00, 0x00,
            0x03, 0x00, 0x00, 0x00,
            0x70, 0x11, 0x01, 0x00,
            0x01, 0x00, 0x00, 0x00,
            0xec.toByte(), 0xff.toByte(), 0xff.toByte(), 0xff.toByte(),
            0x04, 0x00, 0x00, 0x00,
        )

        val indices = OkHttpLibraryIndexTransport.decodeArchivedIndices(bytes).getOrThrow()

        assertEquals(listOf(1, 2, 3, 70_000), indices)
    }

    @Test
    fun rejectsOutOfBoundsArchivedIndicesResponse() {
        val corrupt = byteArrayOf(
            0x01, 0x00, 0x00, 0x00,
            0x7f, 0x00, 0x00, 0x00,
            0x03, 0x00, 0x00, 0x00,
        )

        assertTrue(OkHttpLibraryIndexTransport.decodeArchivedIndices(corrupt).isFailure)
    }

    /** One typed pass must accept and reject the same envelopes as the former JsonElement tree plus second decode. */
    @Test
    fun singlePassEnvelopeDecodeMatchesTreeDecode() {
        fun <T> tree(text: String, decode: (JsonElement) -> T): T {
            val envelope = indexJson.parseToJsonElement(text).jsonObject
            require(envelope.getValue("status").jsonPrimitive.content == "success")
            return decode(envelope.getValue("data"))
        }
        val binding = indexBinding()
        val request = LibraryCatalogRequest.create(INDEX039_LIBRARY, MovieSortMode.TitleAsc, MovieFilterMode.All)
        val response = indexJson.encodeToString(indexResponse(binding, request))
        val capabilities = indexJson.encodeToString(indexCapabilities())
        fun env(status: String, data: String) = "{\"status\":$status,\"data\":$data}"
        val capabilityBodies = listOf(env("\"success\"", capabilities), env("\"error\"", capabilities), env("null", capabilities),
            env("true", capabilities), env("\"success\"", "null"), env("\"success\"", "{}"), env("\"success\"", "{\"schema_version\":\"1\"}"),
            env("\"success\"", "{\"schema_version\":1.5}"), env("\"success\"", "{\"schema_version\":1,\"all_libraries_v1\":\"true\"}"),
            env("\"success\"", "{\"schema_version\":1,\"supported_sorts\":[1]}"), env("\"success\"", "{\"schema_version\":1,\"supported_sorts\":null}"),
            env("\"success\"", "{\"schema_version\":1,\"unknown\":{\"deep\":[1,2]}}"), "{\"data\":$capabilities}", "{\"status\":\"success\"}",
            "{\"data\":$capabilities,\"status\":\"success\"}", "[]", "\"success\"", "{\"status\":\"success\",\"data\":$capabilities,\"more\":1}")
        for (body in capabilityBodies) {
            val old = runCatching { tree(body) { indexJson.decodeFromJsonElement<LibraryIndexCapabilities>(it) } }
            val new = runCatching { decodeIndexEnvelope<LibraryIndexCapabilities>(body) }
            assertEquals(body, old.getOrNull(), new.getOrNull()); assertEquals(body, old.isSuccess, new.isSuccess)
        }
        val responseBodies = listOf(env("\"success\"", response), env("\"success\"", response.replace("\"complete\":true", "\"complete\":\"true\"")),
            env("\"success\"", response.replace("\"catalog_sequence\":4", "\"catalog_sequence\":\"4\"")),
            env("\"success\"", response.replace("\"kind\":\"movie\"", "\"kind\":\"season\"")),
            env("\"success\"", response.replace("\"kind\":\"movie\"", "\"kind\":\"podcast\"")),
            env("\"success\"", response.replace(indexMovie(3), "not-a-uuid")),
            env("\"success\"", response.replace(indexMovie(3), "AAAAAAAA-0000-0000-0000-000000000003")),
            env("\"success\"", response.replace("\"normalized_query\":{", "\"normalized_query\":[{").replace(",\"observation\"", "],\"observation\"")),
            env("\"success\"", response.replace("\"normalized_query\":", "\"ignored\":1,\"normalized_query\":")))
        for (body in responseBodies) {
            val old = runCatching { tree(body) { indexJson.decodeFromJsonElement<LibraryCatalogResponse>(it) } }
            val new = runCatching { decodeIndexEnvelope<LibraryCatalogResponse>(body) }
            assertEquals(body.take(200), old.getOrNull(), new.getOrNull()); assertEquals(body.take(200), old.isSuccess, new.isSuccess)
        }
        assertEquals(indexResponse(binding, request), decodeIndexEnvelope<LibraryCatalogResponse>(env("\"success\"", response)))
    }
}
