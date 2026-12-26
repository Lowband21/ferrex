package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test
import java.util.UUID

class SharingTest {
    private val author = SharingSettings(ItemVisibility.Private, 7, true, true)
    private val a = SharingPerson(UUID.randomUUID().toString(), "Alex", "one")
    private val b = SharingPerson(UUID.randomUUID().toString(), "Alex", "two")

    @Test fun progressHasItsOwnChoiceAndSharesTheAudienceRevision() {
        val draft = SharingDraft(author.copy(visibility = ItemVisibility.Public, progress = ChannelProgress.Shared))
        assertNull(draft.change())
        val changed = draft.copy(progress = ChannelProgress.Individual)
        val request = requireNotNull(changed.change())
        assertEquals(7L, request.revision)
        assertTrue(Json.encodeToString(SharingChange.serializer(), request).contains("\"channel_progress\":\"individual\""))
        assertNull(requireNotNull(changed.choose(ItemVisibility.Private).change()).progress)
        assertNull(SharingDraft(author).choose(ItemVisibility.Public).change()?.progress)
    }

    @Test fun audienceRequiresPermissionAndReplacesSelectionsByIdentity() {
        val denied = SharingDraft(author.copy(canChoose = false))
        assertEquals(denied, denied.choose(ItemVisibility.Shared))
        val draft = SharingDraft(author).choose(ItemVisibility.Shared).loaded(listOf(a, b))
        assertNull(draft.change())
        assertNull(draft.toggle("unknown").change())
        val both = draft.toggle(a.id).toggle(b.id)
        assertEquals(listOf(a.id, b.id).sorted(), both.change()?.selected)
        assertEquals(listOf(a.id), both.toggle(b.id).change()?.selected)
        val publicChoice = both.choose(ItemVisibility.Public)
        assertNull(publicChoice.people)
        assertEquals(SharingChange(ItemVisibility.Public, 7, emptyList()), publicChoice.change())
        assertNull(both.choose(ItemVisibility.Private).change())
        assertNull(SharingDraft(author.copy(isOwner = false), ItemVisibility.Public).change())
    }

    @Test fun lateDirectoryCannotCrossAnAccountChange() = runTest {
        val authority = CollectionAuthority("https://fixture.invalid", "owner", "test")
        var current = true
        val fake = object : SharingTransport {
            override suspend fun people(authority: CollectionAuthority): ApiResult<List<SharingPerson>> {
                current = false
                return ApiResult.Success(listOf(a, b))
            }
        }
        val session = SharingSession(authority, fake, { current }, {})
        assertTrue(session.people() is ApiResult.HttpError)
        assertTrue(session.save(SharingTarget(SharingKind.Collection, a.id),
            SharingChange(ItemVisibility.Shared, 7, listOf(a.id))) is ApiResult.HttpError)
    }

    @Test fun sharingTransportUsesAuthenticatedReadsAndReplacesTheWholeAudience() = runBlocking {
        MockWebServer().use { server ->
            val authority = CollectionAuthority(server.url("/").toString().trimEnd('/'), "owner", "session")
            val transport = OkHttpCollectionTransport(OkHttpClient(), { CollectionCredentials(authority, "test-only") })
            val collection = SharingTarget(SharingKind.Collection, a.id)
            val channel = SharingTarget(SharingKind.Channel, b.id)
            val settings = """{"visibility":"shared","revision":7,"is_owner":true,"can_share_with_users":true,"shared_user_ids":["${a.id}"]}"""
            server.enqueue(MockResponse().setBody("""{"status":"success","data":$settings}"""))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":[{"id":"${a.id}","display_name":"Alex","username":"one"}]}"""))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":$settings}"""))
            server.enqueue(MockResponse().setResponseCode(403))
            val read = transport.visibility(authority, collection)
            assertEquals(listOf(a.id), (read as ApiResult.Success).data.selected)
            assertEquals(listOf(a), (transport.people(authority) as ApiResult.Success).data)
            val request = SharingChange(ItemVisibility.Shared, 6, listOf(a.id))
            assertEquals(read.data, (transport.saveVisibility(authority, channel, request) as ApiResult.Success).data)
            assertEquals(403, (transport.people(authority) as ApiResult.HttpError).code)
            for ((method, path) in listOf("GET" to "/api/v1/collections/${a.id}/visibility",
                "GET" to "/api/v1/sharing/users", "PUT" to "/api/v1/channels/${b.id}/visibility",
                "GET" to "/api/v1/sharing/users")) {
                val sent = server.takeRequest()
                assertEquals(method, sent.method)
                assertEquals(path, sent.path)
                assertEquals("Bearer test-only", sent.getHeader("Authorization"))
                assertEquals("no-store", sent.getHeader("Cache-Control"))
                if (method == "PUT") {
                    val expected = """{"visibility":"shared","expected_revision":6,"shared_user_ids":["${a.id}"]}"""
                    assertEquals(Json.parseToJsonElement(expected), Json.parseToJsonElement(sent.body.readUtf8()))
                }
            }
        }
    }
}
