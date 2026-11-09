package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.presentation.core.Activation
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.BlockReason
import com.ferrex.presentation.core.CopyText
import com.ferrex.presentation.core.EffectResult
import com.ferrex.presentation.core.EpisodeRow
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.presentation.core.LaunchDecision
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.PlayIntentEffect
import com.ferrex.presentation.core.PlayIntentEvent
import com.ferrex.presentation.core.PlayIntentView
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.ProgressRow
import com.ferrex.presentation.core.ReadFailure
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.core.ServerIntent
import com.ferrex.presentation.core.StartRequest
import com.ferrex.presentation.core.StartSource
import com.ferrex.presentation.core.UnavailableReason
import com.ferrex.presentation.ffi.PlayIntentHandle
import com.ferrex.presentation.ffi.PlayIntentStep
import com.ferrex.presentation.ffi.nextEpisode
import java.io.File
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.double
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Replays the Rust play-intent fixtures (fixtures/presentation/play-intent) through the generated
 * uniffi binding and the host cdylib, and checks that the Android resolver and launch policy,
 * which now delegate to Rust, agree with every fixture.
 */
class PlayIntentFixtureParityTest {
    private val fixtures: Map<String, JsonObject> by lazy {
        val dir = File(requireNotNull(javaClass.classLoader?.getResource("presentation/play-intent")).toURI())
        requireNotNull(dir.listFiles { file -> file.extension == "json" }).sortedBy { it.name }
            .associate { it.name to Json.parseToJsonElement(it.readText()).jsonObject }
    }

    private fun kind(kind: String) = fixtures.filterValues { it.text("kind") == kind }.also { check(it.isNotEmpty()) }

    @Test
    fun everyTraceReplaysThroughTheBinding() {
        for ((name, fixture) in kind("trace")) {
            val handle = PlayIntentHandle()
            val events = fixture.getValue("events").jsonArray
            val steps = fixture.getValue("steps").jsonArray
            assertEquals(name, events.size, steps.size)
            events.zip(steps).forEachIndexed { index, (timed, expected) ->
                val actual = handle.step(event(timed.jsonObject.getValue("event")), now(timed.obj("now")))
                assertEquals("$name step $index", step(expected.jsonObject), actual)
            }
        }
    }

    @Test
    fun androidResolverAndLaunchPolicyAgreeWithEveryActivation() {
        var resolved = 0
        var blocked = 0
        for ((name, fixture) in kind("trace")) {
            val first = fixture.getValue("events").jsonArray.first().jsonObject.getValue("event")
            val request = (event(first) as? PlayIntentEvent.Activate)?.request ?: continue
            val view = step(fixture.getValue("steps").jsonArray.first().jsonObject).view
            val route = PlaybackRouteContract(
                targetMediaId = "file-$name", logicalMediaId = request.media, mediaType = BrowseMediaType.Movie,
                startPositionSeconds = (request.start as? StartRequest.At)?.seconds, startOver = request.start is StartRequest.FromBeginning,
                sourceDetailRoute = "media/movie/${request.media}",
            )
            val decision = PlaybackLaunchPolicy.phone(
                route = route,
                networkActionsEnabled = request.readiness.networkActions,
                networkActionMessage = request.readiness.networkMessage,
                ticketTransportReady = request.readiness.substrate,
                streamUrlFactoryReady = true,
                streamingHttpClientReady = true,
            )
            if (view is PlayIntentView.Blocked) {
                assertEquals(name, PlaybackLaunchDecision.Blocked(view.copy.en), decision)
                blocked++
                continue
            }
            assertEquals(name, PlaybackLaunchDecision.Launch(route), decision)
            val fact = request.progress
            if (request.start != StartRequest.Saved || fact is ProgressFact.Unread) continue
            val progress = (fact as? ProgressFact.Recorded)?.row?.let { row ->
                WatchMediaProgress(
                    mediaId = request.media,
                    positionSeconds = row.positionMs.toDouble() / 1000.0,
                    durationSeconds = (row.durationMs?.toDouble() ?: 0.0) / 1000.0,
                    isCompleted = row.completed,
                    pendingMutation = row.pendingMutation,
                )
            }
            val launch = (view as PlayIntentView.Launching).decision
            assertEquals(name, launch.startMs.toLong(), PlaybackStartPositionResolver.fromServerProgress(progress))
            resolved++
        }
        assertTrue("resolver cases $resolved", resolved >= 6)
        assertTrue("blocked cases $blocked", blocked >= 3)
    }

    @Test
    fun nextEpisodeFixturesReplayThroughTheBinding() {
        for ((name, fixture) in kind("next_episode")) {
            val rows = fixture.getValue("rows").jsonArray.map {
                EpisodeRow(media = it.jsonObject.text("media"), watch = EpisodeWatch.valueOf(it.jsonObject.text("watch").uppercase()))
            }
            val server = fixture.nullableText("server_playable")
            assertEquals(name, fixture.nullableText("expected"), nextEpisode(rows, server))
        }
    }

    private fun JsonElement.obj(key: String) = jsonObject.getValue(key).jsonObject
    private fun JsonObject.text(key: String) = getValue(key).jsonPrimitive.content
    private fun JsonObject.nullableText(key: String) = get(key)?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
    private fun JsonObject.ulong(key: String) = getValue(key).jsonPrimitive.content.toULong()
    private fun JsonObject.nullableULong(key: String) = nullableText(key)?.toULong()
    private fun JsonObject.bool(key: String) = getValue(key).jsonPrimitive.boolean

    /** serde's external tagging: a unit variant is a string, a data variant a one-key object. */
    private fun JsonElement.variant(): Pair<String, JsonObject> = when (this) {
        is JsonPrimitive -> content to JsonObject(emptyMap())
        is JsonObject -> entries.single().let { it.key to it.value.jsonObject }
        else -> error("not an enum: $this")
    }

    private fun now(json: JsonObject) = Now(monoUs = json.ulong("mono_us"), unixMs = json.getValue("unix_ms").jsonPrimitive.long)
    private fun authority(json: JsonObject) =
        Authority(account = json.text("account"), server = json.text("server"), epoch = json.ulong("epoch"), corpusRevision = json.ulong("corpus_revision"))
    private fun copy(json: JsonObject) = CopyText(key = json.text("key"), en = json.text("en"))
    private fun row(json: JsonObject) = ProgressRow(
        positionMs = json.ulong("position_ms"), durationMs = json.nullableULong("duration_ms"),
        completed = json.bool("completed"), pendingMutation = json.bool("pending_mutation"),
    )

    private fun fact(json: JsonElement): ProgressFact = json.variant().let { (tag, body) ->
        when (tag) {
            "unread" -> ProgressFact.Unread
            "absent" -> ProgressFact.Absent
            "recorded" -> ProgressFact.Recorded(row(body.obj("row")))
            else -> error(tag)
        }
    }

    private fun start(json: JsonElement): StartRequest = json.variant().let { (tag, body) ->
        when (tag) {
            "saved" -> StartRequest.Saved
            "from_beginning" -> StartRequest.FromBeginning
            "at" -> StartRequest.At(body.getValue("seconds").jsonPrimitive.double)
            else -> error(tag)
        }
    }

    private fun event(json: JsonElement): PlayIntentEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "activate" -> body.obj("request").let { request ->
                PlayIntentEvent.Activate(
                    Activation(
                        authority = authority(request.obj("authority")),
                        media = request.text("media"),
                        start = start(request.getValue("start")),
                        readiness = request.obj("readiness").let {
                            Readiness(networkActions = it.bool("network_actions"), networkMessage = it.nullableText("network_message"), substrate = it.bool("substrate"))
                        },
                        progress = fact(request.getValue("progress")),
                    ),
                )
            }
            "effect" -> PlayIntentEvent.Effect(op = body.ulong("op"), result = body.getValue("result").variant().let { (result, value) ->
                when (result) {
                    "progress" -> EffectResult.Progress(fact(value.getValue("fact")))
                    "progress_failed" -> EffectResult.ProgressFailed(ReadFailure.valueOf(value.text("failure").uppercase()))
                    else -> error(result)
                }
            })
            "authority_changed" -> PlayIntentEvent.AuthorityChanged(authority(body.obj("authority")))
            "back" -> PlayIntentEvent.Back
            else -> error(tag)
        }
    }

    private fun decision(json: JsonObject) = LaunchDecision(
        media = json.text("media"), startMs = json.ulong("start_ms"),
        intent = ServerIntent.valueOf(json.text("intent").uppercase()), source = StartSource.valueOf(json.text("source").uppercase()),
    )

    private fun view(json: JsonElement): PlayIntentView = json.variant().let { (tag, body) ->
        when (tag) {
            "idle" -> PlayIntentView.Idle
            "resolving" -> PlayIntentView.Resolving(copy(body.obj("copy")))
            "blocked" -> PlayIntentView.Blocked(BlockReason.valueOf(body.text("reason").uppercase()), copy(body.obj("copy")))
            "unavailable" -> PlayIntentView.Unavailable(UnavailableReason.valueOf(body.text("reason").uppercase()), copy(body.obj("copy")))
            "launching" -> PlayIntentView.Launching(decision(body.obj("decision")))
            else -> error(tag)
        }
    }

    private fun effect(json: JsonElement): PlayIntentEffect = json.variant().let { (tag, body) ->
        when (tag) {
            "read_progress" -> PlayIntentEffect.ReadProgress(body.ulong("op"), authority(body.obj("authority")), body.text("media"))
            "launch" -> PlayIntentEffect.Launch(body.ulong("op"), authority(body.obj("authority")), decision(body.obj("decision")))
            "invalidate_session" -> PlayIntentEffect.InvalidateSession(authority(body.obj("authority")))
            else -> error(tag)
        }
    }

    private fun step(json: JsonObject) = PlayIntentStep(
        revision = json.ulong("revision"),
        view = json["view"]?.takeUnless { it is JsonNull }?.let(::view),
        effects = json.getValue("effects").jsonArray.map(::effect),
        wakeAtUs = json.nullableULong("wake_at_us"),
    )
}
