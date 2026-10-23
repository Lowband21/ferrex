package com.ferrex.android.core.remote

import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.coroutines.flow.first
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.Test
import org.junit.Assert.*

class RemoteLinkTest {
    @Test fun saturatedDataQueueStillTerminatesAndNewSocketRecovers()=runBlocking {
        val server=MockWebServer(); val http=OkHttpClient()
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) {
                    repeat(100) { socket.send(RemoteWire.json.encodeToString<ServerFrame>(ServerFrame.Pong(PongPayload(0u,0u,0u)))) }
                }
            }))
            val link=RemoteLink(http,{0L})
            link.connect(server.url("/").toString(),"synthetic")
            withTimeout(5000) { link.terminal.first { it } }
            assertFalse(link.connected)
            var frames=0
            while(true) { val event=link.events.tryReceive().getOrNull() ?: break; if(event.event is RemoteLink.Event.Frame) frames++ }
            assertTrue("actual decoded data filled the queue",frames>=63)
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {}))
            link.connect(server.url("/").toString(),"synthetic")
            val event=withTimeout(5000) { link.events.receive() }
            assertTrue(link.current(event)); assertEquals(RemoteLink.Event.Open,event.event)
            link.opened(); assertTrue(link.connected); assertFalse(link.terminated)
            link.close()
        } finally { server.shutdown(); http.dispatcher.executorService.shutdownNow(); http.connectionPool.evictAll() }
    }
    @Test fun remoteClosingAndInvalidFramesExposeTerminalWithoutLostDelivery()=runBlocking {
        val server=MockWebServer(); val http=OkHttpClient(); val link=RemoteLink(http,{0L})
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.close(1000,"normal") }
            }))
            link.connect(server.url("/").toString(),"synthetic")
            withTimeout(5000) { link.terminal.first { it } };assertFalse(link.connected)
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.send("{}") }
            }))
            link.connect(server.url("/").toString(),"synthetic")
            withTimeout(5000) { link.terminal.first { it } };assertFalse(link.connected)
        } finally { link.close(); server.shutdown(); http.dispatcher.executorService.shutdownNow(); http.connectionPool.evictAll() }
    }
}
