package com.ferrex.android.core.collections

import com.ferrex.presentation.core.AddReceipt
import com.ferrex.presentation.core.AddStatus
import com.ferrex.presentation.core.AddedItem
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.CollectionSaveEvent
import com.ferrex.presentation.core.Destination
import com.ferrex.presentation.core.MediaScope
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.RemoveReceipt
import com.ferrex.presentation.core.SaveActionKind
import com.ferrex.presentation.core.SaveBinding
import com.ferrex.presentation.core.SaveFailure
import com.ferrex.presentation.core.SaveMedia
import com.ferrex.presentation.core.SaveMediaKind
import com.ferrex.presentation.core.SaveResult
import com.ferrex.presentation.ffi.CollectionSaveHandle
import java.io.File
import java.lang.reflect.Modifier
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Replays the Rust collection-save fixtures (fixtures/presentation/collection-save) through the
 * generated uniffi binding and the host cdylib. Each event is decoded into the Kotlin binding
 * type, stepped on a [CollectionSaveHandle], and the lifted step is re-encoded into serde's JSON
 * shape and compared with the golden step: every view, effect, action and line of copy agrees.
 */
class CollectionSaveFixtureParityTest {
    private val fixtures: Map<String, JsonObject> by lazy {
        val dir = File(requireNotNull(javaClass.classLoader?.getResource("presentation/collection-save")).toURI())
        requireNotNull(dir.listFiles { file -> file.extension == "json" }).sortedBy { it.name }
            .associate { it.name to Json.parseToJsonElement(it.readText()).jsonObject }
    }

    @Test
    fun everyTraceReplaysThroughTheBinding() {
        val traces = fixtures.filterValues { it.text("kind") == "trace" }
        assertTrue("collection-save traces ${traces.size}", traces.size >= 40)
        var steps = 0
        for ((name, fixture) in traces) {
            val handle = CollectionSaveHandle(fixture.getValue("page_size").jsonPrimitive.long.toUInt())
            val events = fixture.getValue("events").jsonArray
            val expected = fixture.getValue("steps").jsonArray
            assertEquals(name, events.size, expected.size)
            events.zip(expected).forEachIndexed { index, (timed, golden) ->
                val json = timed.jsonObject.getValue("event")
                val event = event(json)
                assertEquals("$name event $index decodes losslessly", json, encode(event))
                val actual = handle.step(event, now(timed.jsonObject.getValue("now").jsonObject))
                assertEquals("$name step $index", golden, encode(actual))
                steps++
            }
        }
        assertTrue("replayed steps $steps", steps >= 300)
    }

    @Test
    fun matrixRowsAndAndroidPortsArePresent() {
        val names = fixtures.keys.map { it.removeSuffix(".json") }.toSet()
        for (row in listOf("s1_", "s2_", "s3_", "s4_", "s5_", "s8_", "s9_")) {
            assertTrue("matrix row $row", names.any { it.startsWith(row) })
        }
        // D18: every 4xx save is read back; F6: destinations arrive in windows.
        for (status in listOf(400, 401, 403, 404, 422)) assertTrue("D18 $status", "s3_d18_http_${status}_save_reads_back" in names)
        assertTrue("D18 undo", "s4_d18_undo_rejected_reads_back" in names)
        assertTrue("I3 windows", "i3_destinations_arrive_in_windows" in names)
        // D24: the automatic checks, the notice, and Try again from each failed state.
        for (trace in listOf(
            "d24_lost_ack_resolved_on_resumed", "d24_uncertain_creation_continued_on_resumed",
            "d24_offline_check_fails_then_resolves_on_next_resumed", "d24_restored_save_settles_into_notice",
            "d24_refused_undo_couldnt_remove_and_save_opens_chooser", "d24_resumed_steps_each_unknown_once",
            "d24_open_unknown_outcome_shows_it_and_checks", "d24_repeated_failure_notifies_once",
            "d24_deleted_collection_settles_gone",
        )) assertTrue("D24 $trace", trace in names)
        for (port in listOf(
            "two_independent_saves_undo_only_second_delta", "cancel_before_submit_and_dismissed_reply_keeps_new_chooser",
            "committed_unknown_survives_reopen_and_presence_invents_no_undo", "failed_read_keeps_unknown_and_try_again_adds_only_after_absent_read",
            "unknown_undo_reads_absence_without_readding", "same_user_relogin_fences_pending_write_and_late_list",
            "corpus_change_fences_late_save", "policy_change_fences_late_save", "reverified_grant_new_epoch_drops_destination_reply",
            "undo_conflict_reads_back_and_never_becomes_save_retry", "session_change_drops_late_add",
            "newer_observed_revision_revokes_undo", "older_added_reply_cannot_regrant_stale_undo",
            "discovery_collection_is_not_a_destination", "observed_revisions_never_write",
        )) assertTrue("ported scenario $port", port in names)
    }

    // ----------------------------------------------------------------- decoding (events in)

    private fun JsonObject.text(key: String) = getValue(key).jsonPrimitive.content
    private fun JsonObject.nullableText(key: String) = get(key)?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
    private fun JsonObject.ulong(key: String) = getValue(key).jsonPrimitive.content.toULong()
    private fun JsonObject.bool(key: String) = getValue(key).jsonPrimitive.boolean
    private fun JsonObject.obj(key: String) = getValue(key).jsonObject
    private fun JsonObject.strings(key: String) = getValue(key).jsonArray.map { it.jsonPrimitive.content }

    /** serde's external tagging: a unit variant is a string, a data variant a one-key object. */
    private fun JsonElement.variant(): Pair<String, JsonObject> = when (this) {
        is JsonPrimitive -> content to JsonObject(emptyMap())
        is JsonObject -> entries.single().let { it.key to it.value.jsonObject }
        else -> error("not an enum: $this")
    }

    private fun now(json: JsonObject) = Now(monoUs = json.ulong("mono_us"), unixMs = json.getValue("unix_ms").jsonPrimitive.long)

    private fun authority(json: JsonObject) = Authority(
        account = json.text("account"), server = json.text("server"), epoch = json.ulong("epoch"), corpusRevision = json.ulong("corpus_revision"),
    )

    private fun media(json: JsonObject) = SaveMedia(SaveMediaKind.valueOf(json.text("kind").uppercase()), json.text("id"))

    private fun scope(json: JsonElement): MediaScope = json.variant().let { (tag, body) ->
        when (tag) {
            "all" -> MediaScope.All
            "kinds" -> MediaScope.Kinds(body.bool("movies"), body.bool("series"))
            "library" -> MediaScope.Library(body.text("library"), body.bool("movies"), body.bool("series"))
            "items" -> MediaScope.Items(body.strings("item_keys"))
            else -> error(tag)
        }
    }

    private fun destination(json: JsonObject) = Destination(
        key = json.text("key"), title = json.text("title"), kindManual = json.bool("kind_manual"),
        sourceManual = json.bool("source_manual"), archived = json.bool("archived"), ownerUser = json.nullableText("owner_user"),
        `private` = json.bool("private"), userScope = json.bool("user_scope"), mediaScope = scope(json.getValue("media_scope")),
        revision = json.ulong("revision"),
    )

    private fun failure(json: JsonElement): SaveFailure = json.variant().let { (tag, body) ->
        when (tag) {
            "http" -> SaveFailure.Http(body.getValue("status").jsonPrimitive.int.toUShort())
            "network" -> SaveFailure.Network
            "invalid" -> SaveFailure.Invalid
            else -> error(tag)
        }
    }

    private fun result(json: JsonElement): SaveResult = json.variant().let { (tag, body) ->
        when (tag) {
            "destinations" -> SaveResult.Destinations(body.getValue("destinations").jsonArray.map { destination(it.jsonObject) }, body.bool("more"))
            "membership" -> SaveResult.Membership(body.text("collection"), body.ulong("revision"), body.bool("present"))
            "added" -> body.obj("receipt").let { receipt ->
                SaveResult.Added(AddReceipt(receipt.text("collection"), receipt.getValue("items").jsonArray.map {
                    AddedItem(it.jsonObject.text("item_key"), AddStatus.valueOf(it.jsonObject.text("status").uppercase()))
                }, receipt.ulong("revision")))
            }
            "removed" -> body.obj("receipt").let { receipt ->
                SaveResult.Removed(RemoveReceipt(receipt.text("collection"), receipt.strings("removed"), receipt.strings("missing"), receipt.ulong("revision")))
            }
            "created" -> SaveResult.Created(body.text("request"), destination(body.obj("destination")))
            "failed" -> SaveResult.Failed(failure(body.getValue("failure")))
            else -> error(tag)
        }
    }

    private fun event(json: JsonElement): CollectionSaveEvent = json.variant().let { (tag, body) ->
        when (tag) {
            "bind" -> CollectionSaveEvent.Bind(body["binding"]?.takeUnless { it is JsonNull }?.jsonObject?.let {
                SaveBinding(authority(it.obj("authority")), it.bool("admin"))
            })
            "open" -> CollectionSaveEvent.Open(media(body.obj("media")), body.nullableText("title"), body.nullableText("library"))
            "reopen" -> CollectionSaveEvent.Reopen(body.ulong("op"))
            "dismiss" -> CollectionSaveEvent.Dismiss(body.ulong("layer"))
            "choose" -> CollectionSaveEvent.Choose(body.ulong("layer"), body.text("destination"))
            "name_changed" -> CollectionSaveEvent.NameChanged(body.ulong("layer"), body.text("name"))
            "create_and_save" -> CollectionSaveEvent.CreateAndSave(body.ulong("layer"), body.text("request"))
            "activate" -> CollectionSaveEvent.Activate(body.ulong("layer"), SaveActionKind.valueOf(body.text("action").uppercase()))
            "observed_revision" -> CollectionSaveEvent.ObservedRevision(body.text("collection"), body.ulong("revision"))
            "restored" -> CollectionSaveEvent.Restored(body.text("slot"),
                body.getValue("bytes").jsonArray.map { it.jsonPrimitive.int.toByte() }.toByteArray())
            "resumed" -> CollectionSaveEvent.Resumed
            "notice_shown" -> CollectionSaveEvent.NoticeShown(body.ulong("op"))
            "effect" -> CollectionSaveEvent.Effect(body.ulong("op"), result(body.getValue("result")))
            else -> error(tag)
        }
    }

    // ------------------------------------------------- encoding (binding values back to serde JSON)

    private fun snake(name: String) = name.replace(Regex("([a-z0-9])([A-Z])"), "$1_$2").lowercase()

    /**
     * serde's JSON for any lifted binding value: records become objects with snake_case keys,
     * enums become their snake_case name, sealed variants are externally tagged.
     */
    private fun encode(value: Any?): JsonElement = when (value) {
        null -> JsonNull
        is String -> JsonPrimitive(value)
        is Boolean -> JsonPrimitive(value)
        is ULong -> JsonPrimitive(value.toLong())
        is UInt -> JsonPrimitive(value.toLong())
        is UShort -> JsonPrimitive(value.toInt())
        is UByte -> JsonPrimitive(value.toInt())
        is Number -> JsonPrimitive(value)
        is ByteArray -> JsonArray(value.map { JsonPrimitive(it.toInt() and 0xff) })
        is List<*> -> JsonArray(value.map(::encode))
        is Enum<*> -> JsonPrimitive(value.name.lowercase())
        else -> {
            val type = value.javaClass
            val fields = type.declaredFields.filterNot { Modifier.isStatic(it.modifiers) || it.isSynthetic }
                .onEach { it.isAccessible = true }
                .associate { snake(it.name) to encode(it.get(value)) }
            val parent = type.superclass
            val variant = parent != null && parent != Any::class.java && type.enclosingClass == parent
            when {
                !variant -> JsonObject(fields)
                fields.isEmpty() -> JsonPrimitive(snake(type.simpleName))
                else -> JsonObject(mapOf(snake(type.simpleName) to JsonObject(fields)))
            }
        }
    }
}
