package com.ferrex.android.core.di

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.auth.AuthenticatedDeviceIdentity
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.core.companion.CompanionAuthority
import com.ferrex.android.core.companion.CompanionController
import com.ferrex.android.core.companion.CompanionHttpBinding

internal data class CompanionRootPublicationKey(val authority: CompanionAuthority)
internal data class CompanionRootPublication(val http: CompanionHttpBinding, val content: ChannelBinding?) {
    val key get() = CompanionRootPublicationKey(http.authority)
}

/** Presence and control capture only authenticated device authority. Content is optional input to durable features. */
internal fun captureCompanionRootPublication(
    auth: AuthInterceptor, device: AuthenticatedDeviceIdentity, content: ChannelBinding?,
    serverSessionCurrent: () -> String?, deviceCurrent: () -> AuthenticatedDeviceIdentity?,
    contentCurrent: () -> ChannelBinding?,
): CompanionRootPublication? {
    val http = CompanionHttpBinding.capture(auth, device.serverUrl, device.accountId, device.loginGeneration,
        serverAuthSessionId = device.serverAuthSessionId, controllerDeviceSessionId = device.deviceSessionId,
        controllerClientDeviceId = device.clientDeviceId, serverSessionCurrent = serverSessionCurrent,
        accountCurrent = { deviceCurrent() == device }) ?: return null
    return CompanionRootPublication(http, content)
}

/** One existing controller; equal content lease renewals retain its selection/read generation. */
internal class CompanionRootPublications(private val controller: CompanionController) {
    private var key: CompanionRootPublicationKey? = null
    fun publish(next: CompanionRootPublication?): Boolean {
        if (key == next?.key) return false
        key = next?.key
        // Cache renewal has no authority over device choice or the live connection.
        controller.bindAuthority(next?.http?.authority)
        return true
    }
}
