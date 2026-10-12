package com.ferrex.android.core.api

import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.assertFalse
import org.junit.Test

class AuthInterceptorTest {
    @Test
    fun injectsAndClearsBearerToken() {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
            server.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
            server.start()

            val interceptor = AuthInterceptor()
            val client = OkHttpClient.Builder().addInterceptor(interceptor).build()
            interceptor.setAccessToken("access-token")

            client.newCall(Request.Builder().url(server.url("/api/v1/users/me")).build()).execute().close()
            assertEquals("Bearer access-token", server.takeRequest().getHeader("Authorization"))

            interceptor.clearAccessToken()
            client.newCall(Request.Builder().url(server.url("/api/v1/users/me")).build()).execute().close()
            assertNull(server.takeRequest().getHeader("Authorization"))
        }
    }

    @Test fun duplicateRefreshDoesNotAdvanceRevisionOrRevokeFreshAuthority() {
        val auth = AuthInterceptor()
        auth.setAccessToken("fixture-first")
        val epoch = auth.sessionEpoch
        val first = auth.credentialRevision.value
        assertTrue(auth.setRefreshedAccessToken("fixture-second", epoch))
        assertEquals(first + 1, auth.credentialRevision.value)
        assertEquals(epoch, auth.sessionEpoch) // Existing request epoch contract stays intact.
        assertTrue(auth.setRefreshedAccessToken("fixture-second", epoch))
        assertEquals(first + 1, auth.credentialRevision.value)
        val captured = auth.contentAccessCredential()
        assertEquals("fixture-second", captured.bearer)
        assertEquals(auth.credentialRevision.value, captured.revision)
        auth.clearAccessToken()
        assertFalse(auth.setRefreshedAccessToken("late", epoch))
        assertTrue(auth.credentialRevision.value > captured.revision)
    }

    @Test
    fun skipsPublicDeviceAuthEndpoints() {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(200).setBody("{}"))
            server.start()

            val interceptor = AuthInterceptor()
            val client = OkHttpClient.Builder().addInterceptor(interceptor).build()
            interceptor.setAccessToken("access-token")

            client.newCall(Request.Builder().url(server.url("/api/v1/auth/device/login")).build()).execute().close()

            assertNull(server.takeRequest().getHeader("Authorization"))
        }
    }
}
