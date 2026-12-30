package com.ferrex.android.core

import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import javax.net.ServerSocketFactory
import okhttp3.mockwebserver.MockWebServer

/**
 * MockWebServer writes headers and body separately. On a pooled connection
 * the server can wait for an ACK between them on every small response.
 * Keep the real socket, connection reuse and any delay set on the response.
 */
internal fun noDelayServer() = MockWebServer().apply {
    serverSocketFactory = object : ServerSocketFactory() {
        override fun createServerSocket(): ServerSocket = object : ServerSocket() {
            override fun accept(): Socket = super.accept().apply { tcpNoDelay = true }
        }

        override fun createServerSocket(port: Int) = createServerSocket(port, 50)
        override fun createServerSocket(port: Int, backlog: Int) = createServerSocket(port, backlog, null)
        override fun createServerSocket(port: Int, backlog: Int, address: InetAddress?) =
            createServerSocket().apply { bind(InetSocketAddress(address, port), backlog) }
    }
}
