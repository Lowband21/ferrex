package com.ferrex.connectivity

import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URL
import java.util.Base64
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Test

/** Loads the actual host library through the same generated JNA API as Android. */
class NativeConnectionTest {
    @Test fun localCapabilityDiesWithItsForeignOwner() = runBlocking {
        val json = """{"version":1,"server_id":"11111111-2222-4333-8444-555555555555","endpoint_key":"${"11".repeat(32)}","addresses":["127.0.0.1:9"]}"""
        val link = "ferrex://connect/v1/" + Base64.getUrlEncoder().withoutPadding().encodeToString(json.toByteArray())
        val profile = connectionProfile(link)
        assertTrue(profile.direct)
        assertEquals(profile.identity, connectionIdentity(link))
        assertEquals(profile.identity, connectionIdentity(profile.identity))
        val first = DirectConnection(link)
        val route = first.baseUrl()
        assertTrue(route.startsWith("http://127.0.0.1:"))
        // A burst of platform callbacks must preserve the URL already held
        // by the player, including when called off the Rust runtime.
        repeat(6) { first.networkChanged() }
        assertEquals(route, first.baseUrl())
        assertFalse(profile.savedEndpoint.contains("__ferrex_connect"))
        // The unauthenticated loopback root is refused before any peer dial.
        val root = URL(route).let { URL(it.protocol, it.host, it.port, "/") }
        val http = root.openConnection(Proxy.NO_PROXY) as HttpURLConnection
        http.connectTimeout = 2_000
        http.readTimeout = 2_000
        assertEquals(502, http.responseCode)
        http.disconnect()
        val watcher = async(start = CoroutineStart.UNDISPATCHED) {
            first.pathChanged(DirectPathState(0uL, false, false))
        }
        assertFalse(watcher.isCompleted)
        first.stop()
        val closed = withTimeout(2_000L) { watcher.await() }
        assertTrue(closed.closed)
        assertFalse(closed.available)
        assertEquals(0uL, closed.generation)
        first.networkChanged() // A late callback cannot revive the retired route.
        assertEquals(DirectConnectionStatus.CLOSED, first.status())
        first.shutdown()
        first.shutdown()
        val old = root.openConnection(Proxy.NO_PROXY) as HttpURLConnection
        old.connectTimeout = 2_000
        old.readTimeout = 2_000
        assertTrue(runCatching { old.responseCode }.isFailure)
        old.disconnect()
        val second = DirectConnection(link)
        assertNotEquals(route, second.baseUrl())
        second.shutdown()
        first.destroy()
        second.destroy()
    }
}
