package com.ferrex.android.core.companion

import java.io.IOException
import okhttp3.OkHttpClient

/** Ephemeral receiver-only credential. It never enters a journal, operation DTO, URL or diagnostic string. */
internal class TransferSilentStream(val url: String, private val token: String, private val current: () -> Boolean, val playbackDefaults: com.ferrex.android.core.playback.PlaybackDefaults? = null) {
    fun client(base: OkHttpClient): OkHttpClient = base.newBuilder().apply {
        interceptors().clear(); networkInterceptors().clear()
        followRedirects(false); followSslRedirects(false); retryOnConnectionFailure(false)
        authenticator(okhttp3.Authenticator.NONE); cookieJar(okhttp3.CookieJar.NO_COOKIES)
        callTimeout(5, java.util.concurrent.TimeUnit.SECONDS)
        addNetworkInterceptor { chain ->
            if (!current() || chain.request().url.toString() != url) throw IOException("Silent preparation authority changed")
            chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer $token").build())
        }
    }.build()
    override fun toString() = "TransferSilentStream(redacted)"
}
