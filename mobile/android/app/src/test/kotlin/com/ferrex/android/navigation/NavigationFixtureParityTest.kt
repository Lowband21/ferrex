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
import com.ferrex.presentation.core.NavEvent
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
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Replays the Rust navigation fixtures (fixtures/presentation/navigation) through the generated
 * binding: every trace (S10 per form factor, D14, D15, late results) steps a [NavigationHandle]
 * with full step comparison, and every envelope fixture encodes to its golden bytes, decodes back,
 * or is refused, through the same calls PhoneShellRestoreEnvelope makes (I5).
 */
class NavigationFixtureParityTest {
    private val fixtures by lazy { presentationFixtures("navigation") }

    @Test
    fun everyTraceReplaysThroughTheBinding() {
        val traces = fixtures.filterValues { it.text("kind") == "trace" }
        assertTrue("navigation traces ${traces.size}", traces.size >= 15)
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
        assertTrue("replayed steps $steps", steps >= 100)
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
        }
        assertTrue(names.any { it.startsWith("d15_") })
    }

    // ----------------------------------------------------------------- decoding (events in)

    private fun anchor(json: JsonElement?): ViewportAnchor? = (json as? JsonObject)?.let {
        ViewportAnchor(it.nullableText("item"), it.uint("index"), it.uint("offset"))
    }

    private fun surface(json: JsonElement): Surface = json.variant().let { (tag, body) ->
        when (tag) {
            "root" -> Surface.Root
            "detail" -> body.obj("item").let { Surface.Detail(ItemKey(it.getValue("kind").flat(), it.text("media"))) }
            "collection_members" -> Surface.CollectionMembers(body.text("collection"))
            else -> error(tag)
        }
    }

    private fun caller(json: JsonObject) = CallerToken(json.ulong("frame"), json.ulong("visit"), json.ulong("epoch"))

    private fun event(json: JsonElement): NavEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "bind" -> NavEvent.Bind(body.nullableObj("authority")?.let(::authority))
            "select_destination" -> NavEvent.SelectDestination(body.getValue("destination").flat())
            "open" -> NavEvent.Open(surface(body.getValue("surface")), anchor(body.nullable("anchor")), body.nullableText("focus"))
            "play_started" -> NavEvent.PlayStarted(caller(body.obj("caller")), anchor(body.nullable("anchor")), body.nullableText("focus"))
            "playback_ended" -> NavEvent.PlaybackEnded(body.ulong("op"))
            "back" -> body.obj("context").let { context ->
                NavEvent.Back(body.getValue("source").flat(), BackContext(context.bool("diagnostics"), context.bool("recovery")))
            }
            "home" -> NavEvent.Home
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
