package com.ferrex.android.core.auth.enrollment

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ferrexTransport

import com.ferrex.android.core.auth.tv.TvPhoneCredentials
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.Authenticator
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.util.concurrent.TimeUnit

/** Captured bearer only; never refreshes, redirects, logs bodies or replays requests. */
internal class OkHttpEnrollmentTransport(private val capture: (EnrollmentBinding) -> TvPhoneCredentials?) : EnrollmentTransport {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val client = OkHttpClient.Builder().ferrexTransport().followRedirects(false).followSslRedirects(false)
        .retryOnConnectionFailure(false).authenticator(Authenticator.NONE).callTimeout(20, TimeUnit.SECONDS).build()
    override suspend fun status(binding: EnrollmentBinding, challengeId: String?) = request<EnrollmentStatus>(binding, "", challengeId = challengeId)
    override suspend fun challenge(binding: EnrollmentBinding, purpose: String) = request<EnrollmentChallenge>(binding, "/challenge",
        json.encodeToString(EnrollmentChallengeRequest(binding.owner.deviceId, purpose)))
    override suspend fun enroll(binding: EnrollmentBinding, request: EnrollmentRequest) = request<EnrollmentStatus>(binding, "", json.encodeToString(request))
    private suspend inline fun <reified T> request(binding: EnrollmentBinding, suffix: String, body: String? = null, challengeId: String? = null): EnrollmentResult<T> {
        val credentials = capture(binding) ?: return EnrollmentResult.Failed(stale = true)
        val current = { binding.current() && credentials.stillCurrent() }
        if (!current()) return EnrollmentResult.Failed(stale = true)
        return withContext(Dispatchers.IO) {
            try {
                val origin = ServerConfig.transportUrl(binding.owner.origin).toHttpUrl()
                require(origin.username.isEmpty() && origin.password.isEmpty() && origin.query == null && origin.fragment == null)
                val path = origin.encodedPath.trimEnd('/') + "/api/v1/auth/device/enrollment"
                val url = origin.newBuilder().encodedPath(path + suffix).apply {
                    if (body == null) {
                        addQueryParameter("device_id", binding.owner.deviceId)
                        challengeId?.let { addQueryParameter("challenge_id", it) }
                    }
                }.build()
                val request = Request.Builder().url(url).header("Authorization", "Bearer ${credentials.bearer}")
                    .header("Accept", "application/json").apply {
                        if (body == null) get() else post(body.toRequestBody("application/json".toMediaType()))
                    }.build()
                val sent = java.util.concurrent.atomic.AtomicBoolean(false)
                val scoped = client.newBuilder().addNetworkInterceptor { chain ->
                    if (!sent.compareAndSet(false, true) || !current() || chain.request().url != url) throw IOException("Enrollment authority changed")
                    chain.proceed(chain.request())
                }.build()
                if (!current()) return@withContext EnrollmentResult.Failed(stale = true)
                scoped.newCall(request).execute().use { response ->
                    if (!current()) return@use EnrollmentResult.Failed(stale = true)
                    if (!response.isSuccessful) return@use EnrollmentResult.Failed(response.code)
                    val bytes = response.body?.byteStream()?.use { stream ->
                        val out = ByteArrayOutputStream(); val chunk = ByteArray(4096)
                        while (true) { val count = stream.read(chunk); if (count < 0) break; require(out.size() + count <= 65536); out.write(chunk, 0, count) }
                        out.toByteArray()
                    } ?: error("Empty enrollment response")
                    val envelope = json.parseToJsonElement(bytes.toString(Charsets.UTF_8)).jsonObject
                    require(envelope["status"]?.jsonPrimitive?.content == "success")
                    val value = json.decodeFromJsonElement(kotlinx.serialization.serializer<T>(), checkNotNull(envelope["data"]))
                    if (current()) EnrollmentResult.Ok(value) else EnrollmentResult.Failed(stale = true)
                }
            } catch (_: Exception) { EnrollmentResult.Failed(stale = !current()) }
        }
    }
}
