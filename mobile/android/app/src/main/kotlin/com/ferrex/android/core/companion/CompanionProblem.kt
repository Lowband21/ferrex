package com.ferrex.android.core.companion

/** Keep the reason separate from delivery certainty: an unknown effect is never safe to retry. */
enum class CompanionProblemKind { SourceUnreachable, DestinationUnavailable, SourcePauseUnknown, DestinationStartUnknown,
    Expired, MoveCancelled, PlaybackChanged, QueueUnavailable, AuthenticationChanged, NotSupported, FailedBeforeEffect, ConnectionLost, Unconfirmed, UpgradeRequired, PreviousPlaybackUnresolved, DeviceRestarted, ReceiverBusy, Unclassified }
enum class CompanionRecoveryAction { Reconnect, CheckOriginal, ChooseDevice, Refresh, SignIn, StartSeparately }
data class CompanionProblem(val kind: CompanionProblemKind, val recovery: CompanionRecoveryAction,
    val reasonCode: String? = null, val blocker: com.ferrex.android.core.companion.wire.PlaybackBlocker? = null)

internal fun companionProblem(code: String?, uncertain: Boolean = false): CompanionProblem {
    val safeCode = code?.takeIf { it.length <= 96 && it.matches(Regex("[a-z0-9_]+")) }
    val kind = when (safeCode) {
        "source_pause_unconfirmed", "source_pause_unknown" -> CompanionProblemKind.SourcePauseUnknown
        "ownership_committed_destination_load_unconfirmed", "destination_start_unknown" -> CompanionProblemKind.DestinationStartUnknown
        "source_unreachable" -> CompanionProblemKind.SourceUnreachable
        "receiver_read_pending", "receiver_not_ready", "destination_unavailable", "receiver_unavailable" -> CompanionProblemKind.DestinationUnavailable
        "transfer_closed_before_ownership_commit" -> CompanionProblemKind.MoveCancelled
        "expired", "command_expired", "transfer_expired" -> CompanionProblemKind.Expired
        "binding_changed", "unauthorized", "forbidden", "authentication_required", "access_denied" -> CompanionProblemKind.AuthenticationChanged
        "reliable_transfer_required", "reliable_transfer_unsupported", "reliable_transfer_upgrade_required" -> CompanionProblemKind.UpgradeRequired
        "receiver_busy" -> CompanionProblemKind.ReceiverBusy
        "playback_not_supported", "destination_busy", "transfer_not_supported" -> CompanionProblemKind.NotSupported
        "previous_output_unresolved", "legacy_transfer_unresolved", "previous_executor_unproved", "playback_blocked" -> CompanionProblemKind.PreviousPlaybackUnresolved
        "receiver_restarted", "executor_changed", "receiver_incarnation_changed" -> CompanionProblemKind.DeviceRestarted
        "playback_changed", "context_changed", "stale_context", "ownership_changed", "stale_snapshot" -> CompanionProblemKind.PlaybackChanged
        "queue_unavailable", "queue_boundary_pending", "queue_changed" -> CompanionProblemKind.QueueUnavailable
        "source_pause_failed_before_effect", "ownership_committed_destination_load_failed_before_effect" -> CompanionProblemKind.FailedBeforeEffect
        "receiver_read_invalid_response", "receiver_read_redirect_refused", "receiver_read_too_large", "receiver_read_failed", "connection_lost", "transport" -> CompanionProblemKind.ConnectionLost
        else -> if (uncertain) CompanionProblemKind.Unconfirmed else CompanionProblemKind.Unclassified
    }
    val recovery = if (uncertain) CompanionRecoveryAction.CheckOriginal
    else if (safeCode in setOf("receiver_read_pending", "receiver_read_failed", "receiver_not_ready", "receiver_read_invalid_response", "receiver_read_redirect_refused", "receiver_read_too_large")) CompanionRecoveryAction.Refresh
    else when (kind) {
        CompanionProblemKind.SourceUnreachable, CompanionProblemKind.ConnectionLost -> CompanionRecoveryAction.Reconnect
        CompanionProblemKind.DestinationUnavailable, CompanionProblemKind.NotSupported, CompanionProblemKind.UpgradeRequired, CompanionProblemKind.MoveCancelled -> CompanionRecoveryAction.ChooseDevice
        CompanionProblemKind.AuthenticationChanged -> CompanionRecoveryAction.SignIn
        else -> CompanionRecoveryAction.Refresh
    }
    return CompanionProblem(kind, recovery, safeCode)
}
internal fun CompanionHttpResult.Failure.playbackProblem(uncertain: Boolean) = companionProblem(code ?: when (reason) {
    CompanionHttpFailure.BindingChanged -> "binding_changed"
    CompanionHttpFailure.Transport -> "transport"
    CompanionHttpFailure.Unavailable -> "receiver_unavailable"
    else -> null
}, uncertain).let { problem ->
    val actions = blocker?.recoveryActions.orEmpty()
    val recovery = if (uncertain) CompanionRecoveryAction.CheckOriginal else when {
        com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.ChooseFreshPlayback in actions &&
            blocker?.operationId != null && blocker.incarnation != null && (blocker.expectedSequence ?: 0) > 0 -> CompanionRecoveryAction.StartSeparately
        com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.ChooseFreshPlayback in actions ||
            com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.ConfirmReplacement in actions ||
            com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.UpgradeReceiver in actions -> CompanionRecoveryAction.ChooseDevice
        else -> problem.recovery
    }
    val kind = when {
        com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.UpgradeReceiver in actions -> CompanionProblemKind.UpgradeRequired
        problem.kind in setOf(CompanionProblemKind.Unclassified, CompanionProblemKind.ReceiverBusy) && actions.any { it in setOf(
            com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.ChooseFreshPlayback,
            com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.WaitForSourceClosure,
            com.ferrex.android.core.companion.wire.PlaybackRecoveryAction.WaitForDestinationClosure) } -> CompanionProblemKind.PreviousPlaybackUnresolved
        else -> problem.kind
    }
    problem.copy(kind = kind, recovery = recovery, blocker = blocker)
}
