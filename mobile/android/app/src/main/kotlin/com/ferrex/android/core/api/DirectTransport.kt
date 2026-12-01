package com.ferrex.android.core.api

import java.io.IOException
import java.net.Proxy
import java.net.ProxySelector
import java.net.SocketAddress
import java.net.URI
import okhttp3.OkHttpClient

/** The secret local route must never reach a configured system HTTP proxy. */
private class FerrexProxySelector : ProxySelector() {
    private val system = getDefault()
    override fun select(uri: URI): List<Proxy> = if (uri.host == "127.0.0.1") listOf(Proxy.NO_PROXY)
        else system?.select(uri) ?: listOf(Proxy.NO_PROXY)
    override fun connectFailed(uri: URI, address: SocketAddress, error: IOException) {
        if (uri.host != "127.0.0.1") system?.connectFailed(uri, address, error)
    }
}

fun OkHttpClient.Builder.ferrexTransport(): OkHttpClient.Builder = proxySelector(FerrexProxySelector())

/** Network errors can include a request URL, including its local capability. */
fun safeNetworkMessage(error: Throwable, fallback: String = "Network unavailable"): String {
    val message = error.localizedMessage ?: return fallback
    return if (message.contains("/__ferrex_connect/")) fallback else message
}

/** Freeze a direct route and check the owner's authority again at network dispatch. */
fun OkHttpClient.fenceDirectRequests(identity: String, current: () -> Boolean): OkHttpClient {
    if (!ServerConfig.isDirect(identity)) return this
    val route = runCatching { ServerConfig.transportUrl(identity) }.getOrNull()
    return newBuilder().followRedirects(false).followSslRedirects(false).addNetworkInterceptor { chain ->
        if (route == null || !current() || !chain.request().url.toString().startsWith("$route/"))
            throw RequestFenced("The direct request belongs to an ended session")
        chain.proceed(chain.request())
    }.build()
}
