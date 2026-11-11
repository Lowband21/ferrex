package com.ferrex.android.core.api

import com.ferrex.presentation.core.ConnectionFailure
import com.ferrex.presentation.core.ConnectionResult
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The OkHttp 401 hook (D6): a 401 on the current token is reported to the connection lifecycle,
 * which classifies a refresh's outcome; the hook keeps only its single-flight refresh and replay.
 */
class TokenRefreshAuthenticatorTest {
    private fun refused(status: Int?, body: String = ""): Pair<Request?, ConnectionResult> = MockWebServer().use { server ->
        repeat(2) { server.enqueue(MockResponse().setResponseCode(status ?: 200).setBody(body)) }
        server.start()
        val interceptor = AuthInterceptor().apply { setAccessToken("old-access") }
        val authenticator = TokenRefreshAuthenticator(ServerConfig().apply { setUrl(server.url("/").toString()) }, interceptor)
        val reports = mutableListOf<Long>()
        authenticator.refreshTokenProvider = { "refresh" }
        authenticator.onUnauthorized = { epoch, _ -> reports += epoch }
        val retry = authenticator.authenticate(null, unauthorizedResponse(authorizedUserRequest("old-access")))
        // Reported once, and the refused token stays until the lifecycle ends the session.
        assertEquals(listOf(7L), reports)
        assertEquals("old-access", interceptor.accessToken)
        retry to authenticator.refresh(null)
    }

    @Test
    fun retryGuardReportsTheRefusedReplayWithoutRefreshingAgain() {
        val interceptor = AuthInterceptor()
        interceptor.setAccessToken("old-access")
        val authenticator = TokenRefreshAuthenticator(ServerConfig(), interceptor)
        val reports = mutableListOf<Pair<Long, Long>>()
        authenticator.refreshTokenProvider = { error("provider should not be called") }
        authenticator.onUnauthorized = { epoch, revision -> reports += epoch to revision }

        val request = authorizedUserRequest("old-access").newBuilder()
            .header(TokenRefreshAuthenticator.RETRY_HEADER, "true")
            .build()

        assertNull(authenticator.authenticate(null, unauthorizedResponse(request)))
        assertEquals(listOf(7L to interceptor.credentialRevision.value), reports)
        assertEquals("old-access", interceptor.accessToken)
    }

    @Test
    fun missingRefreshTokenIsReportedAndTheLifecycleRefreshAnswers401() {
        val interceptor = AuthInterceptor()
        interceptor.setAccessToken("old-access")
        val authenticator = TokenRefreshAuthenticator(ServerConfig(), interceptor)
        val reports = mutableListOf<Long>()
        authenticator.refreshTokenProvider = { null }
        authenticator.onUnauthorized = { epoch, _ -> reports += epoch }

        assertNull(authenticator.authenticate(null, unauthorizedResponse(authorizedUserRequest("old-access"))))
        assertEquals(listOf(7L), reports)
        assertEquals(ConnectionResult.Failed(ConnectionFailure.Http(401.toUShort())), authenticator.refresh(null))
    }

    @Test
    fun refusedRefreshIsClassifiedByTheLifecycle() {
        val (retry, result) = refused(401, "revoked")
        assertNull(retry)
        assertEquals(ConnectionResult.Failed(ConnectionFailure.Http(401.toUShort())), result)
    }

    @Test
    fun unavailableRefreshIsClassifiedByTheLifecycle() {
        val (retry, result) = refused(503, "unavailable")
        assertNull(retry)
        assertEquals(ConnectionResult.Failed(ConnectionFailure.Http(503.toUShort())), result)
    }

    @Test
    fun emptyOrUnreadableRefreshIsInvalid() {
        for (body in listOf("", "not-json")) {
            val (retry, result) = refused(null, body)
            assertNull(retry)
            assertEquals(ConnectionResult.Failed(ConnectionFailure.Invalid), result)
        }
    }

    @Test
    fun successfulRefreshReturnsRetriedRequestWithNewBearerAndPersistsTokens() {
        MockWebServer().use { server ->
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody(
                        """
                        {"status":"success","data":{"access_token":"new-access","refresh_token":"rotated-refresh","expires_in":3600}}
                        """.trimIndent(),
                    ),
            )
            server.start()

            val interceptor = AuthInterceptor()
            interceptor.setAccessToken("old-access")
            val config = ServerConfig().apply { setUrl(server.url("/").toString()) }
            val authenticator = TokenRefreshAuthenticator(config, interceptor)
            var persisted: AuthTokens? = null
            val reported = mutableListOf<Long>()
            authenticator.refreshTokenProvider = { "refresh" }
            authenticator.onTokenRefreshed = {
                tokens, _ -> persisted = tokens
                true
            }
            authenticator.onUnauthorized = { _, revision -> reported += revision }

            val retry = authenticator.authenticate(null, unauthorizedResponse(authorizedUserRequest("old-access")))

            assertEquals("Bearer new-access", retry?.header("Authorization"))
            assertEquals("true", retry?.header(TokenRefreshAuthenticator.RETRY_HEADER))
            assertEquals("new-access", interceptor.accessToken)
            assertEquals("rotated-refresh", persisted?.refreshToken)
            assertEquals("/api/v1/auth/refresh", server.takeRequest().path)
            // The lifecycle's Refresh for that report joins this one: a token was published since (C2).
            assertEquals(ConnectionResult.Refreshed, authenticator.refresh(reported.single()))
            assertEquals(1, server.requestCount)
        }
    }

    @Test
    fun failedPersistenceDoesNotInstallTokenOrRetryRequest() {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"access_token":"new","refresh_token":"new-refresh"}}"""))
            server.start()
            val interceptor = AuthInterceptor().apply { setAccessToken("old") }
            val config = ServerConfig().apply { setUrl(server.url("/").toString()) }
            val authenticator = TokenRefreshAuthenticator(config, interceptor)
            authenticator.refreshTokenProvider = { "refresh" }
            authenticator.onTokenRefreshed = { _, _ -> false }
            assertNull(authenticator.authenticate(null, unauthorizedResponse(authorizedUserRequest("old"))))
            assertEquals("old", interceptor.accessToken)
        }
    }

    @Test
    fun delayedHttpRefreshCannotPersistOrRetryAfterLogoutAndNewSession() {
        MockWebServer().use { server ->
            val arrived = java.util.concurrent.CountDownLatch(1)
            val release = java.util.concurrent.CountDownLatch(1)
            server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: okhttp3.mockwebserver.RecordedRequest): MockResponse {
                    arrived.countDown()
                    check(release.await(5, java.util.concurrent.TimeUnit.SECONDS))
                    return MockResponse().setBody("""{"status":"success","data":{"access_token":"late","refresh_token":"late-refresh"}}""")
                }
            }
            server.start()
            val interceptor = AuthInterceptor().apply { setAccessToken("old") }
            val config = ServerConfig().apply { setUrl(server.url("/").toString()) }
            val authenticator = TokenRefreshAuthenticator(config, interceptor)
            authenticator.refreshTokenProvider = { "refresh" }
            var persisted = false
            authenticator.onTokenRefreshed = {
                _, _ -> persisted = true
                true
            }
            val executor = java.util.concurrent.Executors.newSingleThreadExecutor()
            try {
                val result = executor.submit<Request?> { authenticator.authenticate(null, unauthorizedResponse(authorizedUserRequest("old"))) }
                assertTrue(arrived.await(5, java.util.concurrent.TimeUnit.SECONDS))
                interceptor.clearAccessToken()
                config.setUrl("http://other-server")
                interceptor.setAccessToken("other-account")
                release.countDown()
                assertNull(result.get(5, java.util.concurrent.TimeUnit.SECONDS))
                org.junit.Assert.assertFalse(persisted)
                assertEquals("other-account", interceptor.accessToken)
            } finally {
                release.countDown()
                executor.shutdownNow()
            }
        }
    }

    @Test
    fun boundHttpChainRefreshesOutsidePublicationMonitorAndRetainsRetryIdentity() = kotlinx.coroutines.runBlocking {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(401))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"access_token":"fresh","refresh_token":"rotated"}}"""))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"id":"user","username":"name"}}"""))
            server.start()
            val base = server.url("/").toString().trimEnd('/')
            val interceptor = AuthInterceptor()
            interceptor.beginAuthOperation(base)
            interceptor.setAccessToken("old")
            val config = ServerConfig().apply { setUrl(base) }
            val authenticator = TokenRefreshAuthenticator(config, interceptor)
            authenticator.refreshTokenProvider = { "refresh" }
            authenticator.onTokenRefreshed = { _, _ ->
                org.junit.Assert.assertFalse(Thread.holdsLock(interceptor))
                true
            }
            val client = FerrexApiClient(
                okhttp3.OkHttpClient.Builder().addInterceptor(interceptor).authenticator(authenticator).build(),
                config,
            )
            assertTrue(client.currentUser(interceptor.bindAuthRequest(base)) is ApiResult.Success)
            assertEquals("Bearer old", server.takeRequest().getHeader("Authorization"))
            assertEquals(FerrexApiClient.Routes.REFRESH, server.takeRequest().path)
            val retried = server.takeRequest()
            assertEquals("Bearer fresh", retried.getHeader("Authorization"))
            assertEquals("true", retried.getHeader(TokenRefreshAuthenticator.RETRY_HEADER))
        }
    }

    @Test
    fun automaticRefreshDoesNotRedirectCredentialBodyToAnotherOrigin() {
        MockWebServer().use { origin ->
            MockWebServer().use { destination ->
                origin.start()
                destination.start()
                origin.enqueue(MockResponse().setResponseCode(307).setHeader("Location", destination.url("/capture")))
                destination.enqueue(MockResponse().setResponseCode(500))
                val interceptor = AuthInterceptor().apply { setAccessToken("old") }
                val config = ServerConfig().apply { setUrl(origin.url("/").toString()) }
                val authenticator = TokenRefreshAuthenticator(config, interceptor)
                authenticator.refreshTokenProvider = { "secret-refresh" }
                assertNull(authenticator.authenticate(null, unauthorizedResponse(authorizedUserRequest("old"))))
                assertEquals(1, origin.requestCount)
                assertEquals(0, destination.requestCount)
            }
        }
    }

    private fun authorizedUserRequest(token: String): Request = Request.Builder()
        .url("http://ferrex.local/api/v1/users/me")
        .header("Authorization", "Bearer $token")
        .tag(ConnectionRequestEpoch::class.java, ConnectionRequestEpoch(7))
        .build()

    private fun unauthorizedResponse(request: Request): Response = Response.Builder()
        .request(request)
        .protocol(Protocol.HTTP_1_1)
        .code(401)
        .message("Unauthorized")
        .build()
}
