package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.api.ConnectionRequestEpoch
import com.ferrex.android.core.connection.shared
import com.ferrex.presentation.core.ConnectionFailure
import com.ferrex.presentation.core.ConnectionResult
import com.ferrex.presentation.core.LeaseReply
import com.ferrex.presentation.core.Now
import java.io.IOException
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import okhttp3.CacheControl
import okhttp3.OkHttpClient
import okhttp3.Request

@Serializable
internal data class ContentAccessLeaseWire(
    val version: Int,
    @SerialName("request_nonce") val requestNonce: String,
    @SerialName("server_now") val serverNow: String,
)

@Serializable
private data class VerificationEnvelope(val status: String, val data: ContentAccessSnapshot? = null,
                                        val lease: ContentAccessLeaseWire? = null)

/** A verification's result for the lifecycle, and the typed snapshot it carried. */
internal class ContentAccessAnswer(val result: ConnectionResult, val snapshot: ContentAccessSnapshot? = null)

private val json = Json { ignoreUnknownKeys = true }

/**
 * `VerifyAccess` (D6): read `/api/v1/users/me/content-access` with `x-ferrex-content-lease: 2` and the
 * lifecycle's nonce, and decode it. The lifecycle validates the lease; this only reads it.
 */
internal fun verifyContentAccess(client: OkHttpClient, server: String, bearer: String, nonce: String,
                                 clock: () -> Now, expectedServerId: String? = null): ContentAccessAnswer {
    val request = Request.Builder().url("${server.trimEnd('/')}/api/v1/users/me/content-access")
        .header("Authorization", "Bearer $bearer")
        .header("X-Ferrex-Content-Lease", "2")
        .header("X-Ferrex-Verification-Nonce", nonce)
        .cacheControl(CacheControl.Builder().noCache().noStore().build()).get()
        .tag(ConnectionRequestEpoch::class.java, ConnectionRequestEpoch(0, lifecycle = true)).build()
    fun failed(failure: ConnectionFailure) = ContentAccessAnswer(ConnectionResult.Failed(failure))
    return try {
        val started = clock().monoUs
        client.newCall(request).execute().use { response ->
            if (com.ferrex.android.core.api.ServerConfig.transportFailure(server, response))
                return failed(ConnectionFailure.Network)
            if (!response.isSuccessful) return failed(ConnectionFailure.Http(response.code.toUShort()))
            if (response.cacheResponse != null) return failed(ConnectionFailure.Invalid)
            val element = json.parseToJsonElement(response.body?.string().orEmpty())
            val envelope = json.decodeFromJsonElement<VerificationEnvelope>(element)
            val snapshot = envelope.data?.takeIf { envelope.status == "success" } ?: return failed(ConnectionFailure.Invalid)
            if (expectedServerId != null && snapshot.serverId != expectedServerId) return failed(ConnectionFailure.Invalid)
            val lease = envelope.lease
            val reply = when {
                !element.jsonObject.containsKey("lease") -> LeaseReply.Absent
                lease == null -> LeaseReply.Null
                else -> LeaseReply.Lease(lease.version.toLong(), lease.requestNonce, lease.serverNow)
            }
            ContentAccessAnswer(ConnectionResult.Verified(snapshot.shared(), reply, started),
                snapshot.copy(storySupported = response.header("X-Ferrex-Story") != "off",
                    storyTools = response.header("X-Ferrex-Story-Tools") == "1"))
        }
    } catch (_: IOException) {
        failed(ConnectionFailure.Network)
    } catch (_: Exception) {
        // An unreadable body (serialization or argument errors).
        failed(ConnectionFailure.Invalid)
    }
}
