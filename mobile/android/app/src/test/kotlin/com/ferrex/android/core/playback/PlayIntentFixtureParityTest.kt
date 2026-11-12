package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.presentation.core.Activation
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.BlockReason
import com.ferrex.presentation.core.CopyText
import com.ferrex.presentation.core.EffectResult
import com.ferrex.presentation.core.EpisodeChoice
import com.ferrex.presentation.core.EpisodeRow
import com.ferrex.presentation.core.EpisodeScan
import com.ferrex.presentation.core.EpisodeWatch
import com.ferrex.presentation.core.LaunchDecision
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.PlayIntentEffect
import com.ferrex.presentation.core.PlayIntentEvent
import com.ferrex.presentation.core.PlayIntentView
import com.ferrex.presentation.core.PlayTarget
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.ProgressRow
import com.ferrex.presentation.core.ReadFailure
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.core.ResumePolicy
import com.ferrex.presentation.core.ServerIntent
import com.ferrex.presentation.core.StartChoice
import com.ferrex.presentation.core.StartRequest
import com.ferrex.presentation.core.StartSource
import com.ferrex.presentation.core.UnavailableReason
import com.ferrex.presentation.ffi.PlayIntentHandle
import com.ferrex.presentation.ffi.PlayIntentStep
import com.ferrex.presentation.ffi.episodeWatch
import com.ferrex.presentation.ffi.nextEpisodeWindow
import com.ferrex.presentation.ffi.progressLabel
import com.ferrex.presentation.ffi.startChoice
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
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
 * uniffi binding and the host cdylib, and checks that the Android host paths that now delegate to
 * Rust (the play-intent session, the route's start position, the watch record's resume and episode
 * state, the resolver and the launch policy) decide exactly what every fixture decides (S7).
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

    /** S7, Android half: the production session and route decide each golden activation's start. */
    @Test
    fun androidStartDecisionsMatchEveryActivation() {
        var launched = 0
        var refused = 0
        for ((name, fixture) in kind("trace")) {
            val first = fixture.getValue("events").jsonArray.first().jsonObject.getValue("event")
            val request = (event(first) as? PlayIntentEvent.Activate)?.request ?: continue
            val target = request.target as? PlayTarget.Media ?: continue
            if (request.start == StartRequest.Saved && target.progress == ProgressFact.Unread) continue
            val firstStep = step(fixture.getValue("steps").jsonArray.first().jsonObject)
            val route = PlaybackRouteContract(
                targetMediaId = "file-$name", logicalMediaId = target.media, mediaType = BrowseMediaType.Movie,
                startPositionSeconds = (request.start as? StartRequest.At)?.seconds, startOver = request.start is StartRequest.FromBeginning,
                sourceDetailRoute = "media/movie/${target.media}",
            )
            val reads = mutableListOf<String>()
            val outcomes = mutableListOf<Any>()
            PlayIntentSession(CoroutineScope(Dispatchers.Unconfined), readProgress = { id ->
                reads += id
                EffectResult.Progress(target.progress)
            }, clock = { Now(1_000_000uL, 1_762_700_000_000L) }).activate(
                route, request.authority, request.readiness, launch = { outcomes += it }, refuse = { outcomes += it },
            )
            // A Saved route has no position: unless the gate refuses first, the session reads it,
            // as production reads the server.
            val readsFirst = request.start == StartRequest.Saved && firstStep.view !is PlayIntentView.Blocked
            assertEquals(name, if (readsFirst) listOf(target.media) else emptyList<String>(), reads)
            val golden = firstStep.effects.filterIsInstance<PlayIntentEffect.Launch>().singleOrNull()?.decision
            when (val outcome = outcomes.single()) {
                is PlaybackRouteContract -> {
                    assertEquals(name, golden!!.startMs.toLong(), outcome.initialStartPositionMs)
                    assertEquals(name, golden.intent == ServerIntent.REPLAY_FROM_BEGINNING, outcome.startOver)
                    launched++
                }
                is String -> {
                    val copy = when (val view = firstStep.view) {
                        is PlayIntentView.Blocked -> view.copy.en
                        is PlayIntentView.Unavailable -> view.copy.en
                        else -> error("$name: refused without a refusal view")
                    }
                    assertEquals(name, copy, outcome)
                    if (firstStep.view is PlayIntentView.Blocked) {
                        val decision = PlaybackLaunchPolicy.phone(
                            route = route,
                            networkActionsEnabled = request.readiness.networkActions,
                            networkActionMessage = request.readiness.networkMessage,
                            ticketTransportReady = request.readiness.substrate,
                            streamUrlFactoryReady = true,
                            streamingHttpClientReady = true,
                        )
                        assertEquals(name, PlaybackLaunchDecision.Blocked(copy), decision)
                    }
                    refused++
                }
            }
        }
        assertTrue("launched cases $launched", launched >= 16)
        assertTrue("refused cases $refused", refused >= 4)
    }

    /** One fact, three readings, through the binding and through the Android watch record. */
    @Test
    fun progressFixturesAgreeThroughTheBindingAndTheWatchRecord() {
        var recorded = 0
        for ((name, fixture) in kind("progress")) {
            val fact = fact(fixture.getValue("fact"))
            val policy = policy(fixture.obj("policy"))
            val start = startChoiceOf(fixture.getValue("start_choice"))
            val watch = EpisodeWatch.valueOf(fixture.text("episode_watch").uppercase())
            val label = fixture["progress_label"]?.takeUnless { it is JsonNull }?.let { copy(it.jsonObject) }
            assertEquals(name, start, startChoice(fact, policy))
            assertEquals(name, watch, episodeWatch(fact, policy))
            assertEquals(name, label, progressLabel(fact, policy))
            val row = (fact as? ProgressFact.Recorded)?.row ?: continue
            assertEquals("$name uses the shipped policy", PlayIntentPolicy.resume, policy)
            val record = WatchMediaProgress(
                mediaId = "media-$name",
                positionSeconds = row.positionMs.toDouble() / 1000.0,
                durationSeconds = (row.durationMs?.toDouble() ?: 0.0) / 1000.0,
                isCompleted = row.completed,
                pendingMutation = row.pendingMutation,
            )
            assertEquals(name, fact, record.toProgressFact())
            assertEquals(name, watch, record.episodeWatch)
            assertEquals(name, start is StartChoice.Resume, record.hasResumePosition)
            assertEquals(name, (start as? StartChoice.Resume)?.positionMs?.toLong() ?: 0L, PlaybackStartPositionResolver.fromServerProgress(record))
            recorded++
        }
        assertTrue("recorded cases $recorded", recorded >= 7)
    }

    /** Each fixture's windows replay through the binding, and the host's fold picks the same (I3). */
    @Test
    fun nextEpisodeFixturesReplayThroughTheBinding() {
        var windowed = 0
        for ((name, fixture) in kind("next_episode")) {
            val rows = fixture.getValue("rows").jsonArray.map {
                EpisodeRow(episodeNumber = it.jsonObject["episode_number"]?.jsonPrimitive?.content?.toUInt() ?: 0u, seasonNumber = it.jsonObject["season_number"]?.jsonPrimitive?.content?.toUInt() ?: 1u, media = it.jsonObject.text("media"), watch = EpisodeWatch.valueOf(it.jsonObject.text("watch").uppercase()))
            }
            val server = fixture.nullableText("server_playable")
            var scan = EpisodeScan(server?.let { id -> rows.firstOrNull { it.media == id } }, null, null, null, 0u)
            val windows = fixture.getValue("windows").jsonArray
            for ((index, window) in windows.withIndex()) {
                val start = scan.read.toInt()
                val sent = rows.subList(start, minOf(rows.size, start + PlayIntentPolicy.window))
                assertTrue("$name window $index", sent.size <= 256)
                val step = nextEpisodeWindow(scan, sent)
                val expected = window.jsonObject
                assertEquals("$name window $index", expected.uint("read"), step.scan.read)
                assertEquals("$name window $index", expected.nullableText("next"), step.next)
                assertEquals("$name window $index", expected.bool("settled"), step.settled)
                scan = step.scan
            }
            if (windows.size > 1) windowed++
            assertEquals(name, fixture.nullableText("expected"), nextEpisodeOf(rows, server))
        }
        assertTrue("windowed cases $windowed", windowed >= 2)
    }

    private fun JsonElement.obj(key: String) = jsonObject.getValue(key).jsonObject
    private fun JsonObject.text(key: String) = getValue(key).jsonPrimitive.content
    private fun JsonObject.nullableText(key: String) = get(key)?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
    private fun JsonObject.ulong(key: String) = getValue(key).jsonPrimitive.content.toULong()
    private fun JsonObject.uint(key: String) = getValue(key).jsonPrimitive.content.toUInt()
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
    private fun policy(json: JsonObject) = ResumePolicy(
        completionBp = json.uint("completion_bp"), minPositionMs = json.ulong("min_position_ms"),
        minProgressBp = json.uint("min_progress_bp"), minRemainingMs = json.ulong("min_remaining_ms"),
    )

    private fun fact(json: JsonElement): ProgressFact = json.variant().let { (tag, body) ->
        when (tag) {
            "unread" -> ProgressFact.Unread
            "absent" -> ProgressFact.Absent
            "recorded" -> ProgressFact.Recorded(row(body.obj("row")))
            else -> error(tag)
        }
    }

    private fun startChoiceOf(json: JsonElement): StartChoice = json.variant().let { (tag, body) ->
        when (tag) {
            "resume" -> StartChoice.Resume(body.ulong("position_ms"))
            "beginning" -> StartChoice.Beginning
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

    private fun target(json: JsonElement): PlayTarget = json.variant().let { (tag, body) ->
        when (tag) {
            "media" -> PlayTarget.Media(media = body.text("media"), progress = fact(body.getValue("progress")))
            "series_next" -> PlayTarget.SeriesNext(
                series = body.text("series"),
                fallback = body["fallback"]?.takeUnless { it is JsonNull }?.jsonObject?.let {
                    EpisodeChoice(media = it.text("media"), progress = fact(it.getValue("progress")))
                },
            )
            else -> error(tag)
        }
    }

    private fun result(json: JsonElement): EffectResult = json.variant().let { (tag, body) ->
        when (tag) {
            "progress" -> EffectResult.Progress(fact(body.getValue("fact")))
            "progress_failed" -> EffectResult.ProgressFailed(ReadFailure.valueOf(body.text("failure").uppercase()))
            "next_up" -> EffectResult.NextUp(body.nullableText("playable"), body["season_number"]?.jsonPrimitive?.content?.toUInt() ?: 1u, body["episode_number"]?.jsonPrimitive?.content?.toUInt() ?: 0u)
            "next_up_failed" -> EffectResult.NextUpFailed
            else -> error(tag)
        }
    }

    private fun event(json: JsonElement): PlayIntentEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "activate" -> body.obj("request").let { request ->
                PlayIntentEvent.Activate(
                    Activation(
                        authority = authority(request.obj("authority")),
                        target = target(request.getValue("target")),
                        start = start(request.getValue("start")),
                        readiness = request.obj("readiness").let {
                            Readiness(networkActions = it.bool("network_actions"), networkMessage = it.nullableText("network_message"), substrate = it.bool("substrate"))
                        },
                        policy = policy(request.obj("policy")),
                    ),
                )
            }
            "effect" -> PlayIntentEvent.Effect(op = body.ulong("op"), result = result(body.getValue("result")))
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
            "read_next_up" -> PlayIntentEffect.ReadNextUp(body.ulong("op"), authority(body.obj("authority")), body.text("series"))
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
