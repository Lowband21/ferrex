package com.ferrex.android.core.auth.enrollment

import com.ferrex.android.core.auth.tv.*
import kotlinx.coroutines.runBlocking
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test

class EnrollmentTransportTest {
    private fun binding(origin: String, current: () -> Boolean = { true }) = EnrollmentBinding(
        EnrollmentOwner(origin, "server", "user", "session", "server-device", "local-device", "login", "key"),
        object : TvProofSigner { override val publicKeyBase64 = "key"; override fun sign(transcript: ByteArray) = ByteArray(64) }, current)
    @Test fun exactServerDeviceAndChallengeReadbackUsesCapturedBearerWithoutRefreshOrRedirect() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val b = binding(server.url("/").toString())
            val transport = OkHttpEnrollmentTransport { TvPhoneCredentials("captured") { true } }
            server.enqueue(MockResponse().setResponseCode(302).addHeader("Location", server.url("/unexpected")))
            assertEquals(EnrollmentResult.Failed(302), transport.status(b, "challenge"))
            val request = server.takeRequest()
            assertEquals("/api/v1/auth/device/enrollment?device_id=server-device&challenge_id=challenge", request.path)
            assertEquals("Bearer captured", request.getHeader("Authorization")); assertEquals(1, server.requestCount)
        }
    }
    @Test fun uncertainSubmissionDoesNotReplayAndSerializesOnlyExactEnrollmentContract() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val b = binding(server.url("/").toString())
            val transport = OkHttpEnrollmentTransport { TvPhoneCredentials("captured") { true } }
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            val result = transport.enroll(b, EnrollmentRequest("server-device", "challenge", "proof", "signature"))
            assertTrue(result is EnrollmentResult.Failed)
            val request = server.takeRequest(); assertEquals("POST", request.method)
            assertEquals("/api/v1/auth/device/enrollment", request.path)
            assertEquals("""{"device_id":"server-device","challenge_id":"challenge","client_proof":"proof","device_signature":"signature"}""", request.body.readUtf8())
            assertEquals(1, server.requestCount)
        }
    }
    @Test fun immediateRetryAfterCannotReplayEnrollmentPost() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val transport = OkHttpEnrollmentTransport { TvPhoneCredentials("captured") { true } }
            server.enqueue(MockResponse().setResponseCode(503).addHeader("Retry-After", "0"))
            server.enqueue(MockResponse().setResponseCode(503))
            assertTrue(transport.enroll(binding(server.url("/").toString()), EnrollmentRequest("server-device", "challenge", "proof", "signature")) is EnrollmentResult.Failed)
            assertEquals(1, server.requestCount)
        }
    }
    @Test fun staleAuthorityPreventsAnyNetworkRequest() = runBlocking {
        MockWebServer().use { server ->
            server.start(); val transport = OkHttpEnrollmentTransport { TvPhoneCredentials("captured") { false } }
            assertEquals(EnrollmentResult.Failed(stale = true), transport.status(binding(server.url("/").toString())))
            assertEquals(0, server.requestCount)
        }
    }
}
