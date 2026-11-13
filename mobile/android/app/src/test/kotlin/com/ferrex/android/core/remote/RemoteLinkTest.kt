package com.ferrex.android.core.remote

import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.coroutines.flow.first
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.Test
import org.junit.Assert.*

class RemoteLinkTest {
    @Test fun halfOpenSocketExpiresDespiteAcceptedWritesAndReconnects()=runBlocking {
        val server=MockWebServer(); val http=OkHttpClient(); var now=0L
        val link=RemoteLink(http,{now})
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {}))
            link.connect(server.url("/").toString(),"synthetic")
            val opened=withTimeout(5000) { link.events.receive() }
            assertEquals(RemoteLink.Event.Open,opened.event)
            link.opened()
            // Native TCP/WebSocket stays open and accepts sends, but its peer
            // no longer services the application protocol.
            now=29_000_000L
            assertTrue(link.send(ClientFrame.Ping(PingPayload(now.toULong(),0u))))
            link.checkLiveness(); assertFalse(link.terminated)
            now=30_000_000L
            link.checkLiveness(); assertTrue(link.terminated); assertFalse(link.connected)
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) {
                    socket.send(RemoteWire.json.encodeToString<ServerFrame>(ServerFrame.Pong(PongPayload(0u,0u,0u))))
                }
            }))
            link.connect(server.url("/").toString(),"synthetic")
            withTimeout(5000) {
                while(true) {
                    val event=link.events.receive()
                    assertTrue(link.current(event))
                    if(event.event is RemoteLink.Event.Frame) break
                }
            }
            link.opened(); assertTrue(link.connected); assertFalse(link.terminated)
            now=59_000_000L; link.checkLiveness(); assertFalse(link.terminated)
        } finally { link.close(); server.shutdown(); http.dispatcher.executorService.shutdownNow(); http.connectionPool.evictAll() }
    }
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
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.send(okio.ByteString.of(1,2,3)) }
            }))
            link.connect(server.url("/").toString(),"synthetic")
            withTimeout(5000) { link.terminal.first { it } };assertFalse(link.connected)
        } finally { link.close(); server.shutdown(); http.dispatcher.executorService.shutdownNow(); http.connectionPool.evictAll() }
    }    @Test fun legalEightyDeviceFullHistoryRosterKeepsProductionLinkUsable()=runBlocking {
        val server=MockWebServer();val http=OkHttpClient();val link=RemoteLink(http,{0L})
        fun id()=Id(java.util.UUID.randomUUID().toString())
        val key=DeviceKey(id(),id())
        val history=List(64) { Remembered(IntentKey(key,id()),IntentOutcome.Done) }
        val frame=ServerFrame.Roster(RosterPayload(id(),1u,List(80) { Device(DeviceKey(key.account_id,id()),Presence.Online,Caps(true,false),DeviceState("fixture",true,false,1_000_000u,null,history)) }))
        val text=RemoteWire.json.encodeToString<ServerFrame>(frame)
        assertTrue(text.toByteArray().size>65536);assertTrue(text.toByteArray().size<RemoteWire.MAX_MESSAGE_BYTES)
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.send(text) }
            }))
            link.connect(server.url("/").toString(),"synthetic")
            val roster=withTimeout(5000) {
                var event=link.events.receive()
                while(event.event !is RemoteLink.Event.Frame) event=link.events.receive()
                event.event as RemoteLink.Event.Frame
            }
            assertEquals(frame,roster.frame);assertFalse(link.terminated)
        } finally { link.close();server.shutdown();http.dispatcher.executorService.shutdownNow();http.connectionPool.evictAll() }
    }

}
