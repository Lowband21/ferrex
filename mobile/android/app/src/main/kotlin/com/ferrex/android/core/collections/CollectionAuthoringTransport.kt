package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.home.HomeJsonBounds
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

internal sealed interface CollectionAuthoringReply<out T> {
    data class Success<T>(val value: T) : CollectionAuthoringReply<T>
    data class Failure(val message: String) : CollectionAuthoringReply<Nothing>
    data object Unsupported : CollectionAuthoringReply<Nothing>
}
internal interface CollectionAuthoringTransport {
    fun isCurrent(binding: CollectionAuthoringBinding): Boolean
    suspend fun capabilities(binding: CollectionAuthoringBinding): CollectionAuthoringReply<CollectionAuthoringCapabilities>
    suspend fun preview(binding: CollectionAuthoringBinding, input: JsonObject): CollectionAuthoringReply<CollectionBrowsePreview>
    suspend fun definition(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionAuthoringDefinitionState>
    suspend fun members(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionEditableSnapshot>
    suspend fun submit(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt>
    suspend fun receipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt>
    suspend fun outcome(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult>
    suspend fun resolve(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult>
    suspend fun submitProposal(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> = CollectionAuthoringReply.Unsupported
    suspend fun proposalReceipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> = CollectionAuthoringReply.Unsupported
}

/** Mutations never follow redirects, retry transport, or capture a bearer outside current authority. */
internal class OkHttpCollectionAuthoringTransport(
    client: OkHttpClient,
    private val capture: (CollectionAuthoringBinding) -> CollectionAuthoringCredentials?,
) : CollectionAuthoringTransport {
    private val client = client.newBuilder().followRedirects(false).followSslRedirects(false)
        .authenticator(Authenticator.NONE).retryOnConnectionFailure(false).callTimeout(15, TimeUnit.SECONDS).build()
    override fun isCurrent(binding: CollectionAuthoringBinding) = capture(binding)?.stillCurrent?.invoke() == true
    override suspend fun capabilities(binding: CollectionAuthoringBinding) = execute<CollectionAuthoringCapabilities>(
        binding, "/api/v1/collections/authoring-capabilities", capability = true)
    override suspend fun preview(binding: CollectionAuthoringBinding, input: JsonObject) = execute<CollectionBrowsePreview>(
        binding, "/api/v1/collections/browse-preview", "POST", buildJsonObject { put("schema_version", 1); put("input", input) }.toString())
    override suspend fun definition(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionAuthoringDefinitionState> {
        authoringUuid(collectionId)
        // A visible system/provider collection need not expose private owner-only authoring.
        return execute(binding, "/api/v1/collections/$collectionId/authoring", unavailableIsUnsupported = true)
    }
    override suspend fun members(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionEditableSnapshot> {
        authoringUuid(collectionId)
        return execute(binding, "/api/v1/collections/$collectionId/authoring-members", maximum = 32 * 1024 * 1024)
    }
    override suspend fun submit(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> {
        require(command.protocol == CollectionAuthoringProtocol.BrowseEdit)
        command.validate()
        return execute(binding, command.endpoint, command.method, command.body)
    }
    override suspend fun receipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> {
        require(command.protocol == CollectionAuthoringProtocol.BrowseEdit)
        command.validate()
        return execute(binding, "/api/v1/collections/authoring-operations/${command.operation}")
    }
    override suspend fun outcome(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> {
        require(command.protocol == CollectionAuthoringProtocol.BrowseEdit)
        command.validate()
        return execute(binding, "/api/v1/collections/authoring-operations/${command.operation}/outcome")
    }
    override suspend fun resolve(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> {
        require(command.protocol == CollectionAuthoringProtocol.BrowseEdit)
        command.validate()
        val body = buildJsonObject {
            put("schema_version", 1); put("expected_server_id", binding.scope.server)
            putJsonObject("operation") {
                put("kind", command.kind); command.collection?.let { put("collection_id", it) }
                put("request_json", command.body)
            }
        }
        return execute(binding, "/api/v1/collections/authoring-operations/${command.operation}/resolve", "POST", body.toString())
    }
    override suspend fun submitProposal(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> {
        require(command.protocol == CollectionAuthoringProtocol.ProposalCreation)
        command.validate(); command.proposalRequest.validateBinding(binding)
        return execute(binding, command.endpoint, command.method, command.body, maximum = COLLECTION_PROPOSAL_MAX_BYTES)
    }
    override suspend fun proposalReceipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> {
        require(command.protocol == CollectionAuthoringProtocol.ProposalCreation)
        command.validate()
        return execute(binding, "/api/v1/collections/live-creation-requests/${command.operation}", maximum = COLLECTION_PROPOSAL_MAX_BYTES)
    }
    private suspend inline fun <reified T> execute(
        binding: CollectionAuthoringBinding, path: String, method: String = "GET", body: String? = null,
        capability: Boolean = false, maximum: Int = 1024 * 1024, unavailableIsUnsupported: Boolean = false,
    ): CollectionAuthoringReply<T> {
        val credentials = capture(binding)?.takeIf { it.stillCurrent() }
            ?: return CollectionAuthoringReply.Failure("Collection authority changed")
        return try {
            val origin = ServerConfig.transportUrl(binding.scope.origin).toHttpUrl()
            val bound = client.newBuilder().addNetworkInterceptor { chain ->
                val url = chain.request().url
                if (!credentials.stillCurrent() || url.scheme != origin.scheme || url.host != origin.host || url.port != origin.port ||
                    !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) throw com.ferrex.android.core.api.RequestFenced("Collection authority changed")
                chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
            }.build()
            val request = Request.Builder().url(origin.toString().trimEnd('/') + path).header("Accept", "application/json")
                .method(method, body?.toRequestBody("application/json; charset=utf-8".toMediaType())).build()
            val call = bound.newCall(request)
            suspendCancellableCoroutine { continuation ->
                continuation.invokeOnCancellation { call.cancel() }
                call.enqueue(object : Callback {
                    override fun onFailure(call: Call, e: IOException) { continuation.resume(CollectionAuthoringReply.Failure("Collection request unavailable")) }
                    override fun onResponse(call: Call, response: Response) {
                        continuation.resume(response.use { parse<T>(it, credentials, capability, maximum, unavailableIsUnsupported) })
                    }
                })
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { CollectionAuthoringReply.Failure("Collection response was not understood") }
    }
    private inline fun <reified T> parse(
        response: Response, credentials: CollectionAuthoringCredentials, capability: Boolean, maximum: Int, unavailableIsUnsupported: Boolean,
    ): CollectionAuthoringReply<T> {
        if (!credentials.stillCurrent()) return CollectionAuthoringReply.Failure("Collection authority changed")
        if ((capability && response.code in setOf(404, 501)) || (unavailableIsUnsupported && response.code == 404))
            return CollectionAuthoringReply.Unsupported
        if (!response.isSuccessful) return CollectionAuthoringReply.Failure("Collection request returned HTTP ${response.code}")
        return try {
            val body = requireNotNull(response.body); require(body.contentLength() <= maximum)
            val bytes = body.byteStream().use { input ->
                val out = ByteArrayOutputStream(); val buffer = ByteArray(8192)
                while (true) { val count = input.read(buffer); if (count < 0) break; require(out.size() + count <= maximum); out.write(buffer, 0, count) }
                out.toByteArray()
            }
            val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
            HomeJsonBounds.check(text, maxArray = 100_000)
            val envelope = collectionAuthoringJson.parseToJsonElement(text).jsonObject
            require(envelope.getValue("status").jsonPrimitive.content == "success")
            val data = collectionAuthoringJson.decodeFromJsonElement<T>(envelope.getValue("data"))
            if (credentials.stillCurrent()) CollectionAuthoringReply.Success(data) else CollectionAuthoringReply.Failure("Collection authority changed")
        } catch (_: Exception) { CollectionAuthoringReply.Failure("Collection response was not understood") }
    }
}
