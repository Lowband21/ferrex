package com.ferrex.android.ui.admin

import com.ferrex.android.core.admin.AdminDeviceAction
import com.ferrex.android.core.admin.AdminDeviceRemoval
import com.ferrex.android.core.admin.AdminDeviceRow
import java.time.Instant

internal data class AccountDevicePresentation(val title: String, val detail: String,
    val activity: Instant?, val activityLabel: String, val isCurrent: Boolean) {
    val target: String get() = listOfNotNull(title, "This device".takeIf { isCurrent }, detail).joinToString("\n")
}

internal fun accountDevicePresentation(row: AdminDeviceRow): AccountDevicePresentation {
    val device = row.device
    val platform = when (device.platform?.lowercase()) {
        "android" -> "Android"; "ios" -> "iOS"; "tvos" -> "tvOS"; "macos" -> "macOS"
        "linux" -> "Linux"; "windows" -> "Windows"; "web" -> "Web"
        else -> "Platform unavailable"
    }
    val active = device.last_activity?.let { runCatching { Instant.parse(it) }.getOrNull() }
    val seen = runCatching { Instant.parse(device.last_seen_at) }.getOrNull()
    return AccountDevicePresentation(
        device.name.ifBlank { "Unnamed device" },
        "$platform · Device ${row.identifier}", active ?: seen,
        if (active != null) "Last active" else if (seen != null) "Last seen" else "Activity unavailable", row.isCurrent)
}

internal fun accountDeviceRemovalBody(removal: AdminDeviceRemoval): String {
    val target = removal.target
    val action = when (removal.action) {
        AdminDeviceAction.Revoke -> "End this device’s sessions. It will stay on the list and keep its name."
        AdminDeviceAction.ForgetTrust -> "Forget this account’s remembered trust on the device and end its sessions there."
        AdminDeviceAction.Remove -> "Remove this device from your account and free its name. Any active sessions on it will end."
    }
    val effect = when {
        target.isCurrent -> "\nYour current session will end. Sign in with your password to continue."
        target.currentDeviceSessionId == null -> "\nIf you are using this device, you will be signed out."
        else -> ""
    }
    return "${accountDevicePresentation(target).target}\n\n$action$effect"
}
