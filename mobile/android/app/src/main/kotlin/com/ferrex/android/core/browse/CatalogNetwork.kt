package com.ferrex.android.core.browse

import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.ferrexTransport
import com.ferrex.connectivity.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runInterruptible
import okhttp3.Authenticator
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/** Payloads are never sent through the persistent image or video caches. */
internal class CatalogFailure(val status: Int? = null, private val unreachable: Boolean = false) : IOException("Catalog request failed") {
    val expired get() = status == 401 || status == 403 || status == 404 || status == 410
    val temporary get() = unreachable || status in setOf(408, 425, 429, 500, 502, 503, 504)
}
internal class CatalogChunk(
    val bytes: ByteArray,
    val length: Long,
    val type: String,
    val leaseExpiresMs: Long?,
)

/** Bound once per login, including its native session generation. */
internal class CatalogNetwork(
    val binding: LibraryIndexBinding,
    private val transport: OkHttpLibraryIndexTransport,
) {
    val grant = binding.catalogGrant()
    private val protocol = CatalogRequestHandle.directory(grant).use { it.request(grant) }
    private val http = OkHttpClient.Builder().ferrexTransport()
        .followRedirects(false).followSslRedirects(false).authenticator(Authenticator.NONE)
        .retryOnConnectionFailure(false).callTimeout(12, TimeUnit.SECONDS).build()

    fun current() = transport.isCurrent(binding)
    private fun requireCurrent() { if (!current()) throw CatalogFailure(403) }
    suspend fun send(call: CatalogRequestHandle): CatalogResult {
        requireCurrent()
        val result = transport.catalog(binding, call)
        requireCurrent()
        return when (result) {
            is LibraryIndexResult.Success -> result.value
            is LibraryIndexResult.Unsupported -> throw CatalogFailure(426)
            is LibraryIndexResult.Failure -> throw CatalogFailure(result.status, result.unreachable)
            else -> throw CatalogFailure()
        }
    }

    suspend fun cover(session: CatalogSessionHandle, title: CatalogTitle): ByteArray = runInterruptible(Dispatchers.IO) {
        requireCurrent()
        read(session.cover(title, grant), null, 0, 0).bytes
    }

    suspend fun warm(plan: CatalogPlanHandle, part: String) = runInterruptible(Dispatchers.IO) {
        requireCurrent()
        val resource = plan.resource(grant, part, System.currentTimeMillis())
        read(resource.path, resource, 0, 0, warm = true)
    }

    suspend fun check(plan: CatalogPlanHandle, part: String) = runInterruptible(Dispatchers.IO) {
        range(plan, part, 0, 0)
    }

    /** Media3 consumes bounded ranges on its loader thread. A new read checks the
     * current account before attaching any credential and after receiving bytes. */
    fun range(plan: CatalogPlanHandle, part: String, first: Long, last: Long): CatalogChunk {
        requireCurrent()
        if (first < 0 || last < first || last - first >= 1024 * 1024) throw CatalogFailure()
        val resource = try { plan.resource(grant, part, System.currentTimeMillis()) }
            catch (_: FeatureRequestException) { throw CatalogFailure(403) }
        return read(resource.path, resource, first, last)
    }

    suspend fun textTracks(plan: CatalogPlanHandle, part: String): List<CatalogText> =
        runInterruptible(Dispatchers.IO) {
            requireCurrent()
            try {
                val resource = plan.resource(grant, part, System.currentTimeMillis())
                CatalogText.decode(read(resource.path + "/subtitles", resource, 0, 0, video = "application/json", text = true).bytes)
            } catch (failed: CatalogFailure) {
                if (failed.status == 401 || failed.status == 403 || failed.status == 410) throw failed
                emptyList()
            } catch (cancelled: kotlinx.coroutines.CancellationException) { throw cancelled }
            catch (_: Exception) { emptyList() }
        }

    fun textFile(plan: CatalogPlanHandle, part: String, id: String): ByteArray {
        requireCurrent()
        if (!CatalogText.token.matches(id)) throw CatalogFailure()
        val resource = try { plan.resource(grant, part, System.currentTimeMillis()) }
            catch (_: FeatureRequestException) { throw CatalogFailure(403) }
        return read(resource.path + "/subtitles/" + id, resource, 0, 0,
            video = "text/plain; charset=utf-8", text = true).bytes
    }

    fun videoAsset(plan: CatalogPlanHandle, part: String, suffix: String): CatalogChunk {
        requireCurrent()
        if (suffix != "options" && !VIDEO_PATH.matches(suffix)) throw CatalogFailure()
        val resource = try { plan.resource(grant, part, System.currentTimeMillis()) }
            catch (_: FeatureRequestException) { throw CatalogFailure(403) }
        val type = when {
            suffix == "options" -> "application/json"
            suffix.endsWith(".m3u8") -> "application/vnd.apple.mpegurl"
            suffix.endsWith(".mp4") -> "video/mp4"
            else -> "video/iso.segment"
        }
        return read(resource.path + "/hls/" + suffix, resource, 0, 0, video = type)
    }

    private fun read(path: String, lease: CatalogResource?, first: Long, last: Long,
                     warm: Boolean = false, video: String? = null, text: Boolean = false): CatalogChunk {
        val login = transport.catalogCredentials(binding) ?: throw CatalogFailure(403)
        if (!path.startsWith("/api/v1/catalog/")) throw CatalogFailure()
        val origin = ServerConfig.transportUrl(binding.origin).toHttpUrl()
        val url = (origin.toString().trimEnd('/') + path).toHttpUrl()
        val sent = AtomicBoolean()
        val transport = http.newBuilder().apply {
            if (warm || video != null) readTimeout(52, TimeUnit.SECONDS)
        }.addNetworkInterceptor { chain ->
            if (chain.request().url != url || !login.stillCurrent() || !sent.compareAndSet(false, true)) throw CatalogFailure(403)
            val builder = chain.request().newBuilder()
                .header("Authorization", "Bearer ${login.bearer}")
                .header(protocol.versionHeader, protocol.version)
            if (lease != null) builder.header(lease.leaseHeader, lease.leaseValue)
            chain.proceed(builder.build())
        }.build()
        val builder = Request.Builder().url(url).header("Accept-Encoding", "identity")
        if (lease != null && video == null) builder.header("Range", "bytes=$first-$last")
        val call = transport.newCall(builder.build())
        if (text) call.timeout().timeout(if (video == "application/json") 3L else 10L, TimeUnit.SECONDS)
        else if (video != null) call.timeout().timeout(55L, TimeUnit.SECONDS)
        else if (lease != null && first == last) call.timeout().timeout(if (warm) 50L else 5L, TimeUnit.SECONDS)
        return call.execute().use { response ->
            if (!response.isSuccessful) throw CatalogFailure(response.code)
            val version = response.headers(protocol.versionHeader).singleOrNull()
            if (version != protocol.version || !login.stillCurrent()) throw CatalogFailure(403)
            val type = response.headers("Content-Type").singleOrNull() ?: throw CatalogFailure()
            if (response.headers("Content-Encoding").any { !it.equals("identity", ignoreCase = true) }) throw CatalogFailure()
            if (lease == null && (response.code != 200 || type != "image/jpeg")) throw CatalogFailure()
            if (video != null && (response.code != 200 || type != video)) throw CatalogFailure()
            val limit = when {
                text -> if (video == "application/json") 64 * 1024 else 4 * 1024 * 1024
                video != null && video.startsWith("video/") -> 20 * 1024 * 1024
                video != null -> 2 * 1024 * 1024
                lease == null -> 8 * 1024 * 1024
                else -> (last - first + 1).toInt()
            }
            val body = response.body ?: throw CatalogFailure()
            if (body.contentLength() > limit) throw CatalogFailure()
            val data = body.byteStream().use { input ->
                val buffer = ByteArray(8192)
                val output = ByteArrayOutputStream()
                while (true) {
                    val n = input.read(buffer)
                    if (n < 0) break
                    if (output.size() + n > limit || !login.stillCurrent()) throw CatalogFailure()
                    output.write(buffer, 0, n)
                }
                output.toByteArray()
            }
            if (!login.stillCurrent() || (lease != null && lease.expiresMs <= System.currentTimeMillis())) throw CatalogFailure(403)
            val length = if (lease == null || video != null) data.size.toLong() else try {
                catalogRange(first.toULong(), last.toULong(), response.code.toUShort(), version,
                    response.headers("Content-Range").singleOrNull().orEmpty(), type, data.size.toULong()).toLong()
            } catch (_: FeatureRequestException) { throw CatalogFailure() }
            CatalogChunk(data, length, type, lease?.expiresMs)
        }
    }
}

private val VIDEO_PATH = Regex("""(0|360|720|1080)/[0-9]{1,6}/[0-9]{1,10}/(main[.]m3u8|[av][0-9]{1,3}([.]m3u8|[.]mp4|-[0-9]{1,8}[.]m4s))""")
