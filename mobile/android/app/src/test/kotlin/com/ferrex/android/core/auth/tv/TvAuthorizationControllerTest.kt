package com.ferrex.android.core.auth.tv

import com.ferrex.android.core.api.AuthTokens
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import java.time.Instant
import java.util.Base64

internal const val SERVER = "00112233-4455-6677-8899-aabbccddeeff"
internal const val ACCOUNT = "10213243-5465-7687-98a9-bacbdcedfe0f"
internal const val CHALLENGE = "20314253-6475-7687-98a9-bacbdcedfe0f"
internal class TestClock : TvClock {
    var elapsed = 0L
    override fun epochMillis() = 1720000000000L + elapsed
    override fun elapsedMillis() = elapsed
}
internal val device = TvDevice(ACCOUNT,"ed25519",Base64.getEncoder().encodeToString(ByteArray(32)),"android","1.0","Living room TV",null,"Ferrex-TV/1.0",false)
internal val signer = object : TvProofSigner {
    override val publicKeyBase64 = device.public_key
    override fun sign(transcript: ByteArray) = ByteArray(64) // Fixture only, never sent to a server.
}
internal fun status(state: TvState = TvState.Pending, revision: String = "0") = TvStatus(CHALLENGE,state,revision,
    Instant.ofEpochMilli(1720000300000).toString(), if (state == TvState.Issued) Instant.ofEpochMilli(1720000900000).toString() else null,5)
internal open class FixtureTransport : TvAuthorizationTransport {
    var created: TvCreate? = null; var decisionCalls = 0; var redeemCalls = 0; var abandonRequest: TvAction? = null
    var current = status()
    var reviewDevice = device
    override suspend fun capabilities(server: TvServerBinding) = TvResult.Ok(TvCapabilities(1,true,SERVER,"ferrex-tv-proof-v1","ed25519",300,5,false))
    override suspend fun create(server: TvServerBinding, request: TvCreate): TvResult<TvCreated> {
        created = request; return TvResult.Ok(TvCreated(current,"0123ABCD",TvProof.digest(TvProof.create(request))))
    }
    override suspend fun poll(server: TvServerBinding, id: String, request: TvPoll): TvResult<TvStatus> = TvResult.Ok(current)
    override suspend fun review(phone: TvPhoneBinding, request: TvReviewRequest): TvResult<TvReview> = TvResult.Ok(TvReview(current,phone.accountId,reviewDevice,"0".repeat(64),Base64.getEncoder().encodeToString(ByteArray(32))))
    override suspend fun decide(phone: TvPhoneBinding, id: String, request: TvDecision): TvResult<TvStatus> {
        decisionCalls++; current = status(if (request.approve) TvState.Approved else TvState.Denied,"1"); return TvResult.Ok(current)
    }
    override suspend fun decisionStatus(phone: TvPhoneBinding, id: String): TvResult<TvStatus> = TvResult.Ok(current)
    override suspend fun redeem(server: TvServerBinding, id: String, request: TvAction): TvResult<TvRedemption> {
        redeemCalls++; current = status(TvState.Issued,"2"); return TvResult.Ok(TvRedemption(current,AuthTokens("fixture-access","fixture-refresh",userId=ACCOUNT)))
    }
    override suspend fun cancel(server: TvServerBinding, id: String, request: TvAction): TvResult<TvStatus> = TvResult.Ok(status(TvState.Cancelled,"1"))
    override suspend fun abandon(server: TvServerBinding, id: String, request: TvAction): TvResult<TvStatus> {
        abandonRequest=request; current=status(TvState.Abandoned,"3"); return TvResult.Ok(current)
    }
}
internal val server = TvServerBinding("https://fixture.invalid",SERVER,1)
internal val phone = TvPhoneBinding(server,ACCOUNT,"session-1")
class TvAuthorizationControllerTest {
    @Test fun knownAndFutureTvPlatformsKeepTheirOriginalProofAndCanBeApproved() = runBlocking {
        for ((name, label) in mapOf("webos" to "webOS", "tizen" to "Tizen", "Future_TV-2" to "Unknown")) {
            val transport = FixtureTransport()
            transport.reviewDevice = device.copy(platform = name)
            val approval = TvPhoneApprovalController(transport, TestClock())
            approval.bind(phone)
            approval.reviewCode("0123ABCD")
            assertEquals(TvPhoneStage.Review, approval.state.value.stage)
            assertEquals(name, approval.state.value.platform)
            assertEquals(label, com.ferrex.android.ui.components.devicePlatformName(approval.state.value.platform))
            val proof = java.nio.ByteBuffer.wrap(TvProof.device(transport.reviewDevice))
            repeat(4) { val length = proof.int; proof.position(proof.position() + length) }
            val token = ByteArray(proof.int)
            proof.get(token)
            assertArrayEquals(name.toByteArray(), token)
            approval.decide(true)
            assertEquals(TvPhoneStage.Approved, approval.state.value.stage)
        }
    }
    @Test fun unsafePlatformTokensAreRefused() {
        for (name in listOf("", "webos\n", "future tv", "a".repeat(65), "\u202E")) {
            assertThrows(IllegalArgumentException::class.java) { TvProof.device(device.copy(platform = name)) }
        }
    }
    @Test fun phoneReviewDecisionTvPollRedeemAndAdmissionCompleteWithoutSecondIssuance() = runBlocking {
        val transport = FixtureTransport(); val clock = TestClock(); var admissions=0
        val tv = TvSignInController(transport,TvSessionAdmission { binding, delivery ->
            assertEquals(server,binding); assertEquals(ACCOUNT,delivery.deviceId); admissions++; TvAdmissionResult.Accepted
        },clock)
        val approval = TvPhoneApprovalController(transport,clock)
        tv.bind(server); approval.bind(phone); tv.start(device,signer)
        assertEquals(TvSignInStage.Waiting,tv.state.value.stage)
        approval.reviewCode("0123-ABCD"); assertEquals(TvPhoneStage.Review,approval.state.value.stage)
        approval.decide(true); assertEquals(TvPhoneStage.Approved,approval.state.value.stage)
        clock.elapsed=5000; tv.poll(); assertEquals(TvSignInStage.Approved,tv.state.value.stage)
        tv.redeem(); tv.redeem(); assertEquals(TvSignInStage.SignedIn,tv.state.value.stage)
        assertEquals(1,transport.redeemCalls); assertEquals(1,admissions)
    }
    @Test fun expiredPhoneReviewCannotSubmitAndRejectionIsSeparate() = runBlocking {
        val transport=FixtureTransport(); val clock=TestClock(); val c=TvPhoneApprovalController(transport,clock); c.bind(phone)
        c.reviewCode("0123ABCD"); clock.elapsed=300001; c.decide(true)
        assertEquals(TvPhoneStage.Expired,c.state.value.stage); assertEquals(0,transport.decisionCalls)
        clock.elapsed=0; c.reviewCode("0123ABCD"); c.decide(false)
        assertEquals(TvPhoneStage.Rejected,c.state.value.stage); assertEquals(1,transport.decisionCalls)
    }
    @Test fun accountChangeFencesLateReview() = runBlocking {
        val entered=CompletableDeferred<Unit>(); val release=CompletableDeferred<Unit>()
        val transport=object: FixtureTransport() {
            override suspend fun review(phone: TvPhoneBinding, request: TvReviewRequest): TvResult<TvReview> {
                entered.complete(Unit); release.await(); return super.review(phone,request)
            }
        }
        val c=TvPhoneApprovalController(transport,TestClock()); c.bind(phone)
        val work=async { c.reviewCode("0123ABCD") }; entered.await()
        c.bind(phone.copy(sessionGeneration="session-2")); release.complete(Unit); work.await(); c.decide(true)
        assertEquals(TvPhoneStage.EnterCode,c.state.value.stage); assertEquals(0,transport.decisionCalls)
    }
    @Test fun accountChangeFencesDecisionAlreadyInFlight() = runBlocking {
        val entered=CompletableDeferred<Unit>();val release=CompletableDeferred<Unit>()
        val transport=object:FixtureTransport() {
            override suspend fun decide(phone:TvPhoneBinding,id:String,request:TvDecision):TvResult<TvStatus> {
                entered.complete(Unit);release.await();return super.decide(phone,id,request)
            }
        }
        val c=TvPhoneApprovalController(transport,TestClock());c.bind(phone);c.reviewCode("0123ABCD")
        val pending=async { c.decide(true) };entered.await();c.bind(phone.copy(accountId=SERVER,sessionGeneration="new-account"));release.complete(Unit);pending.await()
        assertEquals(TvPhoneStage.EnterCode,c.state.value.stage);assertNull(c.state.value.status);assertEquals(1,transport.decisionCalls)
    }
    @Test fun wrongAccountReviewNeverExposesAnApprovalAction() = runBlocking {
        val transport=object: FixtureTransport() {
            override suspend fun review(phone: TvPhoneBinding, request: TvReviewRequest) = TvResult.Ok(TvReview(status(),SERVER,device,"0".repeat(64),Base64.getEncoder().encodeToString(ByteArray(32))))
        }
        val c=TvPhoneApprovalController(transport,TestClock()); c.bind(phone); c.reviewCode("0123ABCD"); c.decide(true)
        assertEquals(TvFailure.InvalidResponse,c.state.value.failure); assertEquals(0,transport.decisionCalls)
    }
    @Test fun lostDecisionAcknowledgementUsesReadbackWithoutRepeatingMutation() = runBlocking {
        val transport=object: FixtureTransport() {
            override suspend fun decide(phone: TvPhoneBinding,id:String,request:TvDecision):TvResult<TvStatus> {
                super.decide(phone,id,request); return TvResult.Failed(TvFailure.Network)
            }
        }
        val clock=TestClock();val c=TvPhoneApprovalController(transport,clock);c.bind(phone);c.reviewCode("0123ABCD");c.decide(true)
        assertEquals(TvPhoneStage.DecisionUnknown,c.state.value.stage);c.decide(true);clock.elapsed=5000;c.checkDecision()
        assertEquals(TvPhoneStage.Approved,c.state.value.stage);assertEquals(1,transport.decisionCalls)
    }
    @Test fun lostCredentialsNeverRedeemAgainAndRequireBoundAbandonBeforeNewCode() = runBlocking {
        var redeemId:String?=null
        val transport=object:FixtureTransport() {
            override suspend fun redeem(server:TvServerBinding,id:String,request:TvAction):TvResult<TvRedemption> {
                redeemId=request.action_id;super.redeem(server,id,request);return TvResult.Failed(TvFailure.Network)
            }
        }
        val clock=TestClock();val c=TvSignInController(transport,TvSessionAdmission { _,_ -> error("No credentials delivered") },clock)
        c.bind(server);c.start(device,signer);transport.current=status(TvState.Approved,"1");clock.elapsed=5000;c.poll();c.redeem()
        c.redeem();c.start(device,signer);assertEquals(1,transport.redeemCalls);assertEquals(TvSignInStage.DeliveryUnknown,c.state.value.stage)
        clock.elapsed=10000;c.poll();c.abandon();assertEquals(redeemId,transport.abandonRequest!!.original_redeem_id)
        assertEquals(TvSignInStage.Terminal,c.state.value.stage);c.start(device,signer)
    }
    @Test fun admissionRunsOnceAndRetryOnlyPersistsTheAlreadyDeliveredCredential() = runBlocking {
        val transport=FixtureTransport();val clock=TestClock();val entered=CompletableDeferred<Unit>();val release=CompletableDeferred<Unit>();var calls=0
        val c=TvSignInController(transport,TvSessionAdmission { _,_ -> calls++;entered.complete(Unit);release.await();TvAdmissionResult.Retryable },clock)
        c.bind(server);c.start(device,signer);transport.current=status(TvState.Approved,"1");clock.elapsed=5000;c.poll()
        val pending=async { c.redeem() };entered.await();c.admit();assertEquals(1,calls);release.complete(Unit);pending.await()
        assertEquals(TvSignInStage.AdmissionRequired,c.state.value.stage);assertEquals(1,transport.redeemCalls)
    }
    @Test fun rateLimitedPhoneReviewAndShortenedApprovalExpiryAreRespected() = runBlocking {
        var reviews=0
        val transport=object:FixtureTransport() {
            override suspend fun review(phone:TvPhoneBinding,request:TvReviewRequest):TvResult<TvReview> { reviews++;return TvResult.Failed(TvFailure.RateLimited,17) }
        }
        val clock=TestClock();val p=TvPhoneApprovalController(transport,clock);p.bind(phone);p.reviewCode("0123ABCD");p.reviewCode("0123ABCD")
        assertEquals(1,reviews);clock.elapsed=17000;p.reviewCode("0123ABCD");assertEquals(2,reviews)
        val c=TvSignInController(transport,TvSessionAdmission { _,_ -> TvAdmissionResult.Rejected },clock);c.bind(server);c.start(device,signer)
        transport.current=status(TvState.Approved,"1").copy(expires_at=Instant.ofEpochMilli(1720000025000).toString())
        clock.elapsed=22000;c.poll();clock.elapsed=25000;c.redeem();assertEquals(0,transport.redeemCalls);assertEquals(TvSignInStage.Expired,c.state.value.stage)
    }
    @Test fun overlappingPollCannotReplaceRedeemingOrItsOriginalAbandonIdentity() = runBlocking {
        val latePollEntered=CompletableDeferred<Unit>();val releaseLatePoll=CompletableDeferred<Unit>()
        val redeemEntered=CompletableDeferred<Unit>();val releaseRedeem=CompletableDeferred<Unit>()
        var polls=0;var originalRedeemId:String?=null
        val transport=object:FixtureTransport() {
            override suspend fun poll(server:TvServerBinding,id:String,request:TvPoll):TvResult<TvStatus> {
                polls++
                if (polls==1) { latePollEntered.complete(Unit);releaseLatePoll.await();return TvResult.Ok(status(TvState.Approved,"1")) }
                return super.poll(server,id,request)
            }
            override suspend fun redeem(server:TvServerBinding,id:String,request:TvAction):TvResult<TvRedemption> {
                originalRedeemId=request.action_id
                super.redeem(server,id,request) // The server commits before its acknowledgement is lost.
                redeemEntered.complete(Unit);releaseRedeem.await();return TvResult.Failed(TvFailure.Network)
            }
            override suspend fun abandon(server:TvServerBinding,id:String,request:TvAction):TvResult<TvStatus> {
                if (request.original_redeem_id!=originalRedeemId) return TvResult.Failed(TvFailure.Conflict)
                return super.abandon(server,id,request)
            }
        }
        val clock=TestClock();val c=TvSignInController(transport,TvSessionAdmission { _,_ -> error("No credential delivery") },clock)
        c.bind(server);c.start(device,signer);clock.elapsed=5000
        val latePoll=async { c.poll() };latePollEntered.await()
        transport.current=status(TvState.Approved,"1");clock.elapsed=10000;c.poll()
        val redeeming=async { c.redeem() };redeemEntered.await()
        releaseLatePoll.complete(Unit);latePoll.await()
        val stageAfterLatePoll=c.state.value.stage
        // A broken reducer would allow another call; release first so the fixture cannot hang.
        releaseRedeem.complete(Unit);redeeming.await()
        c.redeem()
        assertEquals(TvSignInStage.Redeeming,stageAfterLatePoll);assertEquals(1,transport.redeemCalls)
        clock.elapsed=15000;c.poll();c.abandon()
        assertEquals(originalRedeemId,transport.abandonRequest!!.original_redeem_id)
        assertEquals(TvSignInStage.Terminal,c.state.value.stage)
    }
    @Test fun aDecisionTheServerRefusesEndsTheReviewInsteadOfWaitingForReadback() = runBlocking {
        val transport=object: FixtureTransport() {
            override suspend fun decide(phone: TvPhoneBinding,id:String,request:TvDecision):TvResult<TvStatus> {
                decisionCalls++; return TvResult.Failed(TvFailure.Denied) // Answered: nothing was recorded.
            }
        }
        val clock=TestClock();val c=TvPhoneApprovalController(transport,clock);c.bind(phone);c.reviewCode("0123ABCD");c.decide(true)
        assertEquals(TvPhoneStage.Unavailable,c.state.value.stage);assertEquals(TvFailure.Denied,c.state.value.failure)
        assertTrue(c.state.value.decisionRefused);assertEquals("Living room TV",c.state.value.deviceName)
        c.decide(true);c.checkDecision();assertEquals(1,transport.decisionCalls)
        // A fresh code can be reviewed at once; there is no unknown decision to wait out.
        c.reviewCode("0123ABCD");assertEquals(TvPhoneStage.Review,c.state.value.stage);assertFalse(c.state.value.decisionRefused)
    }
    @Test fun uncommittedDecisionNotFoundRecoveryExpiresAndPermitsFreshCodeWithoutReplay() = runBlocking {
        val clock=TestClock();var reviews=0;val decisions=mutableListOf<TvDecision>()
        val transport=object:FixtureTransport() {
            override suspend fun review(phone:TvPhoneBinding,request:TvReviewRequest):TvResult<TvReview> {
                reviews++
                if (reviews>1) current=status().copy(challenge_id=SERVER,expires_at=Instant.ofEpochMilli(clock.epochMillis()+300000).toString())
                return super.review(phone,request)
            }
            override suspend fun decide(phone:TvPhoneBinding,id:String,request:TvDecision):TvResult<TvStatus> {
                decisions.add(request);return TvResult.Failed(TvFailure.Network) // POST never commits.
            }
            override suspend fun decisionStatus(phone:TvPhoneBinding,id:String):TvResult<TvStatus> = TvResult.Failed(TvFailure.NotFound)
        }
        val c=TvPhoneApprovalController(transport,clock);c.bind(phone);c.reviewCode("0123ABCD");c.decide(true)
        clock.elapsed=5000;c.checkDecision();assertEquals(TvPhoneStage.DecisionUnknown,c.state.value.stage)
        c.reviewCode("5678EFGH");c.decide(true);assertEquals(1,reviews);assertEquals(1,decisions.size)
        clock.elapsed=300000;c.tick();assertEquals(TvPhoneStage.Expired,c.state.value.stage)
        c.reviewCode("5678EFGH");assertEquals(TvPhoneStage.Review,c.state.value.stage);assertEquals(SERVER,c.state.value.status!!.challenge_id)
        assertEquals(2,reviews);assertEquals(1,decisions.size)
    }
    @Test fun newCodeAfterUnknownDecisionExpiryFencesAnAlreadyRunningReadback() = runBlocking {
        val entered=CompletableDeferred<Unit>();val release=CompletableDeferred<Unit>();val clock=TestClock();var reviews=0
        val transport=object:FixtureTransport() {
            override suspend fun review(phone:TvPhoneBinding,request:TvReviewRequest):TvResult<TvReview> {
                reviews++
                if (reviews>1) current=status().copy(challenge_id=SERVER,expires_at=Instant.ofEpochMilli(clock.epochMillis()+300000).toString())
                return super.review(phone,request)
            }
            override suspend fun decide(phone:TvPhoneBinding,id:String,request:TvDecision):TvResult<TvStatus> {
                decisionCalls++;return TvResult.Failed(TvFailure.Network)
            }
            override suspend fun decisionStatus(phone:TvPhoneBinding,id:String):TvResult<TvStatus> {
                entered.complete(Unit);release.await();return TvResult.Ok(status(TvState.Approved,"1"))
            }
        }
        val c=TvPhoneApprovalController(transport,clock);c.bind(phone);c.reviewCode("0123ABCD");c.decide(true)
        clock.elapsed=5000;val pending=async { c.checkDecision() };entered.await()
        clock.elapsed=300000;c.reviewCode("5678EFGH") // Entry itself must settle local expiry without requiring another tick.
        val newStage=c.state.value.stage;release.complete(Unit);pending.await()
        assertEquals(TvPhoneStage.Review,newStage);assertEquals(TvPhoneStage.Review,c.state.value.stage)
        assertEquals(SERVER,c.state.value.status!!.challenge_id);assertEquals(1,transport.decisionCalls)
    }
    @Test fun staleServerReplyAndRegressingChallengeRevisionCannotReplaceCurrentCode() = runBlocking {
        val entered=CompletableDeferred<Unit>();val release=CompletableDeferred<Unit>()
        val transport=object:FixtureTransport() {
            override suspend fun create(server:TvServerBinding,request:TvCreate):TvResult<TvCreated> {
                entered.complete(Unit);release.await();return super.create(server,request)
            }
        }
        val c=TvSignInController(transport,TvSessionAdmission { _,_ -> TvAdmissionResult.Rejected },TestClock());c.bind(server)
        val pending=async { c.start(device,signer) };entered.await();c.bind(server.copy(generation=2));release.complete(Unit);pending.await()
        assertEquals(TvSignInStage.Idle,c.state.value.stage);assertNull(c.state.value.code)
        assertFalse(status(TvState.Pending,"0").follows(status(TvState.Approved,"1")))
        assertFalse(status().copy(challenge_id=ACCOUNT).follows(status()))
    }
}
