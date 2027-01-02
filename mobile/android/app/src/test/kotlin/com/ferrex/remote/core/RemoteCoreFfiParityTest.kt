package com.ferrex.remote.core

import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

/**
 * Drives ferrex-remote-core through the Android FFI (generated Kotlin, JNA, the host
 * cdylib) on the recorded fixtures that the Kotlin port of the remote protocol was held
 * to. Each assertion is one the port passes today, so the two give the same outcomes.
 */
class RemoteCoreFfiParityTest {
    private fun fixture(name: String): JsonElement = Json.parseToJsonElement(
        requireNotNull(javaClass.classLoader?.getResourceAsStream("remote/$name.json")).use { it.readBytes() }.decodeToString())
    private fun frames(name: String) = fixture(name).jsonArray
    private fun JsonElement.obj(key: String) = jsonObject.getValue(key)
    private fun JsonElement.text(key: String) = obj(key).jsonPrimitive.content
    private fun JsonElement.u64(key: String) = obj(key).jsonPrimitive.long.toULong()
    private fun JsonElement.flag(key: String) = obj(key).jsonPrimitive.boolean
    private fun bytes(value: JsonElement) = value.toString().encodeToByteArray()
    private fun uuid(n: Long) = java.util.UUID(0, n).toString()
    private fun u(value: ULong) = JsonPrimitive(value.toLong())
    private fun tag(name: String, body: JsonElement? = null): JsonElement =
        if (body == null) JsonPrimitive(name) else buildJsonObject { put(name, body) }
    /** Serde's unit-variant spelling of a generated enum constant. */
    private fun variant(value: Enum<*>) = JsonPrimitive(value.name.lowercase().split('_').joinToString("") { it.replaceFirstChar(Char::uppercase) })

    private fun key(value: JsonElement) = DeviceKey(value.text("account_id"), value.text("client_device_id"))
    private val context = RemoteContext("fixture", uuid(0x64), 1u, 1u)

    @Test fun clientFramesDecodeAndReencodeExactly() {
        for (value in frames("client-v1") + frames("receipts-v1")) {
            val frame = decodeRemoteClient(bytes(value))
            assertEquals(value, Json.parseToJsonElement(encodeRemoteClient(frame).decodeToString()))
        }
        frames("unknown-fields").forEach { decodeRemoteClient(bytes(it)) }
        frames("invalid-variants").forEach { value ->
            assertThrows(RemoteContractException.InvalidFrame::class.java) { decodeRemoteClient(bytes(value)) }
        }
        assertEquals(1.toUShort(), remoteProtocol())
    }

    // Server frames reach an adapter only through the connection handle, after Welcome.
    private fun json(key: DeviceKey) = buildJsonObject { put("account_id", key.accountId); put("client_device_id", key.clientDeviceId) }
    private fun json(item: Item) = buildJsonObject { put("id", item.id); put("kind", variant(item.kind)) }
    private fun json(timeline: PlaybackTimeline) = buildJsonObject {
        put("clock_id", timeline.clockId); put("anchor_us", u(timeline.anchorUs)); put("position_us", u(timeline.positionUs)); put("rate_ppm", timeline.ratePpm)
    }
    private fun json(intent: TrackIntent) = buildJsonObject {
        put("subtitle_mode", intent.subtitleMode.name.lowercase()); put("audio_language", intent.audioLanguage); put("subtitle_language", intent.subtitleLanguage)
    }
    private fun json(channel: ChannelSession) = buildJsonObject { put("channel_id", channel.channelId); put("kind", variant(channel.kind)); put("title", channel.title) }
    private fun json(from: From) = when (from) { From.Start -> tag("Start"); is From.At -> tag("At", buildJsonObject { put("us", u(from.us)) }) }
    private fun json(action: Action) = when (action) {
        Action.Play -> tag("Play"); Action.Pause -> tag("Pause")
        is Action.Seek -> tag("Seek", buildJsonObject { put("item", action.item); put("us", u(action.us)) })
        is Action.Next -> tag("Next", buildJsonObject { put("from_item", action.fromItem) })
    }
    private fun json(reason: FailedReason): JsonElement = when (reason) {
        is FailedReason.LoadFailed -> tag("LoadFailed", buildJsonObject { put("detail", reason.detail) })
        else -> tag(reason::class.simpleName!!)
    }
    private fun json(status: Status) = when (status) {
        Status.Accepted -> tag("Accepted"); Status.Done -> tag("Done")
        is Status.Confirm -> tag("Confirm", buildJsonObject { put("replacing", status.replacing) })
        is Status.Failed -> tag("Failed", buildJsonObject { put("reason", json(status.reason)) })
    }
    private fun json(body: CommandBody): JsonElement = tag(body::class.simpleName!!, buildJsonObject {
        when (body) {
            is CommandBody.Load -> {
                body.trackIntent?.let { put("track_intent", json(it)) }
                put("session", body.session); put("owner_rev", u(body.ownerRev)); put("item", json(body.item)); put("from", json(body.from))
                put("start", variant(body.start)); put("queue", JsonArray(body.queue.map(::json))); put("role", variant(body.role))
                put("leader", body.leader?.let(::json) ?: JsonNull); put("timeline", body.timeline?.let(::json) ?: JsonNull)
            }
            is CommandBody.Control -> { put("session", body.session); put("action", json(body.action)) }
            is CommandBody.Volume -> put("ppm", body.ppm.toLong())
            is CommandBody.QueueNext -> { put("session", body.session); put("item", json(body.item)) }
            is CommandBody.Release -> { put("session", body.session); put("below_rev", u(body.belowRev)) }
            is CommandBody.Adopt -> { put("session", body.session); put("owner_rev", u(body.ownerRev)); put("item", json(body.item)) }
            is CommandBody.Follow -> { put("session", body.session); put("item", json(body.item)); put("timeline", json(body.timeline)) }
            is CommandBody.Discard -> { put("session", body.session); put("item", json(body.item)) }
            is CommandBody.ExitChannel -> { put("session", body.session); put("channel", json(body.channel)) }
            is CommandBody.LoadChannel -> {
                body.trackIntent?.let { put("track_intent", json(it)) }
                put("session", body.session); put("owner_rev", u(body.ownerRev)); put("channel", json(body.channel)); put("start", variant(body.start))
            }
        }
    })
    // Device state crosses back through the Rust encoder, which is itself checked above.
    private fun json(state: DeviceState) = Json.parseToJsonElement(encodeRemoteClient(ClientFrame.State(state)).decodeToString()).obj("State")
    private fun json(device: Device) = buildJsonObject {
        put("key", json(device.key)); put("presence", variant(device.presence))
        put("caps", buildJsonObject { put("video", device.caps.video); put("audio", device.caps.audio) })
        put("state", json(device.state)); device.displayName?.let { put("display_name", it) }; put("platform", device.platform)
        device.lastSeenUnixMs?.let { put("last_seen_unix_ms", u(it)) }
    }

    @Test fun serverFramesDecodeThroughTheConnectionHandleExactly() {
        val server = frames("server-v1")
        val welcome = server.first()
        val you = key(welcome.obj("Welcome").obj("you"))
        val connection = RemoteContext("fixture", you.accountId, 1u, 1u)
        for (value in server) {
            val client = RemoteClientHandle(connection, you)
            val greeted = client.receive(connection, bytes(welcome)) as RemoteUpdate.Welcome
            assertEquals(welcome, tag("Welcome", buildJsonObject {
                put("you", json(greeted.you)); put("boot_id", greeted.bootId); put("server_us", u(greeted.serverUs))
            }))
            if (value === welcome) continue
            val decoded = when (val update = requireNotNull(client.receive(connection, bytes(value)))) {
                is RemoteUpdate.RosterChanged -> {
                    val devices = mutableListOf<Device>()
                    do {
                        val page = requireNotNull(client.page(connection, update.bootId, update.revision, devices.size.toULong()))
                        devices += page.devices
                    } while (page.hasMore)
                    assertEquals(update.total, devices.size.toULong())
                    tag("Roster", buildJsonObject {
                        put("boot_id", update.bootId); put("rev", u(update.revision)); put("devices", JsonArray(devices.map(::json)))
                    })
                }
                is RemoteUpdate.Command -> tag("Command", buildJsonObject {
                    put("id", update.command.id); put("intent", update.command.intent?.let { intent ->
                        buildJsonObject { put("controller", json(intent.controller)); put("id", intent.id) }
                    } ?: JsonNull); put("body", json(update.command.body))
                })
                is RemoteUpdate.IntentStatus -> tag("IntentStatus", buildJsonObject { put("id", update.id); put("status", json(update.status)) })
                is RemoteUpdate.Pong -> tag("Pong", buildJsonObject { put("c0", u(update.c0)); put("s1", u(update.s1)); put("s2", u(update.s2)) })
                is RemoteUpdate.Error -> tag("Error", buildJsonObject { put("code", variant(update.code)) })
                is RemoteUpdate.Party -> error("unsolicited party update in v1")
                is RemoteUpdate.Welcome -> error("second Welcome")
            }
            assertEquals(value, decoded)
        }
    }

    @Test fun playSessionAndChannelPhaseIdentitiesMatchTheSharedVectors() {
        for (trace in frames("play-session-v1")) {
            assertEquals(trace.text("session"), remotePlaySession(IntentKey(key(trace.obj("controller")), trace.text("intent"))))
        }
        val intent = IntentKey(DeviceKey(uuid(0x64), uuid(1)), uuid(0x320))
        mapOf(
            "exit-channel" to "c83edd16-4e4b-5cb2-9cb8-815dcfe0f0de",
            "load-channel" to "43dad744-7e7a-5953-b475-0a437e84e596",
            "cancel-channel" to "dc769a77-534a-53de-a1d4-9824d8d2767d",
            "restore-channel" to "3b2315ed-1aeb-5565-ae72-4cc7f3aadf7b",
        ).forEach { (phase, id) -> assertEquals(phase, id, remoteCommandId(uuid(0x3e7), intent, phase)) }
    }

    private fun timeline(value: JsonElement) = PlaybackTimeline(value.text("clock_id"), value.u64("anchor_us"), value.u64("position_us"), value.obj("rate_ppm").jsonPrimitive.int)
    private fun lead(value: JsonElement) = Lead(value.u64("start_us"), value.u64("seek_us"), value.u64("settle_us"), value.u64("rate_gain_ppm"),
        value.flag("start_measured"), value.flag("seek_measured"), value.flag("rate_measured"))
    private fun json(act: Act): JsonElement = when (act) {
        Act.Mute -> JsonPrimitive("Mute"); Act.Unmute -> JsonPrimitive("Unmute"); Act.Play -> JsonPrimitive("Play"); Act.Pause -> JsonPrimitive("Pause")
        is Act.Seek -> buildJsonObject { put("Seek", u(act.positionUs)) }
        is Act.Rate -> buildJsonObject { put("Rate", act.ppm) }
        is Act.Pace -> buildJsonObject { put("Pace", act.ppm) }
        is Act.Done -> buildJsonObject { put("Done", act.proven) }
    }

    @Test fun followerAcquisitionReplaysTheRecordedCorpus() {
        val scenarios = fixture("acquisition-v1").obj("scenarios").jsonObject
        assertTrue(scenarios.isNotEmpty())
        for ((name, scenario) in scenarios) {
            val follow = FollowContext(context, uuid(1), 1u, uuid(2), uuid(3))
            val handle = FollowHandle(follow, timeline(scenario.obj("leader")), 0u, lead(scenario.obj("lead")))
            var learned: Lead? = null
            for (step in scenario.obj("steps").jsonArray) {
                val now = step.u64("now_us")
                step.jsonObject["retarget"]?.let { assertTrue("$name retarget at ${now}us", handle.retarget(follow, timeline(it), now)) }
                val sample = step.obj("sample").let {
                    Sample(it.u64("requested_us"), it.u64("server_us"), it.u64("position_us"),
                        Rendering.valueOf(it.text("rendering").uppercase()), it.obj("rate_ppm").jsonPrimitive.int, it.u64("uncertainty_us"))
                }
                val out = requireNotNull(handle.step(follow, now, sample))
                assertEquals("$name at ${now}us", step.obj("acts"), JsonArray(out.actions.map(::json)))
                learned = out.lead
            }
            assertEquals("$name final lead", lead(scenario.obj("final_lead")), learned)
        }
    }

    // The trace RemoteClockTraceTest holds the Kotlin clock to; a new boot is a new handle.
    @Test fun clockMappingMatchesTheRecordedTrace() {
        val boot = uuid(999)
        var clock = RemoteClockHandle(context, boot)
        assertTrue(clock.observe(context, boot, 100u, 1_100u, 1_100u, 300u))
        assertEquals(RemoteClockEstimate(1_900u, 100u), clock.estimate(context, 1_000u))
        clock.observe(context, boot, 1_000u, 1_900u, 1_900u, 1_100u)
        clock = RemoteClockHandle(context, uuid(998))
        assertNull(clock.estimate(context, 10u))
        assertFalse(clock.observe(context, uuid(998), 10u, 30u, 20u, 40u))
        assertNull(clock.estimate(context, 10u))
        clock = RemoteClockHandle(context, boot)
        repeat(40) { n ->
            val t = n * 1_000_000L; val offset = 1_000 + n * 100L
            clock.observe(context, boot, t.toULong(), (t + offset).toULong(), (t + offset).toULong(), (t + 100).toULong())
        }
        val estimate = requireNotNull(clock.estimate(context, 50_000_000u))
        assertTrue(estimate.serverUs > 50_004_000u)
        assertEquals(50uL, estimate.uncertaintyUs)
        // A ping that took 90 of its 100 ms on the way there.
        clock.observe(context, boot, 50_000_000u, 50_095_000u, 50_095_000u, 50_100_000u)
        assertEquals(50uL, clock.estimate(context, 50_000_000u)?.uncertaintyUs)
        // Saturates instead of overflowing.
        val extreme = RemoteClockHandle(context, boot)
        extreme.observe(context, boot, 0u, Long.MAX_VALUE.toULong(), Long.MAX_VALUE.toULong(), 0u)
        assertTrue(requireNotNull(extreme.estimate(context, Long.MAX_VALUE.toULong())).serverUs >= Long.MAX_VALUE.toULong())
    }
}
