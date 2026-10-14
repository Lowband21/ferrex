package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Existing C1 namespace, kept distinct from connected version1 and legacy Pause version2. */
@Serializable enum class ReceiverPlatform { @SerialName("iced") Iced, @SerialName("android_tv") AndroidTv, @SerialName("android_phone") AndroidPhone }
@Serializable enum class PresenceState { @SerialName("fresh") Fresh, @SerialName("stale") Stale, @SerialName("withdrawn") Withdrawn, @SerialName("revoked") Revoked }
@Serializable data class ReceiverPresence(val incarnation: WireUuid, @SerialName("device_session_id") val deviceSessionId: WireUuid,
    @SerialName("client_device_id") val clientDeviceId: WireUuid, @SerialName("device_name") val deviceName: String,
    val platform: ReceiverPlatform, val sequence: Long, @SerialName("expires_at") val expiresAt: String, val state: PresenceState)
@Serializable data class SelectTarget(@SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("target_device_session_id") val targetDeviceSessionId: WireUuid, @SerialName("expected_incarnation") val expectedIncarnation: WireUuid)
@Serializable enum class SelectionState { @SerialName("active") Active, @SerialName("expired") Expired, @SerialName("revoked") Revoked, @SerialName("target_unavailable") TargetUnavailable }
@Serializable data class SelectionGrant(@SerialName("grant_id") val grantId: WireUuid, val revision: Long, val target: ReceiverPresence,
    @SerialName("allowed_actions") val allowedActions: List<String>, @SerialName("expires_at") val expiresAt: String, val state: SelectionState)
