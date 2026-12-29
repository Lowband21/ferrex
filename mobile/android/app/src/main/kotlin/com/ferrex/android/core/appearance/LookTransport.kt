package com.ferrex.android.core.appearance

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.AuthRequestBinding
import com.ferrex.android.core.api.AuthRequestEpoch
import com.ferrex.android.core.api.NoReachabilityEvidence
import com.ferrex.android.core.diagnostics.sha256Hex
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.suspendCancellableCoroutine
import okhttp3.Authenticator
import okhttp3.Call
import okhttp3.Callback
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

/** Somebody who is signed in. */
internal data class LookSession(
    val server: String,
    val user: String,
    /** A new one for each sign-in. */
    val key: String,
    /** The server has confirmed the session, so it can be asked. */
    val confirmed: Boolean,
) {
    /** One name for this account of this server, which is also the name of its folder. */
    val account: String = "${ServerCacheScope.canonicalizeServerUrl(server)}\n$user".sha256Hex()
}

internal sealed interface LookReply {
    class Found(val body: ByteArray) : LookReply
    data object Missing : LookReply
    data object Failed : LookReply
}

internal fun interface LookTransport {
    /** What the server of [session] has at [path]. Never the answer to somebody who is not signed in any more. */
    suspend fun get(session: LookSession, path: String): LookReply
}

/** Asks on the side: neither a failure nor a refusal here says anything about the connection or the session. */
internal class OkHttpLookTransport(
    http: OkHttpClient,
    private val interceptor: AuthInterceptor,
    private val signedIn: () -> LookSession?,
) : LookTransport {
    // Over a slow connection a picture takes its time. When nothing arrives at all, the limit for reading ends it sooner.
    private val client = http.newBuilder().followRedirects(false).followSslRedirects(false)
        .authenticator(Authenticator.NONE).callTimeout(2, TimeUnit.MINUTES).build()

    override suspend fun get(session: LookSession, path: String): LookReply {
        val binding = runCatching { interceptor.bindAuthRequest(session.server) }.getOrNull() ?: return LookReply.Failed
        val bearer = binding.bearer ?: return LookReply.Failed
        fun current() = signedIn()?.key == session.key && interceptor.isCurrent(binding)
        if (!current()) return LookReply.Failed
        val request = Request.Builder().url(binding.baseUrl.trimEnd('/') + path)
            .header("Authorization", "Bearer $bearer")
            .tag(AuthRequestBinding::class.java, binding)
            .tag(AuthRequestEpoch::class.java, AuthRequestEpoch(binding.epoch))
        NoReachabilityEvidence.tag(request)
        val reply = reply(client.newCall(request.build()))
        return if (current()) reply else LookReply.Failed
    }

    private suspend fun reply(call: Call): LookReply = suspendCancellableCoroutine { waiting ->
        waiting.invokeOnCancellation { call.cancel() }
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) = waiting.resume(LookReply.Failed)
            override fun onResponse(call: Call, response: Response) = waiting.resume(
                try { response.use(::read) } catch (_: IOException) { LookReply.Failed })
        })
    }

    private fun read(response: Response): LookReply {
        if (response.code == 404) return LookReply.Missing
        val body = response.body?.source() ?: return LookReply.Failed
        if (!response.isSuccessful || body.request(MOST_BYTES + 1)) return LookReply.Failed
        return LookReply.Found(body.readByteArray())
    }

    private companion object {
        /** More than a picture has without any compression. */
        const val MOST_BYTES = 8L * 1024 * 1024
    }
}
