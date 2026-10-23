package com.ferrex.android.core.remote

import kotlinx.serialization.json.*
import org.junit.Assert.assertEquals
import org.junit.Test

/** Replays the Rust simulator's recorded acquisitions through the Kotlin port. */
class AcquisitionParityTest {
    private fun JsonElement.long(key: String) = jsonObject.getValue(key).jsonPrimitive.long
    private fun JsonElement.bool(key: String) = jsonObject.getValue(key).jsonPrimitive.boolean

    private fun timeline(json: JsonElement) = LeaderTimeline(Id(json.jsonObject.getValue("clock_id").jsonPrimitive.content),
        json.long("anchor_us"), json.long("position_us"), json.long("rate_ppm").toInt())

    private fun lead(json: JsonElement) = Lead(json.long("start_us"), json.long("seek_us"), json.long("rate_lag_us"),
        json.long("rate_gain_ppm"), json.bool("start_measured"), json.bool("seek_measured"), json.bool("rate_measured"))

    private fun encode(act: FollowAct): JsonElement = when (act) {
        FollowAct.Mute -> JsonPrimitive("Mute")
        FollowAct.Unmute -> JsonPrimitive("Unmute")
        FollowAct.Play -> JsonPrimitive("Play")
        FollowAct.Pause -> JsonPrimitive("Pause")
        is FollowAct.Seek -> buildJsonObject { put("Seek", act.positionUs) }
        is FollowAct.Rate -> buildJsonObject { put("Rate", act.ppm) }
        is FollowAct.Done -> buildJsonObject { put("Done", act.proven) }
    }

    @Test
    fun kotlinAcquisitionMatchesTheRustController() {
        val bytes = requireNotNull(javaClass.classLoader?.getResourceAsStream("remote/acquisition-v1.json")).use { it.readBytes() }
        val fixture = Json.parseToJsonElement(bytes.decodeToString()).jsonObject
        val scenarios = fixture.getValue("scenarios").jsonObject
        check(scenarios.isNotEmpty())
        for ((name, scenario) in scenarios) {
            val learned = lead(scenario.jsonObject.getValue("lead"))
            val acquisition = Acquisition(timeline(scenario.jsonObject.getValue("leader")), 0)
            for (step in scenario.jsonObject.getValue("steps").jsonArray) {
                val now = step.long("now_us")
                step.jsonObject["retarget"]?.let { acquisition.retarget(timeline(it), now) }
                val sample = step.jsonObject.getValue("sample").let {
                    FollowSample(it.long("requested_us"), it.long("server_us"), it.long("position_us"),
                        Rendering.valueOf(it.jsonObject.getValue("rendering").jsonPrimitive.content),
                        it.long("rate_ppm").toInt(), it.long("uncertainty_us"))
                }
                val acts = JsonArray(acquisition.step(now, sample, learned).map(::encode))
                assertEquals("$name at ${now}us", step.jsonObject.getValue("acts"), acts)
            }
            assertEquals("$name final lead", lead(scenario.jsonObject.getValue("final_lead")), learned)
        }
    }
}
