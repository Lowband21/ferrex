package com.ferrex.android.core.connection

import com.ferrex.android.core.presentation.PresentationJson.bool
import com.ferrex.android.core.presentation.PresentationJson.bytes
import com.ferrex.android.core.presentation.PresentationJson.encode
import com.ferrex.android.core.presentation.PresentationJson.flat
import com.ferrex.android.core.presentation.PresentationJson.now
import com.ferrex.android.core.presentation.PresentationJson.nullableText
import com.ferrex.android.core.presentation.PresentationJson.obj
import com.ferrex.android.core.presentation.PresentationJson.text
import com.ferrex.android.core.presentation.PresentationJson.ulong
import com.ferrex.android.core.presentation.PresentationJson.variant
import com.ferrex.android.core.presentation.presentationFixtures
import com.ferrex.presentation.core.AccessSnapshot
import com.ferrex.presentation.core.AddReceipt
import com.ferrex.presentation.core.AddStatus
import com.ferrex.presentation.core.AddedItem
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.CollectionSaveEvent
import com.ferrex.presentation.core.ConnectionCapabilities
import com.ferrex.presentation.core.ConnectionEvent
import com.ferrex.presentation.core.ConnectionFailure
import com.ferrex.presentation.core.ConnectionResult
import com.ferrex.presentation.core.Destination
import com.ferrex.presentation.core.LeaseReply
import com.ferrex.presentation.core.MediaScope
import com.ferrex.presentation.core.SaveBinding
import com.ferrex.presentation.core.SaveFailure
import com.ferrex.presentation.core.SaveMedia
import com.ferrex.presentation.core.SaveMediaKind
import com.ferrex.presentation.core.SaveResult
import com.ferrex.presentation.ffi.CollectionSaveHandle
import com.ferrex.presentation.ffi.ConnectionLifecycleHandle
import com.ferrex.presentation.ffi.connectionLifecycleSlot
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Replays every Rust connection-lifecycle fixture (fixtures/presentation/connection-lifecycle, D6)
 * through the generated binding and the host cdylib. Each event is decoded into the Kotlin binding
 * type (and must re-encode to the same JSON), stepped on a [ConnectionLifecycleHandle], and the
 * lifted step is re-encoded into serde's JSON shape and compared with the golden step: every view,
 * action, line of copy, effect, nonce and wake time agrees. Composition fixtures also step a
 * [CollectionSaveHandle] with the events the hosts route to it (AuthorityChanged as Bind,
 * AuthorityRestored as Resumed), in the recorded order.
 */
class ConnectionLifecycleFixtureParityTest {
    private val fixtures = presentationFixtures("connection-lifecycle")

    @Test fun everyTraceReplaysThroughTheBinding() {
        val traces = fixtures.filterValues { it.text("kind") == "trace" }
        assertTrue("connection-lifecycle traces ${traces.size}", traces.size >= 80)
        var steps = 0
        for ((name, fixture) in traces) {
            val handle = ConnectionLifecycleHandle()
            val events = fixture.getValue("events").jsonArray
            val golden = fixture.getValue("steps").jsonArray
            assertEquals(name, events.size, golden.size)
            events.zip(golden).forEachIndexed { index, (timed, expected) ->
                val json = timed.jsonObject.getValue("event")
                val event = lifecycleEvent(json)
                assertEquals("$name event $index decodes losslessly", json, encode(event))
                assertEquals("$name step $index", expected, encode(handle.step(event, now(timed.jsonObject.obj("now")))))
                steps++
            }
        }
        assertTrue("replayed steps $steps", steps >= 500)
    }

    @Test fun everyCompositionReplaysThroughBothBindings() {
        val compositions = fixtures.filterValues { it.text("kind") == "composition" }
        assertTrue("compositions ${compositions.size}", compositions.size >= 3)
        for ((name, fixture) in compositions) {
            val lifecycle = ConnectionLifecycleHandle()
            val save = CollectionSaveHandle(fixture.getValue("page_size").jsonPrimitive.long.toUInt())
            val events = fixture.getValue("events").jsonArray
            val golden = fixture.getValue("steps").jsonArray
            assertEquals(name, events.size, golden.size)
            events.zip(golden).forEachIndexed { index, (timed, expected) ->
                val entry = timed.jsonObject
                val json = entry.getValue("event")
                val now = now(entry.obj("now"))
                val target = entry.text("target")
                assertEquals("$name target $index", target, expected.jsonObject.text("target"))
                val actual = when (target) {
                    "lifecycle" -> lifecycleEvent(json).let {
                        assertEquals("$name event $index", json, encode(it))
                        lifecycle.step(it, now)
                    }
                    "save" -> saveEvent(json).let {
                        assertEquals("$name event $index", json, encode(it))
                        save.step(it, now)
                    }
                    else -> error(target)
                }
                assertEquals("$name step $index", expected.jsonObject.getValue("step"), encode(actual))
            }
        }
    }

    @Test fun failureSuiteRowsAndPinsArePresent() {
        val names = fixtures.keys.map { it.removeSuffix(".json") }.toSet()
        for (row in listOf("c1_", "c2_", "c3_", "c4_", "c5_", "c6_", "c7_", "c8_")) {
            assertTrue("failure row $row", names.any { it.startsWith(row) })
        }
        for (pin in listOf(
            "mint_order_read_probe_validate_verify_ready", "epoch_server_change_bumps", "epoch_login_replacement_bumps",
            "epoch_sign_out_bumps", "epoch_token_refresh_keeps", "epoch_policy_change_bumps", "corpus_revision_same_epoch_restored",
            "c2_two_401s_one_refresh", "c7_distinct_failure_views_desktop", "c7_distinct_failure_views_phone",
            "v2_required_restored_after_restart", "compose_restored_save_checks_not_rewrites",
            "compose_restored_new_corpus_keeps_save", "compose_changed_drops_unknown_save",
        )) assertTrue("pin $pin", pin in names)
        assertTrue("failure mapping rows", names.count { it.startsWith("map_") } >= 30)
        assertEquals("connection_lifecycle.lease_floor", connectionLifecycleSlot())
    }

    // ----------------------------------------------------------------- decoding (events in)

    private fun lifecycleEvent(json: JsonElement): ConnectionEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "start" -> ConnectionEvent.Start(body.ulong("seed"), body.obj("capabilities").let {
                ConnectionCapabilities(it.bool("can_quit"), it.bool("can_change_server"), it.bool("can_reset_connection"),
                    it.bool("can_export_diagnostics"), it.bool("can_clear_cache"))
            })
            "restored" -> ConnectionEvent.Restored(body.text("slot"), bytes(body.getValue("bytes")))
            "effect" -> ConnectionEvent.Effect(body.ulong("op"), result(body.getValue("result")))
            "network_available" -> ConnectionEvent.NetworkAvailable
            "resumed" -> ConnectionEvent.Resumed(body.ulong("slept_us"))
            "tick" -> ConnectionEvent.Tick
            "activate" -> ConnectionEvent.Activate(body.getValue("action").flat())
            "signed_in" -> ConnectionEvent.SignedIn(body.text("server"), body.text("account"))
            "unauthorized" -> ConnectionEvent.Unauthorized(body.ulong("epoch"))
            "unreachable" -> ConnectionEvent.Unreachable(body.ulong("epoch"))
            "access_stale" -> ConnectionEvent.AccessStale(body.ulong("epoch"))
            "credentials_cleared" -> ConnectionEvent.CredentialsCleared
            else -> error(tag)
        }
    }

    private fun result(json: JsonElement): ConnectionResult = json.variant().let { (tag, body) ->
        when (tag) {
            "stored_session" -> ConnectionResult.StoredSession(body.nullableText("server"), body.nullableText("account"))
            "reachable" -> ConnectionResult.Reachable
            "validated" -> ConnectionResult.Validated(body.text("account"))
            "refreshed" -> ConnectionResult.Refreshed
            "verified" -> ConnectionResult.Verified(snapshot(body.obj("snapshot")), lease(body.getValue("lease")), body.ulong("started_mono_us"))
            "server_chosen" -> ConnectionResult.ServerChosen(body.text("server"))
            "cancelled" -> ConnectionResult.Cancelled
            "done" -> ConnectionResult.Done
            "failed" -> ConnectionResult.Failed(body.getValue("failure").variant().let { (kind, failure) ->
                when (kind) {
                    "http" -> ConnectionFailure.Http(failure.getValue("status").jsonPrimitive.int.toUShort())
                    "network" -> ConnectionFailure.Network
                    "invalid" -> ConnectionFailure.Invalid
                    else -> error(kind)
                }
            })
            else -> error(tag)
        }
    }

    private fun snapshot(json: JsonObject) = AccessSnapshot(json.text("account_id"), json.text("server_id"),
        json.getValue("policy_revision").jsonPrimitive.long, json.getValue("corpus_revision").jsonPrimitive.long,
        json.getValue("permitted_library_ids").jsonArray.map { it.jsonPrimitive.content },
        json.text("verified_at"), json.text("expires_at"))

    private fun lease(json: JsonElement): LeaseReply = json.variant().let { (tag, body) ->
        when (tag) {
            "absent" -> LeaseReply.Absent
            "null" -> LeaseReply.Null
            "lease" -> LeaseReply.Lease(body.getValue("version").jsonPrimitive.long, body.text("request_nonce"), body.text("server_now"))
            else -> error(tag)
        }
    }

    /** The collection-save events composition fixtures route or send. */
    private fun saveEvent(json: JsonElement): CollectionSaveEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "bind" -> CollectionSaveEvent.Bind(body["binding"]?.takeUnless { it is JsonNull }?.jsonObject?.let {
                SaveBinding(authority(it.obj("authority")), it.bool("admin"))
            })
            "open" -> CollectionSaveEvent.Open(body.obj("media").let { SaveMedia(SaveMediaKind.valueOf(it.text("kind").uppercase()), it.text("id")) },
                body.nullableText("title"), body.nullableText("library"))
            "choose" -> CollectionSaveEvent.Choose(body.ulong("layer"), body.text("destination"))
            "activate" -> CollectionSaveEvent.Activate(body.ulong("layer"), body.getValue("action").flat())
            "resumed" -> CollectionSaveEvent.Resumed
            "effect" -> CollectionSaveEvent.Effect(body.ulong("op"), saveResult(body.getValue("result")))
            else -> error(tag)
        }
    }

    private fun authority(json: JsonObject) = Authority(json.text("account"), json.text("server"), json.ulong("epoch"), json.ulong("corpus_revision"))

    private fun saveResult(json: JsonElement): SaveResult = json.variant().let { (tag, body) ->
        when (tag) {
            "destinations" -> SaveResult.Destinations(body.getValue("destinations").jsonArray.map { destination(it.jsonObject) }, body.bool("more"))
            "membership" -> SaveResult.Membership(body.text("collection"), body.ulong("revision"), body.bool("present"))
            "added" -> body.obj("receipt").let { receipt ->
                SaveResult.Added(AddReceipt(receipt.text("collection"), receipt.getValue("items").jsonArray.map {
                    AddedItem(it.jsonObject.text("item_key"), AddStatus.valueOf(it.jsonObject.text("status").uppercase()))
                }, receipt.ulong("revision")))
            }
            "failed" -> SaveResult.Failed(body.getValue("failure").variant().let { (kind, failure) ->
                when (kind) {
                    "http" -> SaveFailure.Http(failure.getValue("status").jsonPrimitive.int.toUShort())
                    "network" -> SaveFailure.Network
                    "invalid" -> SaveFailure.Invalid
                    else -> error(kind)
                }
            })
            else -> error(tag)
        }
    }

    private fun destination(json: JsonObject): Destination {
        check(json.getValue("media_scope").variant().first == "all") { "composition destinations admit every title" }
        return Destination(
            key = json.text("key"), title = json.text("title"), kindManual = json.bool("kind_manual"),
            sourceManual = json.bool("source_manual"), archived = json.bool("archived"), ownerUser = json.nullableText("owner_user"),
            `private` = json.bool("private"), userScope = json.bool("user_scope"), mediaScope = MediaScope.All,
            revision = json.ulong("revision"),
        )
    }
}
