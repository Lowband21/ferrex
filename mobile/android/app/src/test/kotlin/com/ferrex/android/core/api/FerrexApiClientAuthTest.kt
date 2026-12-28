package com.ferrex.android.core.api

import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.async
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CoroutineDispatcher
import kotlin.coroutines.CoroutineContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FerrexApiClientAuthTest {
    @Test fun ordinaryLoopbackServerCannotReportDirectTransportFailure() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(502).setHeader("X-Ferrex-Direct-Unavailable", "1"))
            val base = server.url("/__ferrex_connect/example").toString()
            val result = client(server).getSetupStatus(base)
            assertTrue(result is ApiResult.HttpError && result.code == 502)
        }
    }

    @Test fun tvCredentialValidationUsesDeliveredBearerWithoutInvokingAuthenticator() = runTest {
        MockWebServer().use { server ->
            server.start(); server.enqueue(MockResponse().setResponseCode(401))
            val base = server.url("/").toString().trimEnd('/')
            val interceptor = AuthInterceptor(); interceptor.beginAuthOperation(base)
            val captured = interceptor.bindAuthRequest(base)
            val refreshes = java.util.concurrent.atomic.AtomicInteger()
            val http = OkHttpClient.Builder().addInterceptor(interceptor).authenticator { _, response ->
                refreshes.incrementAndGet(); response.request.newBuilder().header("Authorization", "Bearer unrelated").build()
            }.build()
            val client = FerrexApiClient(http, ServerConfig().apply { setUrl(base) })
            val result = client.currentUser(AuthRequestBinding(captured.baseUrl, captured.generation, captured.epoch, "delivered", refreshAllowed = false))
            assertTrue(result is ApiResult.HttpError && result.code == 401)
            assertEquals(0, refreshes.get()); assertEquals(1, server.requestCount)
            assertEquals("Bearer delivered", server.takeRequest().getHeader("Authorization"))
            org.junit.Assert.assertNull(interceptor.accessToken)
        }
    }
    @Test
    fun devicePasswordLoginPostsAndroidPlatformMetadata() = runTest {
        MockWebServer().use { server ->
            server.enqueue(
                MockResponse().setResponseCode(200).setBody(
                    """{"status":"success","data":{"access_token":"access","refresh_token":"refresh"}}""",
                ),
            )
            server.start()

            val result = client(server).devicePasswordLogin(
                username = "grayson",
                password = "password",
                deviceInfo = deviceInfo(),
                rememberDevice = false,
                binding = AuthRequestBinding(server.url("/").toString().trimEnd('/'), 0L, 0L, null),
            )

            assertTrue(result is ApiResult.Success)
            val request = server.takeRequest()
            assertEquals("POST", request.method)
            assertEquals("/api/v1/auth/device/login", request.path)
            val body = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
            assertEquals("false", body.getValue("remember_device").jsonPrimitive.content)
            val postedDeviceInfo = body.getValue("device_info").jsonObject
            assertEquals(
                "018f5f8d-0000-7000-8000-000000000001",
                postedDeviceInfo.getValue("device_id").jsonPrimitive.content,
            )
            assertEquals("android", postedDeviceInfo.getValue("platform").jsonPrimitive.content)
        }
    }

    @Test fun loginPostsOnlyTheChosenProofAndNeverPrintsIt() = runTest {
        MockWebServer().use { server ->
            server.start()
            val client = client(server)
            val binding = AuthRequestBinding(server.url("/").toString().trimEnd('/'), 0L, 0L, null)
            val local = DevicePasswordLoginRequest("anna", "secret", deviceInfo(), twoFactorCode = "012345")
            val provider = DevicePasswordLoginRequest(null, null, deviceInfo(), true, "key", "ed25519",
                oidcCode = "player-code", expectedUserId = "account")
            for (request in listOf(local, provider)) {
                server.enqueue(MockResponse().setResponseCode(401))
                client.deviceLogin(request, binding)
                val posted = server.takeRequest()
                assertEquals("/api/v1/auth/device/login", posted.path)
                val data = Json.parseToJsonElement(posted.body.readUtf8()).jsonObject
                assertEquals("DeviceLogin(redacted)", request.toString())
                if (request === local) {
                    assertEquals("012345", data.getValue("two_factor_code").jsonPrimitive.content)
                    assertTrue("oidc_code" !in data && "expected_user_id" !in data)
                } else {
                    assertEquals("account", data.getValue("expected_user_id").jsonPrimitive.content)
                    assertEquals("player-code", data.getValue("oidc_code").jsonPrimitive.content)
                    assertTrue("username" !in data && "password" !in data && "two_factor_code" !in data)
                }
            }
        }
    }

    @Test fun rememberedPasswordLoginSendsExplicitTrustAndPublicProof() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(200).setBody(
                """{"status":"success","data":{"access_token":"access","refresh_token":"refresh"}}"""))
            server.start()
            val public = java.util.Base64.getEncoder().encodeToString(ByteArray(32) { 7 })
            val result = client(server).rememberedDevicePasswordLogin("name", "password", deviceInfo(), public,
                AuthRequestBinding(server.url("/").toString().trimEnd('/'), 0L, 0L, null))
            assertTrue(result is ApiResult.Success)
            val request = server.takeRequest()
            assertEquals("/api/v1/auth/device/login", request.path)
            val body = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
            assertEquals("true", body.getValue("remember_device").jsonPrimitive.content)
            assertEquals(public, body.getValue("device_public_key").jsonPrimitive.content)
            assertEquals("ed25519", body.getValue("device_key_alg").jsonPrimitive.content)
        }
    }

    @Test
    fun knownDeviceUsersPostsAndroidPlatformMetadata() = runTest {
        MockWebServer().use { server ->
            server.enqueue(
                MockResponse().setResponseCode(200).setBody(
                    """{"status":"success","data":{"known_device":false,"users":[]}}""",
                ),
            )
            server.start()

            val result = client(server).knownDeviceUsers(deviceInfo())

            assertTrue(result is ApiResult.Success)
            val request = server.takeRequest()
            assertEquals("POST", request.method)
            assertEquals("/api/v1/auth/device/users", request.path)
            val postedDeviceInfo = Json.parseToJsonElement(request.body.readUtf8())
                .jsonObject
                .getValue("device_info")
                .jsonObject
            assertEquals("android", postedDeviceInfo.getValue("platform").jsonPrimitive.content)
        }
    }

    @Test
    fun queuedAuthCallsNeverAcquireReplacementCredentialsOrOrigin() = runTest {
        MockWebServer().use { oldServer -> MockWebServer().use { newServer ->
            oldServer.start()
            newServer.start()
            oldServer.enqueue(MockResponse().setResponseCode(500))
            newServer.enqueue(MockResponse().setResponseCode(500))
            for (sameOrigin in listOf(false, true)) {
                for (kind in listOf("user", "login", "refresh")) {
                    val interceptor = AuthInterceptor()
                    val oldUrl = oldServer.url("/").toString().trimEnd('/')
                    val newUrl = if (sameOrigin) oldUrl else newServer.url("/").toString().trimEnd('/')
                    interceptor.beginAuthOperation(oldUrl)
                    interceptor.setAccessToken("old-bearer")
                    val captured = interceptor.bindAuthRequest(oldUrl)
                    val config = ServerConfig().apply { setUrl(oldUrl) }
                    val queue = QueuedDispatcher()
                    val client = FerrexApiClient(OkHttpClient.Builder().addInterceptor(interceptor).build(), config, ioDispatcher = queue)
                    val request = async(Dispatchers.Unconfined) {
                        when (kind) {
                            "user" -> client.currentUser(captured)
                            "login" -> client.devicePasswordLogin("name", "password", deviceInfo(), false, captured)
                            else -> client.refreshToken("old-refresh", captured)
                        }
                    }
                    assertEquals(1, queue.tasks.size)
                    interceptor.clearAccessToken()
                    config.setUrl(newUrl)
                    interceptor.beginAuthOperation(newUrl)
                    interceptor.setAccessToken("replacement-bearer")
                    queue.tasks.removeFirst().run()
                    assertTrue(request.await() is ApiResult.NetworkError)
                    assertEquals(0, oldServer.requestCount)
                    assertEquals(0, newServer.requestCount)
                }
            }
        } }
    }

    @Test
    fun boundCurrentUserSendsCapturedBearerAndDoesNotFollowRedirect() = runTest {
        MockWebServer().use { origin -> MockWebServer().use { destination ->
            origin.start()
            destination.start()
            origin.enqueue(MockResponse().setResponseCode(307).setHeader("Location", destination.url("/capture")))
            val base = origin.url("/").toString().trimEnd('/')
            val interceptor = AuthInterceptor()
            interceptor.beginAuthOperation(base)
            interceptor.setAccessToken("captured-bearer")
            val config = ServerConfig().apply { setUrl(base) }
            val client = FerrexApiClient(OkHttpClient.Builder().addInterceptor(interceptor).build(), config)
            val response = client.currentUser(interceptor.bindAuthRequest(base))
            assertTrue(response is ApiResult.HttpError && response.code == 307)
            assertEquals("Bearer captured-bearer", origin.takeRequest().getHeader("Authorization"))
            assertEquals(0, destination.requestCount)
        } }
    }

    private class QueuedDispatcher : CoroutineDispatcher() {
        val tasks = ArrayDeque<Runnable>()
        override fun dispatch(context: CoroutineContext, block: Runnable) { tasks.addLast(block) }
    }

    private fun client(server: MockWebServer): FerrexApiClient {
        val config = ServerConfig().apply { setUrl(server.url("/").toString()) }
        return FerrexApiClient(OkHttpClient(), config)
    }

    private fun deviceInfo(): DeviceInfo = DeviceInfo(
        deviceId = "018f5f8d-0000-7000-8000-000000000001",
        deviceName = "Test Android",
        appVersion = "test",
    )
}
