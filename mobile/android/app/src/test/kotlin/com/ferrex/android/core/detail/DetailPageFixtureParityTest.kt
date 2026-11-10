package com.ferrex.android.core.detail

import com.ferrex.android.core.presentation.PresentationJson.array
import com.ferrex.android.core.presentation.PresentationJson.bool
import com.ferrex.android.core.presentation.PresentationJson.encode
import com.ferrex.android.core.presentation.PresentationJson.flat
import com.ferrex.android.core.presentation.PresentationJson.now
import com.ferrex.android.core.presentation.PresentationJson.nullable
import com.ferrex.android.core.presentation.PresentationJson.nullableObj
import com.ferrex.android.core.presentation.PresentationJson.nullableText
import com.ferrex.android.core.presentation.PresentationJson.obj
import com.ferrex.android.core.presentation.PresentationJson.text
import com.ferrex.android.core.presentation.PresentationJson.uint
import com.ferrex.android.core.presentation.PresentationJson.ulong
import com.ferrex.android.core.presentation.PresentationJson.variant
import com.ferrex.android.core.presentation.presentationFixtures
import com.ferrex.presentation.core.DetailActionKind
import com.ferrex.presentation.core.DetailFacts
import com.ferrex.presentation.core.DetailPageEvent
import com.ferrex.presentation.core.EpisodeProgress
import com.ferrex.presentation.core.PlaybackFacts
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.core.ProgressRow
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.core.RecoveryKind
import com.ferrex.presentation.core.ResumePolicy
import com.ferrex.presentation.core.SaveFacts
import com.ferrex.presentation.core.SectionFact
import com.ferrex.presentation.core.SectionKind
import com.ferrex.presentation.core.SectionState
import com.ferrex.presentation.core.WatchFacts
import com.ferrex.presentation.core.WatchKnowledge
import com.ferrex.presentation.ffi.DetailPageHandle
import com.ferrex.presentation.ffi.detailPageView
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.long
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Replays the Rust detail-page fixtures (fixtures/presentation/detail-page) through the generated
 * binding and the host cdylib: each event is decoded into the Kotlin binding type, checked to
 * re-encode to the fixture's JSON, stepped on a [DetailPageHandle], and the lifted step is compared
 * in full with the golden step. Every Show is also projected through [detailPageView], the call the
 * Android mapper makes, so the mapper's view is the one the fixture recorded.
 */
class DetailPageFixtureParityTest {
    private val fixtures by lazy { presentationFixtures("detail-page") }

    @Test
    fun everyTraceReplaysThroughTheBinding() {
        val traces = fixtures.filterValues { it.text("kind") == "trace" }
        assertTrue("detail-page traces ${traces.size}", traces.size >= 16)
        var steps = 0
        for ((name, fixture) in traces) {
            val handle = DetailPageHandle()
            val events = fixture.array("events")
            val expected = fixture.array("steps")
            assertEquals(name, events.size, expected.size)
            events.zip(expected).forEachIndexed { index, (timed, golden) ->
                val json = timed.jsonObject.getValue("event")
                val event = event(json)
                assertEquals("$name event $index decodes losslessly", json, encode(event))
                val actual = handle.step(event, now(timed.jsonObject.obj("now")))
                assertEquals("$name step $index", golden, encode(actual))
                if (event is DetailPageEvent.Show) {
                    val view = golden.jsonObject.nullable("view")
                    if (view != null) assertEquals("$name projection $index", view, encode(detailPageView(event.facts)))
                }
                steps++
            }
        }
        assertTrue("replayed steps $steps", steps >= 50)
    }

    @Test
    fun decisionRowsArePresent() {
        val names = fixtures.keys.map { it.removeSuffix(".json") }
        for (row in listOf("d10_", "d11_", "d12_", "d13_", "d8_")) assertTrue("decision $row", names.any { it.startsWith(row) })
    }

    // ----------------------------------------------------------------- decoding (events in)

    private fun progress(json: JsonElement): ProgressFact = json.variant().let { (tag, body) ->
        when (tag) {
            "unread" -> ProgressFact.Unread
            "absent" -> ProgressFact.Absent
            "recorded" -> body.obj("row").let { row ->
                ProgressFact.Recorded(ProgressRow(row.ulong("position_ms"), row.nullable("duration_ms")?.jsonPrimitive?.long?.toULong(),
                    row.bool("completed"), row.bool("pending_mutation")))
            }
            else -> error(tag)
        }
    }

    private fun episodeProgress(json: JsonElement): EpisodeProgress = json.variant().let { (tag, body) ->
        when (tag) {
            "ready" -> EpisodeProgress.Ready
            "loading" -> EpisodeProgress.Loading
            "unavailable" -> EpisodeProgress.Unavailable(body.nullableText("message"))
            else -> error(tag)
        }
    }

    private fun playback(json: JsonElement): PlaybackFacts = json.variant().let { (tag, body) ->
        when (tag) {
            "no_playback" -> PlaybackFacts.NoPlayback
            "item" -> PlaybackFacts.Item(progress(body.getValue("progress")), body.bool("playable"))
            "episodes" -> PlaybackFacts.Episodes(
                next = body.nullable("next")?.let(::progress),
                nextIsFirst = body.bool("next_is_first"),
                hasFirst = body.bool("has_first"),
                serverResume = body.bool("server_resume"),
                completed = body.bool("completed"),
                progress = episodeProgress(body.getValue("progress")),
            )
            else -> error(tag)
        }
    }

    private fun knowledge(json: JsonElement): WatchKnowledge = json.variant().let { (tag, body) ->
        when (tag) {
            "loading" -> WatchKnowledge.Loading
            "unavailable" -> WatchKnowledge.Unavailable
            "known" -> WatchKnowledge.Known(body.bool("watched"), body.bool("server_progress"))
            else -> error(tag)
        }
    }

    private fun watch(json: JsonObject) = WatchFacts(knowledge(json.getValue("knowledge")), json.bool("pending"),
        json.bool("manual"), json.bool("clear"), json.bool("undo"), json.bool("failed_write"))

    private fun sectionState(json: JsonElement): SectionState = json.variant().let { (tag, body) ->
        when (tag) {
            "available" -> SectionState.Available(body.uint("count"))
            "empty" -> SectionState.Empty
            "unavailable" -> SectionState.Unavailable
            else -> error(tag)
        }
    }

    private fun facts(json: JsonObject): DetailFacts {
        val readiness = json.obj("readiness")
        val policy = json.obj("policy")
        return DetailFacts(
            kind = json.getValue("kind").flat(),
            playback = playback(json.getValue("playback")),
            watch = json.nullableObj("watch")?.let(::watch),
            save = json.nullableObj("save")?.let { SaveFacts(it.bool("network_gated")) },
            readiness = Readiness(readiness.bool("network_actions"), readiness.nullableText("network_message"), readiness.bool("substrate")),
            policy = ResumePolicy(policy.uint("completion_bp"), policy.ulong("min_position_ms"), policy.uint("min_progress_bp"),
                policy.ulong("min_remaining_ms")),
            mpv = json.bool("mpv"),
            recovery = json.array("recovery").map { it.flat<RecoveryKind>() },
            sections = json.array("sections").map { section ->
                SectionFact(section.jsonObject.getValue("kind").flat<SectionKind>(), sectionState(section.jsonObject.getValue("state")))
            },
        )
    }

    private fun action(json: JsonElement): DetailActionKind = json.variant().let { (tag, body) ->
        when (tag) {
            "resume" -> DetailActionKind.Resume
            "start_over" -> DetailActionKind.StartOver
            "play" -> DetailActionKind.Play
            "play_again" -> DetailActionKind.PlayAgain
            "play_next" -> DetailActionKind.PlayNext
            "play_from_beginning" -> DetailActionKind.PlayFromBeginning
            "play_in_mpv" -> DetailActionKind.PlayInMpv
            "save_to_collection" -> DetailActionKind.SaveToCollection
            "mark_watched" -> DetailActionKind.MarkWatched
            "mark_unwatched" -> DetailActionKind.MarkUnwatched
            "clear_progress" -> DetailActionKind.ClearProgress
            "undo_watch" -> DetailActionKind.UndoWatch
            "retry_watch" -> DetailActionKind.RetryWatch
            "retry_watch_write" -> DetailActionKind.RetryWatchWrite
            "recovery" -> DetailActionKind.Recovery(body.getValue("kind").flat())
            else -> error(tag)
        }
    }

    private fun event(json: JsonElement): DetailPageEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "show" -> DetailPageEvent.Show(facts(body.obj("facts")))
            "activate" -> DetailPageEvent.Activate(body.ulong("revision"), action(body.getValue("action")))
            else -> error(tag)
        }
    }
}
