package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable

/** Exact first source authorizer bytes before HTTP, sharing the original native inventory. */
@Serializable
internal data class ReceiverSourceAuthorizationRequest(val scope: ReceiverExecutionScope, val deliveryJson: String,
    val body: String, val localMutationSequence: Long) {
    fun delivery() = connectedJson.decodeFromString<CommandDelivery>(deliveryJson)
    val operationId get() = delivery().receipt.operationId
    fun request() = connectedJson.decodeFromString<AuthorizeCommand>(body)
    fun validate() {
        require(deliveryJson.toByteArray().size in 1..131072 && body.toByteArray().size in 1..131072 && localMutationSequence >= 0)
        val delivery = delivery(); val request = request(); val original = delivery.receipt
        val next = original.action == Action.NextEpisode && ordinaryNextSource(original.expected.context)
        val ordinaryNow = original.expected.context is PlaybackContext.Ordinary && original.action.channelStartContext() != null
        val channelNow = original.expected.context.isChannelSource() && (original.action as? Action.PlaySelected)?.placement == Placement.Now
        val channelNext = original.action.channelManualNextContext(original.expected.context)
        require((next || ordinaryNow || channelNow || channelNext != null) && request.payloadDigest == delivery.payloadDigest)
        request.snapshot.validate()
        require(request.snapshot.fence.incarnation == scope.incarnation && request.snapshot.fence.controlEpoch == scope.controlEpoch &&
            request.snapshot.fence == original.expected.fence && request.snapshot.context == original.expected.context &&
            request.snapshot.reachesExpectedCursor(original.expected.snapshotSequence) && request.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused))
        if (next) require(setOf(ActionKind.PlaySelected, ActionKind.NextEpisode).all { it in request.snapshot.capabilities.actions })
        if (channelNow || ordinaryNow) require(ActionKind.PlaySelected in request.snapshot.capabilities.actions &&
            (original.action as Action.PlaySelected).target.contextKind() in request.snapshot.capabilities.contexts)
        if (channelNext != null) require(channelNext in request.snapshot.capabilities.contexts && original.action.actionKind() in request.snapshot.capabilities.actions)
    }
}
internal fun ordinaryNextSource(context: PlaybackContext?): Boolean = (context as? PlaybackContext.Ordinary)?.binding?.let {
    it.mediaId.kind == MediaId.Kind.Episode && it.canonicalMediaKey is CanonicalMediaKey.Episode
} == true
internal fun ExecutionPermit.ordinarySourceQuiesce(): Boolean = prepared == null && expected.context is PlaybackContext.Ordinary && when (val action = action) {
    is Action.PlaySelected -> action.placement == Placement.Now && (action.target is StartTarget.OrdinaryMedia || action.channelStartContext() != null)
    Action.NextEpisode -> ordinaryNextSource(expected.context)
    else -> false
}
internal fun PreparedPlayback.matchesCommand(action: Action, kind: ReceiverAuthorizationKind, original: ExpectedPlayback?, endpoint: ReceiverEndpointIdentity): Boolean =
    when (action) {
        is Action.PlaySelected -> matchesSelected(action)
        Action.NextEpisode -> kind == ReceiverAuthorizationKind.OrdinaryReplacement && this is PreparedPlayback.Ordinary &&
            validForNextEpisode(original?.context, endpoint.clientDeviceId.value)
        Action.NextItem, Action.NextTurn -> kind == ReceiverAuthorizationKind.ChannelReplacement && validForChannelNext(original?.context)
        else -> false
    }
