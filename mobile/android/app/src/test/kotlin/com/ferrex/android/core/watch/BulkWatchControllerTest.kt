package com.ferrex.android.core.watch

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.runCurrent
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

class BulkWatchControllerTest {
    private val target = BulkWatchScope.Season("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")
    @Test fun lostAcknowledgementRetriesTheExactCommandAndCannotBeReplaced() = runTest {
        val transport=Transport(); var commits=0
        val owner=BulkWatchController(transport::capture){commits++}
        owner.request(target,true)
        assertEquals(BulkWatchState.Phase.Confirm,owner.state.value.phase)
        assertTrue(transport.writes.isEmpty())
        owner.confirm()
        val original=transport.writes.single()
        assertEquals(3,original.expectedResolved)
        assertEquals(BulkWatchState.Phase.Unknown,owner.state.value.phase)
        owner.request(BulkWatchScope.Series("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"),false)
        assertEquals(original,owner.state.value.command)
        transport.outcome=GlobalWatchReply.Failure("Unavailable",GlobalWatchDelivery.Rejected,"watch_target_unavailable")
        owner.retry()
        assertEquals(BulkWatchState.Phase.Unknown,owner.state.value.phase)
        assertEquals(original,owner.state.value.command)
        transport.outcome=GlobalWatchReply.Success(BulkWatchReceipt(3,2,1,9))
        owner.retry()
        assertEquals(listOf(original,original,original),transport.writes)
        assertEquals(1,transport.bodies.distinct().size)
        assertEquals(1,commits)
        assertEquals(BulkWatchState.Phase.Result,owner.state.value.phase)
    }
    @Test fun rejectedCountChangeRequiresANewPreviewAndConfirmation() = runTest {
        val transport=Transport();val owner=BulkWatchController(transport::capture){}
        transport.outcome=GlobalWatchReply.Failure("Scope changed",GlobalWatchDelivery.Rejected,"watch_bulk_scope_changed")
        owner.request(target,false); owner.confirm()
        assertEquals(BulkWatchState.Phase.Error,owner.state.value.phase)
        assertNull(owner.state.value.command)
        owner.retry();assertEquals(1,transport.writes.size)
        owner.dismiss();owner.request(target,false)
        assertEquals(BulkWatchState.Phase.Confirm,owner.state.value.phase)
        assertEquals(1,transport.writes.size)
    }
    @Test fun knownRollbackKeepsTheIdForRetryWithoutClaimingAnUnknownCommit() = runTest {
        val transport=Transport();val owner=BulkWatchController(transport::capture){}
        transport.outcome=GlobalWatchReply.Failure("Busy",GlobalWatchDelivery.Rejected,"watch_retry")
        owner.request(target,true);owner.confirm()
        val original=transport.writes.single()
        assertEquals(BulkWatchState.Phase.Retryable,owner.state.value.phase)
        transport.outcome=GlobalWatchReply.Success(BulkWatchReceipt(3,2,1,9))
        owner.retry()
        assertEquals(listOf(original,original),transport.writes)
        assertEquals(1,transport.bodies.distinct().size)
        assertEquals(BulkWatchState.Phase.Result,owner.state.value.phase)
    }
    @Test fun accountRetirementDropsALateMutationReply() = runTest {
        val transport=Transport(); val gate=CompletableDeferred<GlobalWatchReply<BulkWatchReceipt>>()
        transport.gate=gate;var commits=0;val owner=BulkWatchController(transport::capture){commits++}
        owner.request(target,true)
        val pending=async {owner.confirm()}
        runCurrent()
        owner.invalidate();gate.complete(GlobalWatchReply.Success(BulkWatchReceipt(3,2,1,9)));pending.await()
        assertEquals(BulkWatchState.Phase.Idle,owner.state.value.phase);assertEquals(0,commits)
    }
    @Test fun versionAndScopeWireMatchTheServerContract() {
        val json=Json {classDiscriminator="kind";encodeDefaults=true}
        val wire=json.parseToJsonElement(json.encodeToString(BulkWatchRequest.serializer(),BulkWatchRequest(commandId="bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",watched=false,scope=target,expectedResolved=3))).jsonObject
        assertEquals("1",wire.getValue("version").jsonPrimitive.content)
        assertEquals("season",wire.getValue("scope").jsonObject.getValue("kind").jsonPrimitive.content)
        assertEquals("3",wire.getValue("expected_resolved").jsonPrimitive.content)
    }
    @Test fun cancellingADispatchedWriteKeepsTheOriginalCommandRetryable() = runTest {
        val transport=Transport(); transport.gate=CompletableDeferred()
        val owner=BulkWatchController(transport::capture){}
        owner.request(target,true)
        val pending=async {owner.confirm()}
        runCurrent()
        val original=transport.writes.single()
        pending.cancel(); pending.join()
        assertEquals(BulkWatchState.Phase.Unknown,owner.state.value.phase)
        assertEquals(original,owner.state.value.command)
        transport.gate=null; transport.outcome=GlobalWatchReply.Success(BulkWatchReceipt(3,2,1,9))
        owner.retry()
        assertEquals(listOf(original,original),transport.writes)
        assertEquals(1,transport.bodies.distinct().size)
        assertEquals(BulkWatchState.Phase.Result,owner.state.value.phase)
    }
    @Test fun currentCapabilityGatesFreshWorkButNeverErasesUncertainRecovery() = runTest {
        val channel = com.ferrex.android.core.channels.channelBinding()
        val binding = GlobalWatchBinding(channel.route,channel.policyRevision,channel.corpusRevision)
        val supported = com.ferrex.android.core.channels.channelCapabilities().let { it.copy(personal_channels=it.personal_channels!!.copy(bulk_watch_commands=true)) }
        var feature = com.ferrex.android.core.channels.ChannelFeatureState(binding=channel)
        var previews=0;var writes=0
        val owner=BulkWatchController({ BulkWatchSession("fixture",{true},
            {previews++;GlobalWatchReply.Success(BulkWatchReceipt(3,2,1,7))},
            {_,_-> writes++;GlobalWatchReply.Failure("lost ACK",GlobalWatchDelivery.Uncertain)},
            {bulkWatchSupported(binding,feature)}) }) {}
        for (capabilities in listOf(null,com.ferrex.android.core.channels.channelCapabilities(),supported.copy(personal_channels=supported.personal_channels!!.copy(version=2)))) {
            feature=feature.copy(capabilities=capabilities)
            assertFalse(owner.freshAvailable);owner.request(target,true);owner.confirm()
        }
        feature=feature.copy(capabilities=supported,binding=channel.copy(policyRevision=channel.policyRevision+1))
        assertFalse(owner.freshAvailable);owner.request(target,true)
        assertEquals(0,previews);assertEquals(0,writes)
        feature=feature.copy(binding=channel)
        assertTrue(owner.freshAvailable);owner.request(target,true)
        feature=feature.copy(capabilities=null);owner.confirm()
        assertEquals(1,previews);assertEquals(0,writes)
        feature=feature.copy(capabilities=supported);owner.request(target,true);owner.confirm()
        val original=owner.state.value.command
        assertEquals(BulkWatchState.Phase.Unknown,owner.state.value.phase)
        feature=feature.copy(capabilities=null)
        assertFalse(owner.freshAvailable);owner.retry()
        assertEquals(original,owner.state.value.command);assertEquals(2,writes)
        assertEquals(BulkWatchState.Phase.Unknown,owner.state.value.phase)
    }
    private class Transport {
        val writes=mutableListOf<BulkWatchRequest>()
        val bodies=mutableListOf<String>()
        var outcome:GlobalWatchReply<BulkWatchReceipt> = GlobalWatchReply.Failure("acknowledgement lost",GlobalWatchDelivery.Uncertain)
        var gate:CompletableDeferred<GlobalWatchReply<BulkWatchReceipt>>?=null
        fun capture()=BulkWatchSession("fixture",{true},
            {GlobalWatchReply.Success(BulkWatchReceipt(3,2,1,7))},
            {request,body->writes+=request;bodies+=body;gate?.await()?:outcome})
    }
}
