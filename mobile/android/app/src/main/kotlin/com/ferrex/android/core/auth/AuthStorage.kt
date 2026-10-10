package com.ferrex.android.core.auth

import com.ferrex.android.core.api.AuthTokens

/** One credential/identity transaction. Never put this record in diagnostics or route state. */
data class AuthSessionRecord(
    val serverUrl: String?,
    val accessToken: String?,
    val refreshToken: String?,
    val username: String?,
    val userId: String?,
    val userDisplayName: String?,
    val userAvatarUrl: String?,
    val sessionId: String?,
    val deviceSessionId: String?,
    val localDeviceId: String?,
    val requiresPinSetup: Boolean,
    val loginGeneration: String?,
) {
    fun withoutAuthentication() = copy(
        accessToken = null,
        refreshToken = null,
        username = null,
        userId = null,
        userDisplayName = null,
        userAvatarUrl = null,
        sessionId = null,
        deviceSessionId = null,
        requiresPinSetup = false,
        loginGeneration = null,
    )

    override fun toString(): String = "AuthSessionRecord(redacted)"
}

interface AuthStorage {
    var serverUrl: String?
    var accessToken: String?
    var refreshToken: String?
    var username: String?
    var userId: String?
    var userDisplayName: String?
    var userAvatarUrl: String?
    var sessionId: String?
    var deviceSessionId: String?
    var localDeviceId: String?
    var requiresPinSetup: Boolean
    val loginGeneration: String?

    fun readSession() = AuthSessionRecord(
        serverUrl = serverUrl,
        accessToken = accessToken,
        refreshToken = refreshToken,
        username = username,
        userId = userId,
        userDisplayName = userDisplayName,
        userAvatarUrl = userAvatarUrl,
        sessionId = sessionId,
        deviceSessionId = deviceSessionId,
        localDeviceId = localDeviceId,
        requiresPinSetup = requiresPinSetup,
        loginGeneration = loginGeneration,
    )

    /** True only after durable commit. Implementations must write the entire record atomically. */
    fun commitSession(record: AuthSessionRecord): Boolean

    fun storeNewLogin(tokens: AuthTokens, username: String, generation: String): Boolean {
        val record = readSession()
            .withoutAuthentication()
            .withTokens(tokens)
            .copy(username = username, loginGeneration = generation)
        return commitSession(record)
    }

    fun storeRefreshedTokens(tokens: AuthTokens, expectedGeneration: String?): Boolean {
        val current = readSession()
        if (current.loginGeneration != expectedGeneration) return false
        return commitSession(current.withTokens(tokens))
    }

    fun clearTokens(): Boolean = commitSession(readSession().withoutAuthentication())
    fun clearConnectionData(): Boolean = commitSession(readSession().withoutAuthentication().copy(serverUrl = null, localDeviceId = null))
}

internal fun AuthSessionRecord.withTokens(tokens: AuthTokens) = copy(
    accessToken = tokens.accessToken.takeIf { it.isNotBlank() } ?: accessToken,
    refreshToken = tokens.refreshToken.takeIf { it.isNotBlank() } ?: refreshToken,
    userId = tokens.userId ?: userId,
    sessionId = tokens.sessionId ?: sessionId,
    deviceSessionId = tokens.deviceSessionId ?: deviceSessionId,
    requiresPinSetup = tokens.requiresPinSetup || requiresPinSetup,
)
