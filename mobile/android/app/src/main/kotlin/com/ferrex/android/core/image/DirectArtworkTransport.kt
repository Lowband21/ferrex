package com.ferrex.android.core.image

import com.ferrex.android.core.api.RequestFenced
import com.ferrex.android.core.api.ServerConfig
import okhttp3.Interceptor
import okhttp3.OkHttpClient

private const val ARTWORK_HOST = "ferrex-direct.invalid"

/** Public cache key only. This reserved hostname is never sent to a resolver. */
internal fun artworkBase(server: String): String = if (ServerConfig.isDirect(server)) {
    "http://$ARTWORK_HOST/" + ServerConfig.identity(server).removePrefix("ferrex://server/")
} else server.trim().trimEnd('/')

/** Capture one bridge, so even queued image work cannot follow a later login. */
internal fun directArtworkClient(http: OkHttpClient, identity: String, route: String,
    current: () -> Boolean): OkHttpClient {
    val prefix = "/" + ServerConfig.identity(identity).removePrefix("ferrex://server/")
    val rewrite = Interceptor { chain ->
        val original = chain.request()
        if (original.url.host != ARTWORK_HOST) return@Interceptor chain.proceed(original)
        if (!current() || !original.url.encodedPath.startsWith("$prefix/api/v1/images/")) {
            throw RequestFenced("Artwork belongs to another connection")
        }
        val suffix = original.url.encodedPath.removePrefix(prefix) +
            (original.url.encodedQuery?.let { "?$it" } ?: "")
        val response = chain.proceed(original.newBuilder().url(route + suffix).build())
        // Coil sees the stable public request, including on errors/cache writes.
        response.newBuilder().request(original).build()
    }
    return http.newBuilder().followRedirects(false).followSslRedirects(false).apply { interceptors().add(0, rewrite) }.build()
}
