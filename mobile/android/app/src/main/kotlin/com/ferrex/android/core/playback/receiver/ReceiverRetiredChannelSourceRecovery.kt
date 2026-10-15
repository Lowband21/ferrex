package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*

/** Source acceptance only. This is not target-before-effect, a reconstructed permit or a dispatch token. */
@Serializable
internal data class ReceiverRetiredChannelSourceAcceptance(val original: ReceiverChannelReplacementRequest,
    val sdkScope: ChannelJournalScope, val sdkRequestId: String) {
    fun validate(source: ReceiverExecutionRecord) {
        original.validate()
        require(source.authorizationKind == ReceiverAuthorizationKind.ChannelSource && source.stage == ReceiverExecutionStage.Unknown &&
            source.observedPacketJson == null && source.scope == original.sourceScope && source.operationId == original.operationId &&
            source.executionId == original.sourceExecutionId && source.permitJson == original.sourcePermitJson &&
            source.sourceClosureJson == original.sourceClosureJson && source.originalExpected == original.originalExpected &&
            source.payloadDigest == original.payloadDigest && original.retiredFacts != null)
        val proof = original.request().closedExecutor
        require(source.executorInstanceId == proof.executorInstanceId && source.dispatchSequence <= proof.dispatchBarrier &&
            proof.dispatchBarrier > 0 && proof.dispatchBarrier == proof.drainedThrough)
        val endpoint = source.scope.endpoint
        require(sdkScope.origin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && sdkScope.server == endpoint.serverId.value &&
            sdkScope.account == endpoint.accountId.value && sdkScope.device == endpoint.clientDeviceId.value && sdkScope.login.isNotBlank())
        val closure = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(requireNotNull(source.sourceClosureJson))
        require(closure.checkpoint.jsonObject.getValue("request").jsonObject.getValue("command_id").jsonPrimitive.content == sdkRequestId)
    }
    fun sdkFactJson(): String = buildJsonObject {
        put("version", 1); put("operation_id", original.operationId.value)
        put("receiver_retired_source", connectedJson.encodeToJsonElement(this@ReceiverRetiredChannelSourceAcceptance))
    }.toString()
}

/** A concrete original native+SDK inventory binding; only the existing source port can clear the SDK entry. */
internal class ReceiverRetiredChannelSourceRecovery private constructor(
    private val store: ReceiverExecutionStore,
    private val sources: ChannelRuntimeSourcePort,
    private val scope: ReceiverExecutionScope,
    private val operationId: WireUuid,
    val original: ChannelSourceAction,
) {
    private val serial = Mutex()
    private var sdkCleared = false
    suspend fun settleOriginal(): ApiResult<Unit> = serial.withLock {
        withContext(NonCancellable) {
            try {
                var target = store.read(scope).channelReplacements.single { it.operationId == operationId }
                val source = store.read(target.sourceScope).records.single { it.executionId == target.sourceExecutionId }
                require(matchesSourceDescriptor(original, target, source))
                val acceptance = source.channelRetiredSource ?: ReceiverRetiredChannelSourceAcceptance(target, original.key.scope, original.mutation.operationId)
                acceptance.validate(source)
                require(acceptance.original.sameIntent(target) && acceptance.original.retiredFacts != null &&
                    acceptance.sdkScope == original.key.scope && acceptance.sdkRequestId == original.mutation.operationId)
                // Both actual retired fields are already forced together before any SDK cleanup.
                store.captureChannelReplacement(target)
                if (!target.retiredSourceSettled && !sdkCleared) {
                    require(matchesOriginalSource(sources.sourceRecovery(), original, target, source))
                    store.write(source.copy(channelRetiredSource = acceptance))
                    val body = acceptance.sdkFactJson()
                    val result = sources.acceptCanonicalSource(original, body) { action, fact ->
                        action.key == original.key && action.mutation.body == original.mutation.body && fact == body &&
                            runCatching { acceptance.validate(source) }.isSuccess
                    }
                    if (result is ChannelResult.Failure) return@withContext ApiResult.NetworkError(result.error.code ?: "Original SDK source remains unconfirmed")
                    sdkCleared = true
                }
                // Rejoin any visible advanced row after a directory-force failure, retaining every factual field.
                target = store.read(scope).channelReplacements.single { it.operationId == operationId }
                val settled = target.copy(retiredSourceSettled = true).also { it.validate() }
                store.captureChannelReplacement(settled)
                ApiResult.Success(Unit)
            } catch (_: Exception) { ApiResult.NetworkError("Original retired source settlement remains unconfirmed") }
        }
    }
    companion object {
        suspend fun capture(store: ReceiverExecutionStore, sources: ChannelRuntimeSourcePort, targetScope: ReceiverExecutionScope,
            operationId: WireUuid, displayedOriginal: ChannelSourceAction): ReceiverRetiredChannelSourceRecovery? = runCatching {
            val inventory = store.read(targetScope).also { it.validate() }
            val target = inventory.channelReplacements.single { it.operationId == operationId }
            require(inventory.records.none { it.operationId == operationId }) // No target adoption from this descriptor.
            val sourceInventory = store.read(target.sourceScope).also { it.validate() }
            val source = sourceInventory.records.single { it.executionId == target.sourceExecutionId }
            val accepted = source.channelRetiredSource ?: ReceiverRetiredChannelSourceAcceptance(target, displayedOriginal.key.scope, displayedOriginal.mutation.operationId)
            accepted.validate(source)
            require(matchesSourceDescriptor(displayedOriginal, target, source) && accepted.sdkScope == displayedOriginal.key.scope &&
                accepted.sdkRequestId == displayedOriginal.mutation.operationId)
            require(sourceInventory.executorInstanceId == target.request().closedExecutor.executorInstanceId &&
                sourceInventory.lastDispatchSequence == target.request().closedExecutor.dispatchBarrier)
            require(target.retiredSourceSettled || matchesOriginalSource(sources.sourceRecovery(), displayedOriginal, target, source))
            ReceiverRetiredChannelSourceRecovery(store, sources, targetScope, operationId, displayedOriginal)
        }.getOrNull()
    }
}
private fun matchesOriginalSource(pending: ChannelSourceAction?, original: ChannelSourceAction,
    target: ReceiverChannelReplacementRequest, source: ReceiverExecutionRecord): Boolean = runCatching {
    require(pending != null && pending.key == original.key && pending.mutation.body == original.mutation.body &&
        pending.source.operationId == original.source.operationId && pending.source.purpose == original.source.purpose &&
        pending.source.phase in setOf(ChannelSourcePhase.External, ChannelSourcePhase.Canonical))
    require(matchesSourceDescriptor(original, target, source))
}.isSuccess
private fun matchesSourceDescriptor(original: ChannelSourceAction, target: ReceiverChannelReplacementRequest,
    source: ReceiverExecutionRecord): Boolean = runCatching {
    val endpoint = source.scope.endpoint; val sdk = original.key.scope
    require(sdk.origin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && sdk.server == endpoint.serverId.value &&
        sdk.account == endpoint.accountId.value && sdk.device == endpoint.clientDeviceId.value && original.source.operationId == target.operationId.value &&
        original.source.purpose == ChannelSourcePurpose.Checkpoint &&
        original.identifiedObservationJson == connectedJson.decodeFromString<ReceiverChannelSourceClosure>(requireNotNull(source.sourceClosureJson)).checkpoint.toString())
}.isSuccess
