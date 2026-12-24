package com.ferrex.android.core.admin

/** A non-persisted projection of one device row under the current authenticated account. */
internal data class AdminDeviceRow(
    val owner: AdminIdentity,
    val device: AdminDevice,
    val currentDeviceSessionId: String?,
    val remembered: Boolean,
    val identifier: String,
) {
    val isCurrent: Boolean get() = currentDeviceSessionId != null && device.id == currentDeviceSessionId
}

internal enum class AdminDeviceAction(val path: String) {
    Revoke("/auth/device/revoke"),
    ForgetTrust("/auth/device/revoke-trust"),
    Remove("/auth/device/remove"),
}

internal data class AdminDeviceRemoval(val target: AdminDeviceRow, val action: AdminDeviceAction)

internal fun adminDeviceRows(owner: AdminIdentity, devices: List<AdminDevice>,
    trusted: List<AdminTrustedDevice>, currentDeviceSessionId: String?): List<AdminDeviceRow> = devices.map { device ->
    val hex = device.id.replace("-", "")
    val suffix = hex.takeLast(12)
    // A collision shows the full ID; ordering and duplicate names never decide identity.
    val uniqueSuffix = devices.none { it.id != device.id && it.id.replace("-", "").endsWith(suffix) }
    AdminDeviceRow(owner, device, currentDeviceSessionId?.takeIf { it.isNotBlank() },
        trusted.any { it.device_id == device.id },
        if (hex.length > 12 && uniqueSuffix) "…$suffix" else device.id)
}
