package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCredentials
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException

interface ArtworkTransport {
    suspend fun supported(authority: CollectionAuthority): ApiResult<Boolean>
    suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity): ApiResult<ArtworkPresentation>
    suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand): ApiResult<ArtworkPresentation>
    suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String): ApiResult<ArtworkUpload>
    suspend fun cancel(authority: CollectionAuthority, id: String): ApiResult<Unit>
}
/** Uses the same ephemeral account/grant capture as collection writes, with response fencing too. */
class OkHttpArtworkTransport(client: OkHttpClient, private val credentials: () -> CollectionCredentials?) : ArtworkTransport {
    private val client = client.newBuilder().cache(null).authenticator(Authenticator.NONE).proxyAuthenticator(Authenticator.NONE)
        .followRedirects(false).followSslRedirects(false).retryOnConnectionFailure(false).build()
    override suspend fun supported(authority: CollectionAuthority): ApiResult<Boolean> = when(val r = execute<JsonObject>(authority, "/api/v1/native-capabilities")) {
        is ApiResult.Success -> ApiResult.Success(r.data["artwork"]?.jsonObject?.get("version")?.jsonPrimitive?.intOrNull == 1)
        is ApiResult.HttpError -> if (r.code == 404) ApiResult.Success(false) else r
        else -> r.failure()
    }
    override suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity) = execute<ArtworkPresentation>(authority, path(entity))
    override suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand) =
        execute<ArtworkPresentation>(authority, path(entity), "PUT", artworkJson.encodeToString(command).toRequestBody("application/json".toMediaType()))
    override suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String): ApiResult<ArtworkUpload> {
        require(bytes.size in 1..8 * 1024 * 1024); require(java.util.UUID.fromString(id).toString() == id)
        require(mime in setOf("image/jpeg", "image/png", "image/webp"))
        return execute(authority, "/api/v1/artwork/uploads/$id", "POST", bytes.toRequestBody(mime.toMediaType()))
    }
    override suspend fun cancel(authority: CollectionAuthority, id: String): ApiResult<Unit> = withContext(Dispatchers.IO) {
        val captured = credentials()?.takeIf { it.authority == authority } ?: return@withContext ApiResult.HttpError(401, "Session changed")
        try {
            client.newCall(Request.Builder().url(authority.serverUrl.trimEnd('/') + "/api/v1/artwork/uploads/$id")
                .header("Authorization", "Bearer ${captured.accessToken}").delete().build()).execute().use {
                if (credentials()?.authority != authority) ApiResult.HttpError(401, "Session changed")
                else if (it.isSuccessful || it.code == 404) ApiResult.Success(Unit) else ApiResult.HttpError(it.code, "HTTP ${it.code}")
            }
        } catch (_: IOException) { ApiResult.NetworkError("Connection interrupted") }
    }
    private fun path(entity: ArtworkEntity) = "/api/v1/artwork/${entity.kind}/${entity.id}"
    private suspend inline fun <reified T> execute(authority: CollectionAuthority, path: String, method: String = "GET", body: RequestBody? = null): ApiResult<T> = withContext(Dispatchers.IO) {
        val captured = credentials()?.takeIf { it.authority == authority } ?: return@withContext ApiResult.HttpError(401, "Session changed")
        try {
            client.newCall(Request.Builder().url(authority.serverUrl.trimEnd('/') + path).method(method, body)
                .header("Accept", "application/json").header("Cache-Control", "no-store").header("Authorization", "Bearer ${captured.accessToken}").build()).execute().use {
                if (credentials()?.authority != authority) return@withContext ApiResult.HttpError(401, "Session changed")
                if (!it.isSuccessful) return@withContext ApiResult.HttpError(it.code, "HTTP ${it.code}")
                val envelope = artworkJson.decodeFromString<ApiEnvelope<T>>(it.body?.string().orEmpty())
                envelope.data?.let { data -> ApiResult.Success(data) } ?: ApiResult.ParseError("Artwork response incomplete")
            }
        } catch (_: IOException) { ApiResult.NetworkError("Connection interrupted") }
        catch (_: IllegalArgumentException) { ApiResult.ParseError("Artwork response not understood") }
    }
}
private fun ApiResult<*>.failure(): ApiResult<Nothing> = when(this) {
    is ApiResult.Success -> error("Expected failure"); is ApiResult.HttpError -> this; is ApiResult.NetworkError -> this
    is ApiResult.ParseError -> this; is ApiResult.ServerError -> this; ApiResult.EmptyBody -> ApiResult.EmptyBody
}
