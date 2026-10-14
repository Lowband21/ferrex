package com.ferrex.android.core.di

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.auth.AuthenticatedDeviceIdentity
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.core.companion.CompanionAuthority
import com.ferrex.android.core.companion.CompanionController
import com.ferrex.android.core.companion.CompanionHttpBinding

internal data class CompanionRootPublicationKey(val authority: CompanionAuthority, val content: ChannelBinding)
internal data class CompanionRootPublication(val http: CompanionHttpBinding, val content: ChannelBinding) {
    val key get() = CompanionRootPublicationKey(http.authority, content)
}

/** Exact content publication fences HTTP independently of stable durable command recovery. */
internal fun captureCompanionRootPublication(
    auth: AuthInterceptor, device: AuthenticatedDeviceIdentity, content: ChannelBinding,
    serverSessionCurrent: () -> String?, deviceCurrent: () -> AuthenticatedDeviceIdentity?,
    contentCurrent: () -> ChannelBinding?,
): CompanionRootPublication? {
    if (device.serverUrl.trimEnd('/') != content.origin || device.accountId != content.route.identity.accountId ||
        device.sessionKey != content.route.sessionKey || device.clientDeviceId != content.deviceId) return null
    val http = CompanionHttpBinding.capture(auth, device.serverUrl, device.accountId, device.loginGeneration,
        serverAuthSessionId = device.serverAuthSessionId, controllerDeviceSessionId = device.deviceSessionId,
        controllerClientDeviceId = device.clientDeviceId, serverSessionCurrent = serverSessionCurrent,
        accountCurrent = { deviceCurrent() == device && contentCurrent() == content }) ?: return null
    return CompanionRootPublication(http, content)
}

/** One existing controller; equal content lease renewals retain its selection/read generation. */
internal class CompanionRootPublications(private val controller: CompanionController) {
    private var key: CompanionRootPublicationKey? = null
    fun publish(next: CompanionRootPublication?): Boolean {
        if (key == next?.key) return false
        key = next?.key
        // The feature authority deliberately keeps stable recovery identity. A changed content
        // publication must still discard selection and invalidate the old callback generation.
        controller.bindAuthority(null)
        controller.bindAuthority(next?.http?.authority)
        return true
    }
}
