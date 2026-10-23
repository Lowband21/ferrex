package com.ferrex.remote.fixture

import com.ferrex.android.core.remote.*
import java.io.File
import kotlinx.serialization.json.*

/** Tests the production wire serializers; there is no test-only shadow schema. */
fun main(args: Array<String>) {
    val dir = File(args.single())
    val json = RemoteWire.json
    fun frames(name: String) = json.parseToJsonElement(File(dir, "$name.json").readText()).jsonArray
    (frames("client-v1") + frames("receipts-v1")).forEach { value ->
        val frame = json.decodeFromJsonElement<ClientFrame>(value)
        check(json.encodeToJsonElement(frame) == value)
    }
    frames("server-v1").forEach { value ->
        val frame = json.decodeFromJsonElement<ServerFrame>(value)
        check(json.encodeToJsonElement(frame) == value)
    }
    frames("unknown-fields").forEach { json.decodeFromJsonElement<ClientFrame>(it) }
    frames("invalid-variants").forEach { check(runCatching { json.decodeFromJsonElement<ClientFrame>(it) }.isFailure) }
    frames("play-session-v1").forEach { value ->
        val trace=value.jsonObject
        val controller=json.decodeFromJsonElement<DeviceKey>(trace.getValue("controller"))
        val intent=Id(trace.getValue("intent").jsonPrimitive.content)
        check(assignedPlaySession(controller,intent).value==trace.getValue("session").jsonPrimitive.content)
    }
    println("Production Kotlin wire: ${frames("client-v1").size + frames("receipts-v1").size} client, ${frames("server-v1").size} server frames round-tripped; additive and invalid variants passed")
}
