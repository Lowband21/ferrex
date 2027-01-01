package com.ferrex.android.core.api

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerializationException
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException

/** In-memory dispatch identity only. Never persist or log credential-bearing bindings. */
class AuthRequestBinding internal constructor(
    val baseUrl: String,
    val generation: Long,
    val epoch: Long,
    internal val bearer: String?,
    internal val refreshAllowed: Boolean = true,
    /** The credential revision and the connection lifecycle epoch (D6) it was captured under. */
    internal val revision: Long = -1,
    internal val connectionEpoch: Long = 0,
    val identity: String = baseUrl,
) {
    override fun toString() = "AuthRequestBinding(redacted)"
}

interface FerrexApi {
    suspend fun getSetupStatus(serverUrl: String): ApiResult<SetupStatus>
    suspend fun knownDeviceUsers(deviceInfo: DeviceInfo): ApiResult<KnownDeviceProfilesResponse>
    suspend fun devicePasswordLogin(
        username: String,
        password: String,
        deviceInfo: DeviceInfo,
        rememberDevice: Boolean,
        binding: AuthRequestBinding,
    ): ApiResult<AuthTokens>
    suspend fun rememberedDevicePasswordLogin(
        username: String, password: String, deviceInfo: DeviceInfo, publicKey: String,
        binding: AuthRequestBinding,
    ): ApiResult<AuthTokens> = ApiResult.ServerError("Remembered sign-in is unavailable.")
    suspend fun deviceLogin(request: DevicePasswordLoginRequest, binding: AuthRequestBinding): ApiResult<AuthTokens> {
        if (request.twoFactorCode != null || request.oidcCode != null) return ApiResult.ServerError("Sign-in codes are unavailable.")
        return if (request.devicePublicKey != null)
            rememberedDevicePasswordLogin(requireNotNull(request.username), requireNotNull(request.password),
                request.deviceInfo, request.devicePublicKey, binding)
        else devicePasswordLogin(requireNotNull(request.username), requireNotNull(request.password),
            request.deviceInfo, request.rememberDevice, binding)
    }
    suspend fun requestPinChallenge(deviceId: String): ApiResult<PinChallengeResponse>
    suspend fun pinLogin(request: PinLoginRequest): ApiResult<AuthTokens>
    suspend fun refreshToken(refreshToken: String, binding: AuthRequestBinding): ApiResult<AuthTokens>
    suspend fun currentUser(binding: AuthRequestBinding): ApiResult<CurrentUser>
}

fun interface PlaysFromTransport {
    /** [title] is a film, a series, a season or an episode. An older server does not know the question. */
    suspend fun playsFrom(title: String): ApiResult<PlaysFrom>
}

class FerrexApiClient(
    private val httpClient: OkHttpClient,
    private val serverConfig: ServerConfig,
    private val json: Json = DefaultJson,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : FerrexApi, PlaysFromTransport {
    private val boundClient = httpClient.newBuilder()
        .followRedirects(false)
        .followSslRedirects(false)
        .build()
    private val credentialValidationClient = boundClient.newBuilder()
        .authenticator(okhttp3.Authenticator.NONE)
        .retryOnConnectionFailure(false)
        .build()

    fun adminTransport(interceptor: AuthInterceptor,
        deviceSessionId: (com.ferrex.android.core.admin.AdminIdentity) -> String? = { null },
        identity: () -> com.ferrex.android.core.admin.AdminIdentity?) =
        com.ferrex.android.core.admin.AdminTransport(httpClient, interceptor, deviceSessionId, identity)

    override suspend fun getSetupStatus(serverUrl: String): ApiResult<SetupStatus> =
        get(serverUrl, Routes.SETUP_STATUS)

    override suspend fun knownDeviceUsers(deviceInfo: DeviceInfo): ApiResult<KnownDeviceProfilesResponse> =
        post(
            serverConfig.requireUrl(),
            Routes.DEVICE_USERS,
            KnownDeviceProfilesRequest(deviceInfo),
        )

    override suspend fun devicePasswordLogin(
        username: String,
        password: String,
        deviceInfo: DeviceInfo,
        rememberDevice: Boolean,
        binding: AuthRequestBinding,
    ): ApiResult<AuthTokens> = post(
        binding.baseUrl,
        Routes.DEVICE_LOGIN,
        DevicePasswordLoginRequest(
            username = username,
            password = password,
            deviceInfo = deviceInfo,
            rememberDevice = rememberDevice,
        ),
        binding,
    )

    override suspend fun rememberedDevicePasswordLogin(
        username: String, password: String, deviceInfo: DeviceInfo, publicKey: String,
        binding: AuthRequestBinding,
    ): ApiResult<AuthTokens> = post(binding.baseUrl, Routes.DEVICE_LOGIN,
        DevicePasswordLoginRequest(username, password, deviceInfo, rememberDevice = true,
            devicePublicKey = publicKey, deviceKeyAlgorithm = "ed25519"), binding)

    override suspend fun deviceLogin(request: DevicePasswordLoginRequest, binding: AuthRequestBinding): ApiResult<AuthTokens> =
        post(binding.baseUrl, Routes.DEVICE_LOGIN, request, binding)

    override suspend fun requestPinChallenge(deviceId: String): ApiResult<PinChallengeResponse> =
        post(serverConfig.requireUrl(), Routes.PIN_CHALLENGE, PinChallengeRequest(deviceId))

    override suspend fun pinLogin(request: PinLoginRequest): ApiResult<AuthTokens> =
        post(serverConfig.requireUrl(), Routes.PIN_LOGIN, request)

    override suspend fun refreshToken(refreshToken: String, binding: AuthRequestBinding): ApiResult<AuthTokens> =
        post(binding.baseUrl, Routes.REFRESH, RefreshRequest(refreshToken), binding)

    override suspend fun currentUser(binding: AuthRequestBinding): ApiResult<CurrentUser> =
        get(binding.baseUrl, Routes.USERS_ME, binding)

    override suspend fun playsFrom(title: String): ApiResult<PlaysFrom> =
        get(serverConfig.serverUrl, "/api/v1/media/$title/from")

    private suspend inline fun <reified T> get(
        baseUrl: String,
        path: String,
        binding: AuthRequestBinding? = null,
    ): ApiResult<T> = execute(baseUrl, path, binding) { builder -> builder.get() }

    private suspend inline fun <reified RequestBodyT, reified ResponseT> post(
        baseUrl: String,
        path: String,
        requestBody: RequestBodyT,
        binding: AuthRequestBinding? = null,
    ): ApiResult<ResponseT> = execute(baseUrl, path, binding) { builder ->
        builder.post(json.encodeToString(requestBody).toRequestBody(JSON_MEDIA_TYPE))
    }

    private suspend inline fun <reified T> execute(
        baseUrl: String,
        path: String,
        binding: AuthRequestBinding?,
        crossinline configure: (Request.Builder) -> Request.Builder,
    ): ApiResult<T> {
        val normalizedBaseUrl = try { ServerConfig.transportUrl(baseUrl) }
            catch (_: Exception) { return ApiResult.NetworkError("The direct connection is unavailable") }
        if (normalizedBaseUrl.isBlank()) {
            return ApiResult.NetworkError("Server URL is not configured")
        }

        val request = try {
            configure(
                Request.Builder()
                    .url("$normalizedBaseUrl$path")
                    .header("Accept", JSON_MEDIA_TYPE.toString()),
            ).apply {
                if (binding != null) {
                    tag(AuthRequestBinding::class.java, binding)
                    tag(AuthRequestEpoch::class.java, AuthRequestEpoch(binding.epoch))
                    if (path == Routes.USERS_ME && binding.bearer != null) header("Authorization", "Bearer ${binding.bearer}")
                }
            }.build()
        } catch (e: IllegalArgumentException) {
            return ApiResult.NetworkError(safeNetworkMessage(e, "Invalid server address"))
        } catch (e: IllegalStateException) {
            return ApiResult.NetworkError(safeNetworkMessage(e, "Server address is not configured"))
        }

        return withContext(ioDispatcher) {
            try {
                (if (binding == null) httpClient else if (!binding.refreshAllowed) credentialValidationClient else boundClient)
                    .newCall(request).execute().use { response ->
                    if (!response.isSuccessful) {
                        if (ServerConfig.transportFailure(normalizedBaseUrl, response)) {
                            return@withContext ApiResult.NetworkError(ServerConfig.directProblem(baseUrl)
                                ?: "The direct connection is unavailable")
                        }
                        return@withContext ApiResult.HttpError(
                            response.code,
                            response.message.ifBlank { "HTTP ${response.code}" },
                        )
                    }

                    val body = response.body?.string() ?: return@withContext ApiResult.EmptyBody
                    if (body.isBlank()) return@withContext ApiResult.EmptyBody

                    val envelope = try {
                        json.decodeFromString<ApiEnvelope<T>>(body)
                    } catch (e: SerializationException) {
                        return@withContext ApiResult.ParseError(e.message ?: "Invalid JSON")
                    } catch (e: IllegalArgumentException) {
                        return@withContext ApiResult.ParseError(e.message ?: "Invalid JSON")
                    }

                    val data = envelope.data
                    if (envelope.status != null && envelope.status != "success") {
                        return@withContext ApiResult.ServerError(
                            envelope.error ?: envelope.message ?: "Server reported an error",
                        )
                    }
                    if (data == null) {
                        return@withContext ApiResult.ParseError("Response did not include data")
                    }
                    ApiResult.Success(data)
                }
            } catch (e: IOException) {
                ApiResult.NetworkError(safeNetworkMessage(e))
            } catch (e: IllegalArgumentException) {
                ApiResult.NetworkError(safeNetworkMessage(e, "Invalid server address"))
            } catch (e: IllegalStateException) {
                ApiResult.NetworkError(safeNetworkMessage(e, "Server address is not configured"))
            }
        }
    }

    object Routes {
        const val SETUP_STATUS = "/api/v1/setup/status"
        const val DEVICE_LOGIN = "/api/v1/auth/device/login"
        const val DEVICE_USERS = "/api/v1/auth/device/users"
        const val PIN_CHALLENGE = "/api/v1/auth/device/pin/challenge"
        const val PIN_LOGIN = "/api/v1/auth/device/pin"
        const val REFRESH = "/api/v1/auth/refresh"
        const val USERS_ME = "/api/v1/users/me"
    }

    companion object {
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
        val DefaultJson: Json = Json {
            ignoreUnknownKeys = true
            explicitNulls = false
            encodeDefaults = false
        }
    }
}
