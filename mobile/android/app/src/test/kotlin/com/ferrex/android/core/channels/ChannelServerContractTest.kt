package com.ferrex.android.core.channels

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

class ChannelServerContractTest {
    private fun fixture(name: String) = requireNotNull(javaClass.classLoader!!.getResourceAsStream("channels/$name")).bufferedReader().use { it.readText() }
    @Test fun finiteAndPersonalResponsesDecodeTheExactServerFixtures() {
        val finite = channelJson.decodeFromJsonElement<ChannelCommandResponse>(channelJson.parseToJsonElement(fixture("finite-current.json")).jsonObject.getValue("data"))
        assertTrue(finite.session is ChannelSessionDocument.Finite)
        assertTrue(finite.directive is ChannelDirective.Finite)
        val personal = channelJson.decodeFromJsonElement<ChannelCommandResponse>(channelJson.parseToJsonElement(fixture("personal-needs-attention.json")).jsonObject.getValue("data"))
        val session = (personal.session as ChannelSessionDocument.Personal).session
        assertEquals(PersonalSessionStatus.NeedsAttention, session.status)
        assertEquals(3, session.current_turn!!.items.size)
        assertTrue(session.current_turn!!.items.any { it.notice != null })
        assertTrue(session.current_turn!!.items.any { it.notice == null })
        assertNull(personal.directive)
    }
    @Test fun exactServerErrorsRetainCodeMessageStatusAndDeliveryOverHttp() = runBlocking {
        val server = MockWebServer(); server.start()
        try {
            val transport = OkHttpChannelTransport({ ChannelCredentials("fixture") { true } })
            val binding = channelBinding(server.url("/").toString())
            val fixtures = channelJson.parseToJsonElement(fixture("command-errors.json")).jsonArray
            for (envelope in fixtures) {
                val error = envelope.jsonObject.getValue("error").jsonObject
                val status = error.getValue("status").jsonPrimitive.int
                server.enqueue(MockResponse().setResponseCode(status).setHeader("X-Ferrex-Boot", "fixture").setBody(envelope.toString()))
                val actual = (transport.mutate(binding, personalSkip()) as ChannelResult.Failure).error
                assertEquals(error.getValue("code").jsonPrimitive.content, actual.code)
                assertEquals(error.getValue("message").jsonPrimitive.content, actual.message)
                assertEquals(status, actual.httpStatus)
                assertEquals(if (error.getValue("delivery").jsonPrimitive.content == "rejected") ChannelDelivery.Rejected else ChannelDelivery.Uncertain, actual.delivery)
            }
        } finally { server.shutdown() }
    }
}
