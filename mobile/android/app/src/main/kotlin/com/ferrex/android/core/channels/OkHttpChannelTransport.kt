package com.ferrex.android.core.channels

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ferrexTransport
import com.ferrex.android.core.api.unanswered
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.connectivity.ContentId
import com.ferrex.connectivity.ContentKind
import com.ferrex.connectivity.FeatureGrant
import com.ferrex.connectivity.FeatureMethod
import com.ferrex.connectivity.ProgrammeReference
import com.ferrex.connectivity.ReferenceRequestHandle

import kotlinx.coroutines.*
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.io.EOFException
import java.io.InterruptedIOException
import java.net.ConnectException
import java.net.InetSocketAddress
import java.net.ProtocolException
import java.net.Proxy
import java.net.SocketException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.net.ssl.SSLException
import kotlin.coroutines.resume

/** Dedicated client: no application authenticator, redirects, cache or implicit retry. */
internal class OkHttpChannelTransport(
    private val capture: (ChannelBinding) -> ChannelCredentials?,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val connectionPool: ConnectionPool = ConnectionPool(),
) : ChannelTransport {
    private val client = OkHttpClient.Builder().ferrexTransport().authenticator(Authenticator.NONE).proxyAuthenticator(Authenticator.NONE)
        .followRedirects(false).followSslRedirects(false).retryOnConnectionFailure(false).callTimeout(10, TimeUnit.SECONDS)
        .connectionPool(connectionPool).build()
    override suspend fun beginDirectoryReadVisit() = withContext(io) {
        // Closing an idle TLS socket can write close_notify. Keep it off the UI thread,
        // and finish before the admitted read; active calls/commands remain connected.
        connectionPool.evictAll()
    }
    override suspend fun capabilities(binding: ChannelBinding) = execute<ChannelCapabilities>(binding, "/api/v1/channels/capabilities")
    override suspend fun standardDesktopCapabilities(binding: ChannelBinding): ChannelResult<StandardDesktopChannelsCapabilityV1?> {
        val result = execute<JsonObject>(binding, "/api/v1/channels/standard-desktop/capabilities?version=1")
        return standardV1(result) { value ->
            val presets = value["presets"]?.jsonArray ?: error("Missing preset descriptors")
            val known = presets.filter { value -> value.jsonObject["preset"]?.jsonPrimitive?.content.let { it == null || it in setOf("following", "favorite_reruns") } }
            channelRequestJson.decodeFromJsonElement<StandardDesktopChannelsCapabilityV1>(JsonObject(value + ("presets" to JsonArray(known)))).also {
                require(it.presets.size <= 2 && it.presets.map { p -> p.preset }.distinct().size == it.presets.size)
            }
        }
    }
    override suspend fun activity(binding: ChannelBinding, channelId: String, cursor: String?,
        negotiation: ChannelNegotiation): ChannelResult<ChannelActivityPage?> {
        if (!negotiation.personal || !negotiation.collection || !validId(channelId) || !validChannelCursor(cursor))
            return channelLocalFailure("channel_request_invalid")
        val path = channelPage("/api/v1/channels/$channelId/activity", cursor, negotiation)
        return standardV1(execute<JsonObject>(binding, path)) { value ->
            channelRequestJson.decodeFromJsonElement<ChannelActivityPage>(value).also {
                require(it.channel_id == channelId && it.items.size <= 20 && validChannelCursor(it.next_cursor))
                require(it.items.distinctBy { event -> event.event_id }.size == it.items.size)
                it.items.forEach(ChannelActivityEvent::validate)
            }
        }
    }

    override suspend fun savedEpisodes(binding: ChannelBinding, channelId: String, cursor: String?,
        negotiation: ChannelNegotiation): ChannelResult<SavedEpisodePage?> {
        if (!negotiation.personal || !negotiation.collection || !validId(channelId) || !validChannelCursor(cursor))
            return channelLocalFailure("channel_request_invalid")
        val path = channelPage("/api/v1/channels/$channelId/independent-selections", cursor, negotiation)
        return standardV1(execute<JsonObject>(binding, path)) { value ->
            channelRequestJson.decodeFromJsonElement<SavedEpisodePage>(value).also {
                require(it.channel_id == channelId && it.definition_revision > 0 && it.items.size <= 20 && validChannelCursor(it.next_cursor))
                validateEpisodeChoices(binding, it.items)
            }
        }
    }

    private fun channelPage(path: String, cursor: String?, negotiation: ChannelNegotiation): String {
        val next = cursor?.let { "&cursor=" + java.net.URLEncoder.encode(it, "UTF-8") }.orEmpty()
        return negotiated("$path?version=1&limit=20$next", negotiation)
    }

    override suspend fun episodePreview(binding: ChannelBinding, request: EpisodePreviewRequest,
        negotiation: ChannelNegotiation): ChannelResult<EpisodePreviewResponse?> {
        if (!negotiation.personal || !negotiation.collection || request.version != 1 || request.edits.size > 50 ||
            request.edits.any { it.series_id.kind != "series" || !validId(it.series_id.id) || it.expected_selection_revision < 0 })
            return channelLocalFailure("channel_request_invalid")
        val path = negotiated("/api/v1/channels/selection-preview?version=1", negotiation)
        val response = execute<JsonObject>(binding, path, "POST", channelRequestJson.encodeToString(request))
        return standardV1(response) { value ->
            channelRequestJson.decodeFromJsonElement<EpisodePreviewResponse>(value).also {
                require(it.channel_id == request.preview.channel_id && it.expected_definition_revision == request.preview.expected_definition_revision)
                require(it.preview.channel_id == it.channel_id && it.preview.expected_definition_revision == it.expected_definition_revision)
                require(it.preview.draft == request.preview.draft && it.preview.content_hash.isNotEmpty())
                validateEpisodeChoices(binding, it.selections)
            }
        }
    }

    override suspend fun homeSummaries(binding: ChannelBinding, request: HomeChannelSummariesRequestV1,
        negotiation: ChannelNegotiation): ChannelResult<HomeChannelSummariesV1?> {
        if (!validHomeSummaryRequest(request)) return channelLocalFailure("channel_home_summary_request_invalid")
        if (!negotiation.personal || !negotiation.collection) return channelLocalFailure("channel_capability_unavailable")
        val result = execute<JsonObject>(binding, negotiated("/api/v1/channels/home-summaries", negotiation), "POST", channelRequestJson.encodeToString(request))
        return standardV1(result) { value -> channelRequestJson.decodeFromJsonElement<HomeChannelSummariesV1>(value).also { require(validHomeSummaries(request, it)) } }
    }
    private fun <T> standardV1(result: ChannelResult<JsonObject>, decode: (JsonObject) -> T): ChannelResult<T?> = when (result) {
        is ChannelResult.Failure -> if (result.error.httpStatus == 404) ChannelResult.Success(null) else result
        is ChannelResult.Success -> if (result.value["version"]?.let { it is JsonPrimitive && !it.isString && it.intOrNull == 1 } != true) ChannelResult.Success(null)
            else try { ChannelResult.Success(decode(result.value)) }
            catch (_: Exception) { ChannelResult.Failure(ChannelFailure("channel_home_response_invalid", null, ChannelDelivery.ReadOnly)) }
    }
    override suspend fun following(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<FollowingResponse> =
        if (negotiation.personal) execute(binding, negotiated("/api/v1/channels/following", negotiation))
        else ChannelResult.Failure(ChannelFailure("channel_personal_upgrade_required", null, ChannelDelivery.ReadOnly))
    override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>> =
        if (negotiation.personal) execute(binding, negotiated("/api/v1/channels", negotiation))
        else execute<List<FiniteChannelDefinition>>(binding, negotiated("/api/v1/channels", negotiation)).map { it.map(ChannelDocument::Finite) }
    override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation): ChannelResult<ChannelDocument> {
        if (!validId(channelId)) return channelLocalFailure("channel_request_invalid")
        val path = negotiated("/api/v1/channels/$channelId", negotiation)
        return if (negotiation.personal) execute(binding, path) else execute<FiniteChannelDefinition>(binding, path).map(ChannelDocument::Finite)
    }
    override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> {
        val path = negotiated("/api/v1/channel-mode", negotiation)
        return if (negotiation.personal) execute(binding, path)
        else execute<FiniteModeWire>(binding, path).map { ChannelModeResponse(it.mode, it.sessions.map(ChannelSessionDocument::Finite)) }
    }
    override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation): ChannelResult<ChannelSessionDocument> {
        if (!validId(channelId)) return channelLocalFailure("channel_request_invalid")
        val path = negotiated("/api/v1/channels/$channelId/session", negotiation)
        return if (negotiation.personal) execute(binding, path) else execute<FiniteChannelSession>(binding, path).map(ChannelSessionDocument::Finite)
    }
    override suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation, limit: Int): ChannelResult<ChannelForecast> {
        if (!negotiation.personal || limit !in 1..50 || !validId(channelId)) return channelLocalFailure("channel_capability_unavailable")
        return execute(binding, negotiated("/api/v1/channels/$channelId/forecast?limit=$limit", negotiation))
    }
    override suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest) = execute<FiniteChannelPreview>(binding,
        "/api/v1/channels/preview", "POST", channelRequestJson.encodeToString(request))
    override suspend fun collectionPreview(binding: ChannelBinding, request: CollectionPreviewRequest) = execute<FiniteChannelPreview>(binding,
        "/api/v1/channels/collection-preview?collection_source_version=1", "POST", channelRequestJson.encodeToString(request))
    override suspend fun personalPreview(binding: ChannelBinding, request: PersonalPreviewRequest, negotiation: ChannelNegotiation): ChannelResult<PersonalChannelPreview> {
        if (!negotiation.personal) return channelLocalFailure("channel_capability_unavailable")
        return execute(binding, negotiated("/api/v1/channels/personal-preview", negotiation), "POST", channelRequestJson.encodeToString(request))
    }
    override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> {
        try { mutation.validate(binding.deviceId) } catch (_: Exception) { return channelLocalFailure("channel_request_invalid", mutation) }
        val path = negotiated(mutation.endpoint, mutation.negotiation)
        return when (mutation.kind) {
            ChannelMutationKind.Follow -> execute<FollowChannelResponse>(binding, path, mutation.method, mutation.body, mutation).map(ChannelMutationValue::Follow)
            ChannelMutationKind.SaveFinite, ChannelMutationKind.SavePersonal, ChannelMutationKind.UpdateFinite, ChannelMutationKind.UpdatePersonal ->
                if (mutation.personalNegotiated) execute<ChannelDocument>(binding, path, mutation.method, mutation.body, mutation).map(ChannelMutationValue::Definition)
                else execute<FiniteChannelDefinition>(binding, path, mutation.method, mutation.body, mutation).map { ChannelMutationValue.Definition(ChannelDocument.Finite(it)) }
            ChannelMutationKind.FiniteCommand, ChannelMutationKind.PersonalCommand ->
                if (mutation.personalNegotiated) execute<ChannelCommandResponse>(binding, path, mutation.method, mutation.body, mutation).map(ChannelMutationValue::Command)
                else execute<FiniteCommandWire>(binding, path, mutation.method, mutation.body, mutation).map {
                    ChannelMutationValue.Command(ChannelCommandResponse(it.mode, it.session?.let(ChannelSessionDocument::Finite), it.directive?.let(ChannelDirective::Finite)))
                }
            ChannelMutationKind.Archive -> {
                if (mutation.archiveTarget == ChannelArchiveTarget.Personal || mutation.collectionNegotiated)
                    execute<ChannelArchiveReceipt>(binding, path, mutation.method, mutation.body, mutation).map(ChannelMutationValue::Archive)
                else execute<FiniteChannelDefinition>(binding, path, mutation.method, mutation.body, mutation).map(ChannelMutationValue::LegacyArchive)
            }
        }
    }
    /** Use the same captured credential, origin fence and cancellation as the
     * summary. Rust checks the grant and every item before exposing card art. */
    suspend fun programmeReferences(binding: ChannelBinding, ids: List<CollectionMediaId>): List<ProgrammeReference> {
        val grant = FeatureGrant(binding.route.identity.accountId, binding.route.identity.serverId,
            binding.policyRevision, binding.corpusRevision, binding.route.permittedLibraries.toList())
        val items = ids.map { ContentId(ContentKind.valueOf(it.kind.uppercase()), it.id) }
        return ReferenceRequestHandle(grant, java.util.UUID.randomUUID().toString(), items).use { batch ->
            val read = batch.request()
            require(read.readOnly && read.method == FeatureMethod.POST && read.query.isEmpty())
            val response = execute<ByteArray>(binding, read.path, "POST", requireNotNull(read.body).decodeToString(),
                readBytes = { body ->
                    val source = body.source()
                    source.request(read.maximumBytes.toLong() + 1)
                    require(source.buffer.size <= read.maximumBytes.toLong())
                    source.readByteArray()
                })
            if (response !is ChannelResult.Success) return@use emptyList()
            withContext(io) { batch.decodeProgrammes(200u, null, response.value) }
        }
    }

    private suspend inline fun <reified T> execute(binding: ChannelBinding, path: String, method: String = "GET", body: String? = null,
        mutation: ChannelMutation? = null, noinline readBytes: ((ResponseBody) -> T)? = null): ChannelResult<T> {
        val credentials = try { binding.validate(); capture(binding)?.takeIf { it.bearer.isNotBlank() && it.stillCurrent() } }
            catch (_: Exception) { null } ?: return channelLocalFailure("channel_authority_changed", mutation)
        val dispatched = AtomicBoolean(false)
        val connecting = AtomicBoolean(false)
        val acquired = AtomicBoolean(false)
        return withContext(io) {
            try {
                val origin = ServerConfig.transportUrl(binding.origin).toHttpUrl()
                val boundClient = client.newBuilder().eventListener(object : EventListener() {
                    override fun connectStart(call: Call, inetSocketAddress: InetSocketAddress, proxy: Proxy) { connecting.set(true) }
                    override fun connectionAcquired(call: Call, connection: Connection) { acquired.set(true) }
                    override fun requestHeadersStart(call: Call) { dispatched.set(true) }
                }).addNetworkInterceptor { chain ->
                    val target = chain.request().url
                    if (!credentials.stillCurrent() || target.scheme != origin.scheme || target.host != origin.host || target.port != origin.port ||
                        !target.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) throw ChannelAuthorityChanged()
                    chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
                        .also { credentials.answered(it.code) }
                }.build()
                val request = Request.Builder().url(origin.toString().trimEnd('/') + path).header("Accept", "application/json")
                    .method(method, body?.toRequestBody("application/json; charset=utf-8".toMediaType())).build()
                val call = boundClient.newCall(request)
                suspendCancellableCoroutine<ChannelResult<T>> { continuation ->
                    continuation.invokeOnCancellation { call.cancel() }
                    call.enqueue(object : Callback {
                        override fun onFailure(call: Call, e: IOException) {
                            val cause = channelTransportCause(e, call.isCanceled())
                            if (!call.isCanceled() && credentials.stillCurrent()) credentials.unanswered()
                            continuation.resume(channelFailure(mutation, dispatched,
                                if (cause == ChannelTransportCause.AuthorityChanged) "channel_authority_changed" else "channel_transport_unavailable",
                                transport = channelTransportFailure(path, cause, dispatched, connecting, acquired)))
                        }
                        override fun onResponse(call: Call, response: Response) {
                            val result: ChannelResult<T> = response.use { r ->
                                if (r.unanswered && credentials.stillCurrent()) {
                                    credentials.unanswered()
                                    return@use channelFailure(mutation, dispatched, "channel_transport_unavailable", r.code)
                                }
                                try {
                                    if (readBytes != null && r.isSuccessful) {
                                        require(mutation == null && r.code == 200)
                                        val value = readBytes(requireNotNull(r.body))
                                        return@use if (credentials.stillCurrent()) ChannelResult.Success(value)
                                            else channelFailure(null, dispatched, "channel_authority_changed", r.code)
                                    }
                                    val text = readBounded(r.body, if (r.isSuccessful) 2_097_152 else 8192)
                                    if (!credentials.stillCurrent()) channelFailure(mutation, dispatched, "channel_authority_changed", r.code)
                                    else {
                                        checkJsonDepth(text)
                                        val envelope = channelJson.parseToJsonElement(text).jsonObject
                                        if (!r.isSuccessful) {
                                            val error = envelope["error"] as? JsonObject
                                            val code = (error?.get("code") as? JsonPrimitive)?.contentOrNull
                                                ?.takeIf { it.matches(Regex("[a-z0-9_]{1,96}")) }
                                            val rejection = code != null && error?.get("delivery")?.jsonPrimitive?.contentOrNull == "rejected"
                                            val message = error?.get("message")?.jsonPrimitive?.contentOrNull?.take(1024)
                                            com.ferrex.android.core.diagnostics.DiagnosticLog.warn("FerrexChannel", "request_failed code=$code status=${r.code} delivery=${if (rejection) "rejected" else "uncertain"} message=$message")
                                            channelFailure(mutation, dispatched, code, r.code, rejection, message = message)
                                        } else {
                                            require(envelope["status"]?.jsonPrimitive?.content == "success")
                                            val data = envelope["data"]?.takeIf { it != JsonNull } ?: error("Missing channel data")
                                            ChannelResult.Success(channelJson.decodeFromJsonElement<T>(data))
                                        }
                                    }
                                } catch (_: Exception) { channelFailure(mutation, dispatched, "channel_response_invalid", r.code) }
                            }
                            continuation.resume(result)
                        }
                    })
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { channelFailure(mutation, dispatched, "channel_transport_unavailable",
                transport = channelTransportFailure(path, ChannelTransportCause.RequestSetup, dispatched, connecting, acquired)) }
        }
    }
}
private class ChannelAuthorityChanged : IOException()
private fun channelTransportCause(error: IOException, cancelled: Boolean): ChannelTransportCause {
    val causes = generateSequence(error as Throwable?) { it.cause }.take(4).toList()
    return when {
        causes.any { it is ChannelAuthorityChanged } -> ChannelTransportCause.AuthorityChanged
        causes.any { it is SocketTimeoutException } -> ChannelTransportCause.Timeout
        causes.any { it is InterruptedIOException } -> ChannelTransportCause.Interrupted
        cancelled -> ChannelTransportCause.Cancelled
        causes.any { it is UnknownHostException } -> ChannelTransportCause.NameResolution
        causes.any { it is ConnectException } -> ChannelTransportCause.Connect
        causes.any { it is EOFException } -> ChannelTransportCause.PeerClosed
        causes.any { it is SSLException } -> ChannelTransportCause.Tls
        causes.any { it is ProtocolException } -> ChannelTransportCause.Protocol
        causes.any { it is SocketException } -> ChannelTransportCause.Socket
        else -> ChannelTransportCause.Io
    }
}
private fun channelTransportFailure(path: String, cause: ChannelTransportCause, dispatched: AtomicBoolean,
    connecting: AtomicBoolean, acquired: AtomicBoolean) = ChannelTransportFailure(cause, when (path.substringBefore('?')) {
        "/api/v1/channels/capabilities" -> ChannelTransportRequest.Capabilities
        "/api/v1/channel-mode" -> ChannelTransportRequest.Mode
        "/api/v1/channels" -> ChannelTransportRequest.Directory
        else -> ChannelTransportRequest.Other
    }, dispatched.get(), when { !acquired.get() -> ChannelTransportConnection.None; connecting.get() -> ChannelTransportConnection.New; else -> ChannelTransportConnection.Reused })
private fun channelFailure(mutation: ChannelMutation?, dispatched: AtomicBoolean, code: String?, status: Int? = null, rejected: Boolean = false,
    transport: ChannelTransportFailure? = null, message: String? = null) =
    ChannelResult.Failure(ChannelFailure(code, status, if (mutation == null) ChannelDelivery.ReadOnly else if (rejected) ChannelDelivery.Rejected
        else if (dispatched.get()) ChannelDelivery.Uncertain else ChannelDelivery.NotDispatched, mutation?.operationId, transport, message))
private fun negotiated(path: String, negotiation: ChannelNegotiation) = path + if (negotiation.query.isEmpty()) "" else (if ('?' in path) "&" else "?") + negotiation.query
private fun validId(value: String) = runCatching { channelUuid(value) }.isSuccess
private inline fun <T, R> ChannelResult<T>.map(block: (T) -> R): ChannelResult<R> = when (this) {
    is ChannelResult.Success -> ChannelResult.Success(block(value)); is ChannelResult.Failure -> this
}
private fun readBounded(body: ResponseBody?, limit: Int): String {
    requireNotNull(body)
    val bytes = body.byteStream().use { input ->
        val out = java.io.ByteArrayOutputStream(); val buffer = ByteArray(8192)
        while (true) { val count = input.read(buffer); if (count < 0) break; require(out.size() + count <= limit); out.write(buffer, 0, count) }
        out.toByteArray()
    }
    return Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT).onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
}
private fun checkJsonDepth(text: String) {
    var depth = 0; var quoted = false; var escaped = false
    text.forEach { c ->
        if (quoted) { if (escaped) escaped = false else if (c == '\\') escaped = true else if (c == '"') quoted = false }
        else when (c) { '"' -> quoted = true; '{', '[' -> { depth++; require(depth <= 48) }; '}', ']' -> { depth--; require(depth >= 0) } }
    }
    require(!quoted && depth == 0)
}
@Serializable private data class FiniteModeWire(val mode: ChannelMode, val sessions: List<FiniteChannelSession>)
@Serializable private data class FiniteCommandWire(val mode: ChannelMode, val session: FiniteChannelSession? = null, val directive: FinitePlaybackTicket? = null)
