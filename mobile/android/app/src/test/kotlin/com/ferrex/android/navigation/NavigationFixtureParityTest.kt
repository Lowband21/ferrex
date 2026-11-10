package com.ferrex.android.navigation

import com.ferrex.android.core.presentation.PresentationJson.array
import com.ferrex.android.core.presentation.PresentationJson.authority
import com.ferrex.android.core.presentation.PresentationJson.bool
import com.ferrex.android.core.presentation.PresentationJson.bytes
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
import com.ferrex.presentation.core.BackContext
import com.ferrex.presentation.core.CallerToken
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.ItemKey
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.NavEvent
import com.ferrex.presentation.core.NavResult
import com.ferrex.presentation.core.ShellCollectionFrame
import com.ferrex.presentation.core.ShellEnvelope
import com.ferrex.presentation.core.ShellIdentity
import com.ferrex.presentation.core.ShellLayout
import com.ferrex.presentation.core.ShellLayoutVisit
import com.ferrex.presentation.core.ShellLibraryView
import com.ferrex.presentation.core.ShellViewport
import com.ferrex.presentation.core.Surface
import com.ferrex.presentation.core.ViewportAnchor
import com.ferrex.presentation.ffi.NavigationHandle
import com.ferrex.presentation.ffi.shellEnvelopeDecode
import com.ferrex.presentation.ffi.shellEnvelopeEncode
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Replays the Rust navigation fixtures (fixtures/presentation/navigation) through the generated
 * binding: every trace (S10 and D15 per form factor, D14, the return targets each host kept, late
 * results, and the stored stack's restore admission) steps a [NavigationHandle] with full step
 * comparison, and every envelope fixture encodes to its golden bytes, decodes back, or is refused,
 * through the same calls PhoneShellRestoreEnvelope makes (I5).
 */
class NavigationFixtureParityTest {
    private val fixtures by lazy { presentationFixtures("navigation") }

    @Test
    fun everyTraceReplaysThroughTheBinding() {
        val traces = fixtures.filterValues { it.text("kind") == "trace" }
        assertTrue("navigation traces ${traces.size}", traces.size >= 30)
        var steps = 0
        for ((name, fixture) in traces) {
            val handle = NavigationHandle(fixture.getValue("form").flat<FormFactor>())
            val events = fixture.array("events")
            val expected = fixture.array("steps")
            assertEquals(name, events.size, expected.size)
            events.zip(expected).forEachIndexed { index, (timed, golden) ->
                val json = timed.jsonObject.getValue("event")
                val event = event(json)
                assertEquals("$name event $index decodes losslessly", json, encode(event))
                assertEquals("$name step $index", golden, encode(handle.step(event, now(timed.jsonObject.obj("now")))))
                steps++
            }
        }
        assertTrue("replayed steps $steps", steps >= 300)
    }

    @Test
    fun everyEnvelopeEncodesDecodesOrIsRefused() {
        val envelopes = fixtures.filterValues { it.text("kind") == "envelope" }
        assertTrue("envelope fixtures ${envelopes.size}", envelopes.size >= 3)
        for ((name, fixture) in envelopes) {
            val envelope = envelope(fixture.obj("envelope"))
            assertEquals("$name decodes losslessly", fixture.obj("envelope"), encode(envelope))
            val golden = bytes(fixture.getValue("bytes"))
            assertArrayEquals(name, golden, shellEnvelopeEncode(envelope))
            assertEquals(name, fixture.obj("decoded"), encode(shellEnvelopeDecode(golden)))
        }
        val rejected = fixtures.filterValues { it.text("kind") == "rejected" }.values.single()
        for (case in rejected.array("cases")) {
            assertNull(case.jsonObject.text("name"), shellEnvelopeDecode(bytes(case.jsonObject.getValue("bytes"))))
        }
    }

    @Test
    fun matrixRowsArePresent() {
        val names = fixtures.keys.map { it.removeSuffix(".json") }
        for (suffix in listOf("desktop", "desktop_tenfoot", "phone", "tv")) {
            assertTrue("S10 $suffix", "s10_browse_detail_play_stop_back_returns_to_item_and_viewport_$suffix" in names)
            assertTrue("D14 $suffix", "d14_back_at_a_non_home_root_goes_home_$suffix" in names)
            assertTrue("D15 $suffix", "d15_card_play_returns_to_the_grid_$suffix" in names)
        }
        for (concept in listOf("collection_child_returns_to_its_caller_destination_phone", "tv_home_children_and_detail_chain",
            "late_open_after_back_opens_nothing", "restore_admits_the_stored_stack_after_reads",
            "restore_failure_waits_for_retry_and_drops_late_reads", "revoked_library_frames_are_dropped")) {
            assertTrue(concept, concept in names)
        }
    }

    // ----------------------------------------------------------------- decoding (events in)

    private fun anchor(json: JsonElement?): ViewportAnchor? = (json as? JsonObject)?.let {
        ViewportAnchor(it.nullableText("item"), it.uint("index"), it.uint("offset"))
    }

    private fun item(json: JsonObject) = ItemKey(json.getValue("kind").flat(), json.text("media"),
        json.nullableText("series"), json.nullableText("library"))

    private fun surface(json: JsonElement): Surface = json.variant().let { (tag, body) ->
        when (tag) {
            "root" -> Surface.Root
            "detail" -> Surface.Detail(item(body.obj("item")))
            "collection_members" -> Surface.CollectionMembers(body.text("collection"))
            "search" -> Surface.Search
            "settings" -> Surface.Settings
            "editor" -> Surface.Editor
            else -> error(tag)
        }
    }

    private fun caller(json: JsonObject) = CallerToken(json.ulong("frame"), json.ulong("visit"), json.ulong("epoch"))

    private fun texts(json: JsonElement) = json.jsonArray.map { it.jsonPrimitive.content }

    private fun result(json: JsonElement): NavResult = json.variant().let { (tag, body) ->
        when (tag) {
            "resolved" -> NavResult.Resolved(body.array("missing_items").map { item(it.jsonObject) }, texts(body.getValue("missing_collections")))
            "failed" -> NavResult.Failed
            else -> error(tag)
        }
    }

    private fun event(json: JsonElement): NavEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "bind" -> NavEvent.Bind(body.nullableObj("authority")?.let(::authority))
            "permitted" -> NavEvent.Permitted(texts(body.getValue("libraries")))
            "restored" -> NavEvent.Restored(body.text("slot"), bytes(body.getValue("bytes")))
            "retry_restore" -> NavEvent.RetryRestore
            "select_destination" -> NavEvent.SelectDestination(body.getValue("destination").flat(),
                anchor(body.nullable("anchor")), body.nullableText("focus"))
            "open" -> NavEvent.Open(caller(body.obj("caller")), surface(body.getValue("surface")),
                body.nullable("destination")?.flat<NavDestination>(), anchor(body.nullable("anchor")), body.nullableText("focus"))
            "observe" -> NavEvent.Observe(caller(body.obj("caller")), anchor(body.nullable("anchor")), body.nullableText("focus"))
            "expire" -> NavEvent.Expire(body.ulong("frame"))
            "play_started" -> NavEvent.PlayStarted(caller(body.obj("caller")), anchor(body.nullable("anchor")), body.nullableText("focus"))
            "playback_ended" -> NavEvent.PlaybackEnded(body.ulong("op"))
            "back" -> body.obj("context").let { context ->
                NavEvent.Back(body.getValue("source").flat(), BackContext(context.bool("diagnostics"), context.bool("recovery")),
                    anchor(body.nullable("anchor")), body.nullableText("focus"))
            }
            "home" -> NavEvent.Home(anchor(body.nullable("anchor")), body.nullableText("focus"))
            "effect" -> NavEvent.Effect(body.ulong("op"), result(body.getValue("result")))
            else -> error(tag)
        }
    }

    private fun envelope(json: JsonObject): ShellEnvelope {
        val identity = json.obj("identity")
        return ShellEnvelope(
            identity = ShellIdentity(identity.text("server_url"), identity.text("account_id"),
                identity.text("login_generation"), identity.text("server_id")),
            destination = json.getValue("destination").flat(),
            tab = json.getValue("tab").flat(),
            movieLibraryId = json.nullableText("movie_library_id"),
            seriesLibraryId = json.nullableText("series_library_id"),
            detail = json.nullableText("detail"),
            detailCallers = json.array("detail_callers").map { it.jsonPrimitive.content },
            browseLayout = json.getValue("browse_layout").flat(),
            collectionLayout = json.getValue("collection_layout").flat(),
            libraries = json.array("libraries").map { it.jsonObject }.map {
                ShellLibraryView(it.text("library_id"), it.getValue("tab").flat(), it.text("sort"), it.text("filter"),
                    it.nullable("layout")?.flat<ShellLayout>(), it.nullableText("browse"))
            },
            viewports = json.array("viewports").map { it.jsonObject }.map {
                ShellViewport(it.text("key"), it.nullableText("item_id"), it.uint("index"), it.uint("offset"))
            },
            collections = json.array("collections").map { it.jsonObject }.map {
                ShellCollectionFrame(it.text("collection_id"), it.text("navigation_id"), it.nullableText("caller_detail"),
                    it.getValue("caller_destination").flat())
            },
            browseVisit = json.text("browse_visit"),
            collectionDirectoryVisit = json.text("collection_directory_visit"),
            layoutVisits = json.array("layout_visits").map { it.jsonObject }.map {
                ShellLayoutVisit(it.text("key"), it.text("view"), it.text("mode"))
            },
            searchQuery = json.text("search_query"),
            searchResultTab = json.text("search_result_tab"),
        )
    }
}
