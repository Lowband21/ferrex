package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiEnvelope
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.decodeFromJsonElement
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import java.util.UUID
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

private const val ROOT = "/api/v1/story"
private const val MAX_JSON = 16 * 1024L
internal const val STORY_READ_SIZE = 512 * 1024L
internal const val STORY_QUERY_BYTES = 512
private val storyJson = Json { ignoreUnknownKeys = true; classDiscriminator = "kind"; encodeDefaults = true }
private val languageCode = Regex("[A-Za-z]{1,8}(-[A-Za-z0-9]{1,8})*")
private val unknownLanguages = setOf("und", "zxx", "mul", "mis", "unknown")
internal fun String?.storyLanguage() = this?.takeIf {
    it.length in 2..32 && it.matches(languageCode) && it.substringBefore('-').lowercase() !in unknownLanguages
}
private val jsonType = "application/json".toMediaType()

private fun unavailable(): IOException = IOException("Story unavailable")
internal class StoryCoverageRejected : IOException()
internal class StoryPreviewExpired : IOException()
private fun verify(valid: Boolean) { if (!valid) throw unavailable() }
internal fun validStoryId(id: String): Boolean = id.length == 36 &&
    id != "00000000-0000-0000-0000-000000000000" &&
    runCatching { UUID.fromString(id).toString().equals(id, ignoreCase = true) }.getOrDefault(false)

@Serializable
internal class StorySource(
    @SerialName("file_id") val file: String,
    val revision: String,
    val enabled: Boolean,
    @SerialName("can_manage") val canManage: Boolean = false,
    @SerialName("file_revision") val fileRevision: String? = null,
    @SerialName("pause_context") val pauseContext: Boolean = false,
    val tools: Boolean = false,
)

@Serializable
internal class StoryMoment(
    @SerialName("until_ms") val until: Long,
    @SerialName("source_ms") val source: Long,
    val season: Int? = null,
    val episode: Int? = null,
) {
    fun validAfter(previous: Long) = until > previous && source in 0..604_800_000 &&
        (season == null && episode == null ||
            season != null && episode != null && season in 0..32_767 && episode in 0..32_767)
}

@Serializable
internal class StoryReel(
    val id: String,
    val bytes: Long,
    @SerialName("duration_ms") val duration: Long,
    val clips: Int,
    @SerialName("next_offset") val next: Int? = null,
    val moments: List<StoryMoment> = emptyList(),
) {
    fun valid(offset: Int) = validStoryId(id) && bytes in 1..48L * 1024 * 1024 &&
        duration in 1..90_000 && clips in 1..12 && (next == null || next in (offset + 1)..16_000) &&
        (moments.isEmpty() || moments.size == clips && moments.last().until == duration &&
            moments.indices.all { i -> moments[i].validAfter(if (i == 0) 0 else moments[i - 1].until) })

    fun momentAt(elapsed: Long): StoryMoment? =
        if (elapsed in 0 until duration) moments.firstOrNull { elapsed < it.until } else null

    /** Times here belong solely to the short replay, never the source. */
    fun sceneTarget(elapsed: Long, decoderDuration: Long, next: Boolean): Long? {
        if (moments.isEmpty() || !valid(0) || elapsed < 0 || decoderDuration <= 0) return null
        val limit = minOf(duration, decoderDuration)
        val at = elapsed.coerceAtMost(limit - 1)
        val current = moments.indexOfFirst { at < it.until }
        val target = if (next) current + 1 else (current - 1).coerceAtLeast(0)
        if (target !in moments.indices) return null
        val start = if (target == 0) 0L else moments[target - 1].until
        return start.takeIf { it in 0 until limit }
    }
}

internal enum class StoryMode(val wire: String) {
    Callback("callback"), Recap("recap"), Thread("thread"), Recent("recent"), MovieSoFar("movie_so_far");
    val shared get() = this == Callback || this == Recap
}

@Serializable private class Settings(val enabled: Boolean)
@Serializable
internal class StoryPreviewReply(
    val reel: StoryReel? = null,
    private val reason: String? = null,
    private val suggestions: JsonElement? = null,
) {
    // Optional advice must never invalidate a playable reel or replace an
    // unrelated empty result, even if its shape is unknown to this client.
    fun callbackChoices(mode: StoryMode): List<String>? {
        if (mode != StoryMode.Callback || reel != null || reason != "no_match") return null
        val offered = suggestions ?: return null
        return runCatching { storyJson.decodeFromJsonElement<ThreadList>(offered).checked(1..3) }.getOrNull()
    }

    /** Only these local messages are suitable for display. An older
     * server can return an empty result without explaining the reason. */
    fun emptyExchange(): String = when (reason) {
        "no_text_track" -> "Captioned replay needs text subtitles. Try a version of this video with a text subtitle track."
        "dialogue_disabled" -> "Subtitle reading is off on this server. Use rewind or ask your server operator to enable it."
        "subtitle_unavailable" -> "No captions match your selected language. Choose another subtitle language or use rewind."
        "no_dialogue" -> "No timed dialogue is available for this part."
        "no_recent_line" -> "Try again just after someone finishes speaking."
        "audio_unavailable" -> "The replay couldn’t keep your audio language."
        else -> "Couldn’t find a complete exchange at this point."
    }

    fun emptyMessage(mode: StoryMode): String = when (reason) {
        "no_coverage" -> "Watch part of a video with Story on first, then try again."
        "no_dialogue" -> "No timed lines were found in the parts you’ve watched. Try Catch me up."
        "no_recent_line" -> "Play through the line, then try again within 15 seconds."
        "audio_unavailable" -> "Story couldn’t match your audio language in every clip. Choose another audio track to try again."
        else -> when (mode) {
            StoryMode.Callback -> "No earlier match for the last few lines."
            StoryMode.Recap -> "No played scenes to revisit yet."
            StoryMode.Recent -> "Play a few seconds without seeking, then pause."
            StoryMode.MovieSoFar -> "Couldn’t make this recap. Try playing a little more."
            StoryMode.Thread -> "No matching dialogue in the parts you’ve watched."
        }
    }
}
@Serializable internal class ThreadList(val phrases: List<String>) {
    fun checked(count: IntRange) = phrases.takeIf {
        it.size in count && it.distinct().size == it.size && it.all { phrase ->
            phrase.isNotBlank() && phrase.encodeToByteArray().size <= 96 && phrase.safeStoryText()
        }
    }
}
@Serializable private class EditList(val edits: List<SavedStoryEdit>)
@Serializable private class PlayWindow(
    @SerialName("start_ms") val at: Long,
    @SerialName("include_unseen") val includeUnseen: Boolean,
    @SerialName("expected_revision") val revision: Long,
    @SerialName("audio_language") val audio: String? = null,
    val language: String? = null,
)
@Serializable private class EditCheckpoint(
    @SerialName("expected_revision") val revision: Long,
    @SerialName("reel_id") val reel: String,
    @SerialName("position_ms") val position: Long,
)
@Serializable private class Coverage(
    @SerialName("file_id") val file: String, val revision: String, val spans: List<StoryInterval>,
)
@Serializable private class Preview(
    @SerialName("file_id") val file: String,
    val revision: String,
    @SerialName("position_ms") val position: Long,
    val mode: String,
    val query: String?,
    val offset: Int,
    val language: String?,
    @SerialName("audio_language") val audio: String? = null,
    @SerialName("include_earlier") val includeEarlier: Boolean = false,
)

/** Separate calls from watch progress and ticket renewal. Only this
 * credential-bound connection knows the server path for a replay. */
internal class StoryConnection(
    private val server: String,
    private val file: String,
    val current: () -> Boolean,
    private val client: () -> OkHttpClient?,
) {
    init { require(validStoryId(file)) }
    @Volatile private var management = false

    private fun call(request: Request, seconds: Long): Call {
        verify(current())
        val dispatched = AtomicBoolean()
        return (client() ?: throw unavailable()).newBuilder()
            .callTimeout(seconds, TimeUnit.SECONDS)
            .readTimeout(seconds, TimeUnit.SECONDS)
            .followRedirects(false).followSslRedirects(false).retryOnConnectionFailure(false)
            .addNetworkInterceptor { chain ->
                verify(dispatched.compareAndSet(false, true) && current())
                chain.proceed(chain.request())
            }
            .build().newCall(request)
    }

    private fun request(path: String, method: String, body: String?): Call {
        verify(body == null || body.encodeToByteArray().size <= STORY_DOCUMENT_BYTES + MAX_JSON)
        val request = Request.Builder().url("$server$ROOT/$path")
            .header("Accept", if (path == "still") "image/jpeg" else "application/json")
            .header("Cache-Control", "no-cache, no-store")
            .method(method, body?.toRequestBody(jsonType)).build()
        val timeout = when {
            path == "together" -> 4L
            path == "exchange" -> 45L
            // Match the server budget for hashing both copies and comparing
            // picture and sound. Closing the editor still cancels the call.
            path == "edits/align" -> 4_200L
            path == "context" || path == "preview" || path == "threads" || path.endsWith("/window") -> 150L
            method == "POST" && path.startsWith("edits") -> 600L
            else -> 15L
        }
        return call(request, timeout)
    }

    // The network operation itself is cancelled when the overlay leaves.
    // Never include private response text, credentials or a query in an error.
    private suspend fun receive(path: String, method: String, body: String?, limit: Long): ByteArray {
        val call = request(path, method, body)
        return suspendCancellableCoroutine { continuation ->
            continuation.invokeOnCancellation { call.cancel() }
            call.enqueue(object : Callback {
                override fun onFailure(call: Call, e: IOException) {
                    continuation.resumeWithException(unavailable())
                }
                override fun onResponse(call: Call, response: Response) {
                    val bytes = try {
                        response.use {
                            if (path == "coverage" && it.code in listOf(401, 403, 404, 409, 410)) {
                                throw StoryCoverageRejected()
                            }
                            if ((path == "places" || path == "still" || path == "recover") &&
                                it.code in listOf(401, 403, 404, 409, 410, 412)) throw StoryPreviewExpired()
                            verify(it.code == 200 && current())
                            if (path == "still") verify(it.header("Content-Type") == "image/jpeg")
                            it.bounded(limit)
                        }
                    } catch (problem: Exception) {
                        continuation.resumeWithException(if (problem is StoryCoverageRejected || problem is StoryPreviewExpired) problem else unavailable())
                        return
                    }
                    continuation.resume(bytes)
                }
            })
        }
    }

    private suspend inline fun <reified T> json(
        path: String, method: String = "GET", body: String? = null, limit: Long = MAX_JSON,
    ): T {
        val bytes = receive(path, method, body, limit)
        verify(current())
        val envelope = try { storyJson.decodeFromString<ApiEnvelope<T>>(bytes.decodeToString(throwOnInvalidSequence = true)) }
            catch (_: Exception) { throw unavailable() }
        verify(envelope.status == "success" && envelope.error == null)
        return envelope.data ?: throw unavailable()
    }

    suspend fun source(): StorySource {
        management = false
        return json<StorySource>("source/$file").also {
            verify(it.file.equals(file, ignoreCase = true) && it.revision.isNotBlank() && it.revision.length <= 512)
            management = it.canManage
        }
    }

    suspend fun exchange(source: StorySource, from: Long, position: Long, language: String?, audioLanguage: String?): StoryPreviewReply {
        verify(source.tools && source.file.equals(file, ignoreCase = true) &&
            from >= 0 && position in 1..StoryPlace.MAX_POSITION && position - from in 1..30_000)
        val body = StoryExchangeRequest(file, source.revision, from, position,
            language.storyLanguage(), audioLanguage.storyLanguage())
        val reply = json<StoryPreviewReply>("exchange", "POST", storyJson.encodeToString(body))
        reply.reel?.let { reel ->
            val moment = reel.moments.singleOrNull() ?: throw unavailable()
            verify(reel.valid(0) && reel.clips == 1 && reel.next == null &&
                moment.source in from until position && reel.duration <= position - moment.source)
        }
        return reply
    }

    suspend fun places(limit: Long?, language: String? = null): StoryPlaces {
        verify(limit == null || limit in 1..StoryPlace.MAX_POSITION)
        val body = StoryPlacesRequest(file, limit, language.storyLanguage())
        return json<StoryPlaces>("places", "POST", storyJson.encodeToString(body), 64 * 1024L)
            .also { verify(it.valid(file, limit)) }
    }

    suspend fun still(place: StoryPlace): ByteArray {
        verify(place.valid() && place.file.equals(file, ignoreCase = true))
        return receive("still", "POST", storyJson.encodeToString(place), STORY_READ_SIZE)
            .also { verify(it.isNotEmpty() && current()) }
    }

    suspend fun anchor(): StoryPlace? = json<StoryAnchor>("anchor/$file").anchor?.also { verify(it.valid()) }

    suspend fun markInput(source: StorySource, position: Long) {
        verify(source.tools && source.enabled && source.file.equals(file, ignoreCase = true) &&
            position in 0 until StoryPlace.MAX_POSITION)
        val body = StoryAnchorRequest(file, source.revision, position)
        val result = json<StoryAnchor>("anchor", "POST", storyJson.encodeToString(body)).anchor ?: throw unavailable()
        verify(result.valid() && result.file.equals(file, ignoreCase = true) && result.at == position &&
            (source.fileRevision == null || result.edition == source.fileRevision))
    }

    suspend fun recover(place: StoryPlace) {
        verify(place.valid() && place.file.equals(file, ignoreCase = true))
        val result = json<StoryPlace>("recover", "POST", storyJson.encodeToString(place))
        verify(result.file.equals(file, ignoreCase = true) && result.edition == place.edition &&
            result.at == place.at && current())
    }

    suspend fun setEnabled(enabled: Boolean) {
        verify(management)
        val result = json<Settings>("settings", "PUT", storyJson.encodeToString(Settings(enabled)))
        verify(result.enabled == enabled)
    }

    private fun coverage(source: StorySource, spans: List<StoryInterval>): String {
        verify(source.enabled && source.file.equals(file, ignoreCase = true) &&
            spans.size in 1..32 && spans.all { it.start >= 0 && it.end > it.start && it.end - it.start in 100..120_000 })
        return storyJson.encodeToString(Coverage(file, source.revision, spans))
    }

    suspend fun report(source: StorySource, spans: List<StoryInterval>) {
        val saved = json<StorySource>("coverage", "POST", coverage(source, spans))
        if (!saved.canManage) management = false
        if (!saved.enabled || saved.file != source.file || saved.revision != source.revision ||
            saved.fileRevision != null && source.fileRevision != null && saved.fileRevision != source.fileRevision ||
            saved.canManage != source.canManage
        ) throw StoryCoverageRejected()
    }

    private fun verifyContext(source: StorySource, includeEarlier: Boolean) {
        verify(source.enabled && source.pauseContext && source.file.equals(file, ignoreCase = true))
        verify(!includeEarlier || management && source.canManage)
    }

    suspend fun context(source: StorySource, position: Long, language: String?, audioLanguage: String?,
        includeEarlier: Boolean): StoryContext {
        verifyContext(source, includeEarlier)
        verify(position >= 0)
        val body = Preview(file, source.revision, position, "callback", null, 0,
            language.storyLanguage(), audioLanguage.storyLanguage(), includeEarlier)
        return json<StoryContext>("context", "POST", Json.encodeToString(body)).also {
            verify(it.valid(position, includeEarlier, management && source.canManage))
        }
    }

    suspend fun preview(
        source: StorySource, position: Long, mode: StoryMode, query: String?, offset: Int, language: String?,
        audioLanguage: String? = null, includeEarlier: Boolean = false,
    ): StoryPreviewReply {
        if (includeEarlier || mode == StoryMode.MovieSoFar || mode == StoryMode.Recent) {
            verifyContext(source, includeEarlier || mode == StoryMode.MovieSoFar)
            verify(mode != StoryMode.MovieSoFar || (position > 0 && !includeEarlier))
            verify(mode != StoryMode.Recent || !includeEarlier)
        }
        verify(source.enabled && source.file.equals(file, ignoreCase = true) && position >= 0 &&
            offset in 0..16_000 && (mode == StoryMode.Thread || (query == null && offset == 0)) &&
            (query == null || query.encodeToByteArray().size <= STORY_QUERY_BYTES))
        val body = Preview(file, source.revision, position, mode.wire, query, offset,
            language.storyLanguage(), audioLanguage.storyLanguage(), includeEarlier)
        val reply = json<StoryPreviewReply>("preview", "POST", Json.encodeToString(body))
        reply.reel?.let {
            verify(it.valid(offset) && (it.next == null || mode == StoryMode.Thread))
        }
        return reply
    }

    suspend fun threads(source: StorySource, position: Long, language: String?, audioLanguage: String?,
        includeEarlier: Boolean = false): List<String> {
        if (includeEarlier) verifyContext(source, true)
        verify(source.enabled && source.file.equals(file, ignoreCase = true) && position >= 0)
        val body = Preview(file, source.revision, position, "thread", null, 0,
            language.storyLanguage(), audioLanguage.storyLanguage(), includeEarlier)
        return json<ThreadList>("threads", "POST", Json.encodeToString(body)).checked(0..6) ?: throw unavailable()
    }

    suspend fun saved(all: Boolean = false): List<SavedStoryEdit> {
        verify(management)
        val items = json<EditList>(if (all) "edits" else "edits?file_id=$file").edits
        verify(items.size <= 32 && items.all { it.valid() } && items.distinctBy { it.id }.size == items.size)
        return items
    }

    suspend fun scenes(item: SavedStoryEdit): DraftBody {
        verify(management && item.valid() && item.duration > 0)
        return json<DraftBody>("edits/${item.id}/scenes", limit = STORY_DOCUMENT_BYTES + MAX_JSON)
            .also { verify(it.isCut(item.duration)) }
    }

    suspend fun replayScenes(id: String, duration: Long, clips: Int): DraftBody {
        verify(management && validStoryId(id) && duration in 1..90_000 && clips in 1..12)
        return json<DraftBody>("edits/from-replay/$id").also {
            verify(it.isCut(duration) && it.instructions.order.size == clips)
        }
    }

    suspend fun join(room: StoryRoom, source: StorySource, at: Long, mode: StoryMode): StoryShared {
        verify(source.enabled && source.file == file && room.matches(file, at) && mode.shared)
        val body = StoryJoin(room.room, room.revision, file, source.revision, at, mode.wire)
        return json("together", "POST", storyJson.encodeToString(body))
    }

    suspend fun vote(id: String, ready: Boolean): StoryShared {
        verify(validStoryId(id))
        val body = StoryVote(if (ready) "ready" else "poll", id)
        return json("together", "POST", storyJson.encodeToString(body))
    }

    /** Also runs on disposal, when the Compose scope is already cancelled.
     * Do not retry under another login. The server expires lost heartbeats. */
    fun leave(id: String) {
        if (!validStoryId(id) || !current()) return
        postOnExit("together", Json.encodeToString(StoryVote("leave", id)))
    }

    /** This is the final batch, not a second observation loop. The request
     * retains the old file revision, login and grant, never the player. */
    fun finishReport(source: StorySource, spans: List<StoryInterval>) {
        if (!current() || spans.isEmpty()) return
        postOnExit("coverage", coverage(source, spans))
    }

    private fun postOnExit(path: String, body: String) {
        try {
            request(path, "POST", body).enqueue(object : Callback {
                override fun onFailure(call: Call, e: IOException) = Unit
                override fun onResponse(call: Call, response: Response) = response.close()
            })
        } catch (_: Exception) { }
    }

    private fun binding(source: StorySource): StoryBinding {
        verify(management && source.canManage && source.enabled && source.file.equals(file, ignoreCase = true))
        return StoryBinding(source.file, source.revision)
    }

    suspend fun draft(
        source: StorySource, instructions: StoryInstructions, additional: List<StoryBinding> = emptyList(),
    ): StoryReview {
        val refs = listOf(binding(source)) + additional
        verify(refs.size <= 64 && refs.all { it.valid() } && refs.distinctBy { it.file.lowercase() }.size == refs.size)
        val draft = storyJson.encodeToString(DraftBody(refs, instructions))
        val manifest = json<StoryManifest>("edits/draft", "POST", draft, STORY_DOCUMENT_BYTES + MAX_JSON)
        manifest.portable()
        verify(manifest.editions.size == refs.size && manifest.instructions == instructions)
        return StoryReview(manifest, refs)
    }

    private suspend fun manifest(item: SavedStoryEdit): StoryManifest {
        verify(management && item.valid())
        val result = json<StoryManifest>("edits/${item.id}", limit = STORY_DOCUMENT_BYTES + MAX_JSON)
        verify(result.duration() == item.duration && result.instructions.links.size == item.links)
        return result
    }

    suspend fun export(item: SavedStoryEdit): ByteArray = manifest(item).portable()

    suspend fun sceneStarts(item: SavedStoryEdit): List<StorySceneStart> {
        verify(item.duration > 0)
        val edit = manifest(item)
        val (scenes, order) = edit.instructions
        var offset = 0L
        return order.mapIndexed { index, sceneIndex ->
            val scene = scenes[sceneIndex]
            val episode = edit.editions[scene.source].work as? StoryWork.Episode
            val row = StorySceneStart(index + 1, offset, episode?.season, episode?.episode)
            offset += scene.length
            row
        }
    }

    suspend fun inspect(source: StorySource, manifest: StoryManifest): StoryReview {
        val local = binding(source)
        manifest.portable()
        val files = if (manifest.editions.size == 1) listOf(local.file) else emptyList()
        val request = storyJson.encodeToString(InspectBody(manifest, files))
        return StoryReview.inspect(manifest, local, json<StoryMatches>("edits/inspect", "POST", request))
    }

    suspend fun compare(source: StorySource, original: StoryManifest): StoryReview {
        val target = binding(source)
        verify(original.comparable)
        original.portable()
        val request = storyJson.encodeToString(CompareBody(original, 0, target))
        val result = json<StoryProposal>("edits/align", "POST", request, STORY_DOCUMENT_BYTES + 64 * 1024L)
        return result.review(original, target)
    }

    suspend fun save(source: StorySource, reviewed: StoryReview, name: String): SavedStoryEdit {
        verify(binding(source) in reviewed.bindings && reviewed.reviewed && validEditName(name) &&
            reviewed.bindings.size == reviewed.manifest.editions.size)
        val manifest = reviewed.manifest
        manifest.portable()
        val body = storyJson.encodeToString(SaveBody(name, manifest, reviewed.bindings))
        val saved = json<SavedStoryEdit>("edits", "POST", body)
        verify(saved.valid() && saved.name == name && saved.duration == manifest.duration() &&
            saved.links == manifest.instructions.links.size)
        return saved
    }

    suspend fun remove(item: SavedStoryEdit) {
        verify(management && item.valid())
        verify(json<String>("edits/${item.id}", "DELETE") == item.id)
    }

    /** The separate full-edit action is the only caller allowed to request
     * unseen material. Protected previews never send this field. */
    suspend fun window(
        edit: SavedStoryEdit, revision: Long, at: Long, language: String? = null, audioLanguage: String? = null,
    ): StoryWindow {
        verify(management && edit.valid() && revision >= edit.revision && at in 0 until edit.duration)
        val body = PlayWindow(at, true, revision, audioLanguage.storyLanguage(), language.storyLanguage())
        val page = json<StoryWindow>("edits/${edit.id}/window", "POST", Json.encodeToString(body))
        verify(page.valid(edit, at))
        return page
    }

    suspend fun checkpoint(edit: SavedStoryEdit, revision: Long, page: StoryWindow, at: Long): Long {
        verify(management && page.valid(edit, page.start) && at in page.start..page.end &&
            revision >= edit.revision && revision < Long.MAX_VALUE)
        val body = EditCheckpoint(revision, page.reel.id, at)
        val written = json<Long>("edits/${edit.id}/checkpoint", "PUT", storyJson.encodeToString(body))
        verify(written == revision + 1)
        return written
    }

    fun open(reel: StoryReel): StoryReader {
        verify(current() && reel.valid(0))
        return StoryReader(reel, current) { first, last ->
            val request = Request.Builder().url("$server$ROOT/reels/${reel.id}")
                .header("Accept", "video/mp4")
                .header("Accept-Encoding", "identity")
                .header("Range", "bytes=$first-$last")
                .build()
            call(request, if (first == last) 5 else 15)
        }
    }
}

private fun Response.bounded(limit: Long): ByteArray {
    val body = body ?: throw unavailable()
    verify(body.contentLength() <= limit)
    val source = body.source()
    verify(!source.request(limit + 1))
    return source.readByteArray()
}

/** ExoPlayer's loader and the periodic authorization probe can overlap.
 * Retiring a replay interrupts both without affecting ordinary playback. */
internal class StoryReader(
    val reel: StoryReel,
    private val authorized: () -> Boolean,
    private val call: (Long, Long) -> Call,
) : AutoCloseable {
    private val active = mutableSetOf<Call>()
    private var opening: ByteArray? = null
    @Volatile private var closed = false
    fun current() = !closed && authorized()

    /** Only the first bounded range of the next edit window. It cannot
     * be consumed without a fresh authorization check on the new lease. */
    fun prime() {
        if (reel.bytes < 2) return
        val bytes = range(0, minOf(reel.bytes, STORY_READ_SIZE) - 1)
        synchronized(active) { if (current()) opening = bytes }
    }

    fun range(first: Long, last: Long): ByteArray {
        verify(current() && first in 0..last && last < reel.bytes && last - first < STORY_READ_SIZE)
        if (first == 0L && last > 0) {
            val block = synchronized(active) { opening.also { opening = null } }
            if (block != null && block.size.toLong() == last + 1) {
                // A different episode may have been revoked during the
                // previous window. Probe it before releasing any bytes.
                if (range(0, 0).single() != block.first() || !current()) {
                    close()
                    throw unavailable()
                }
                return block
            }
        }
        val pending = call(first, last)
        synchronized(active) {
            verify(current())
            active.add(pending)
        }
        try {
            val bytes = pending.execute().use { response ->
                val size = last - first + 1
                val h = response.headers
                verify(response.code == 206 &&
                    h.values("Content-Type") == listOf("video/mp4") &&
                    h.values("Content-Range") == listOf("bytes $first-$last/${reel.bytes}") &&
                    h.values("Content-Length") == listOf(size.toString()) &&
                    h.values("Content-Encoding").let { it.isEmpty() || it == listOf("identity") })
                response.bounded(size).also { verify(it.size.toLong() == size) }
            }
            verify(current())
            return bytes
        } catch (_: Exception) {
            // Media3 can retry a failed progressive load. A rejected or
            // malformed slice retires the whole lease, including cached data.
            close()
            throw unavailable()
        } finally {
            synchronized(active) { active.remove(pending) }
        }
    }

    override fun close() {
        val calls = synchronized(active) {
            closed = true
            opening = null
            active.toList()
        }
        calls.forEach(Call::cancel)
    }
}
