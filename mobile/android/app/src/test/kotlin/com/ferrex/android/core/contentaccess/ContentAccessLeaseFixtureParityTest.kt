package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.presentation.PresentationJson.bool
import com.ferrex.android.core.presentation.PresentationJson.flat
import com.ferrex.android.core.presentation.PresentationJson.now
import com.ferrex.android.core.presentation.PresentationJson.obj
import com.ferrex.android.core.presentation.PresentationJson.text
import com.ferrex.android.core.presentation.PresentationJson.ulong
import com.ferrex.android.core.presentation.PresentationJson.variant
import com.ferrex.android.core.presentation.presentationFixtures
import com.ferrex.presentation.core.AccessGrant
import com.ferrex.presentation.core.AccessSnapshot
import com.ferrex.presentation.core.AccessVerdict
import com.ferrex.presentation.core.LeaseReply
import com.ferrex.presentation.core.RequestReceipt
import com.ferrex.presentation.core.SessionCheck
import com.ferrex.presentation.ffi.validateAccessVerification
import java.time.Instant
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Replays every Rust access-lease fixture (fixtures/presentation/access-lease) through the binding and
 * through the host path the session monitor runs (`admitVerification`, then `currentGrant` at each
 * later check), so Android admits and expires exactly what the shared validator decides (D6).
 */
class ContentAccessLeaseFixtureParityTest {
    private val fixtures = presentationFixtures("access-lease").also { assertTrue(it.size >= 30) }

    private fun snapshot(json: JsonObject) = ContentAccessSnapshot(json.text("account_id"), json.text("server_id"),
        json.getValue("policy_revision").jsonPrimitive.long, json.getValue("corpus_revision").jsonPrimitive.long,
        json.getValue("permitted_library_ids").jsonArray.map { it.jsonPrimitive.content },
        json.text("verified_at"), json.text("expires_at"))

    private fun lease(json: JsonElement): Pair<ContentAccessLeaseWire?, Boolean> = json.variant().let { (tag, body) ->
        when (tag) {
            "absent" -> null to false
            "null" -> null to true
            else -> ContentAccessLeaseWire(body.getValue("version").jsonPrimitive.long.toInt(), body.text("request_nonce"), body.text("server_now")) to true
        }
    }

    private fun verdict(json: JsonElement): AccessVerdict = json.variant().let { (tag, body) ->
        if (tag == "rejected") AccessVerdict.Rejected(body.getValue("reason").flat())
        else body.obj("grant").variant().let { (kind, grant) ->
            AccessVerdict.Accepted(if (kind == "lease") AccessGrant.Lease(grant.ulong("received_mono_us"), grant.ulong("deadline_mono_us"))
                else AccessGrant.Legacy(grant.getValue("not_before_unix_ms").jsonPrimitive.long, grant.getValue("expires_unix_ms").jsonPrimitive.long))
        }
    }

    @Test fun everyFixtureReplaysThroughTheBinding() {
        for ((name, fixture) in fixtures) {
            val s = snapshot(fixture.obj("snapshot"))
            val (wire, present) = lease(fixture.getValue("lease"))
            val receipt = fixture.obj("receipt")
            val session = fixture.obj("session")
            val actual = validateAccessVerification(
                AccessSnapshot(s.accountId, s.serverId, s.policyRevision, s.corpusRevision, s.permittedLibraryIds, s.verifiedAt, s.expiresAt),
                when { !present -> LeaseReply.Absent; wire == null -> LeaseReply.Null
                    else -> LeaseReply.Lease(wire.version.toLong(), wire.requestNonce, wire.serverNow) },
                RequestReceipt(receipt.text("nonce"), receipt.ulong("started_mono_us"), receipt.bool("requires_v2")),
                SessionCheck(session.text("account_id"), session.bool("current")),
                now(fixture.obj("now")))
            assertEquals(name, verdict(fixture.getValue("verdict")), actual)
        }
    }

    @Test fun theHostAdmitsAndExpiresWhatEveryFixtureDecides() {
        var replayed = 0
        for ((name, fixture) in fixtures) {
            val receipt = fixture.obj("receipt")
            val now = fixture.obj("now")
            val start = receipt.ulong("started_mono_us")
            // Kotlin keeps nanoseconds in a Long; the overflow fixtures exist only in unsigned microseconds.
            if (start > ULong.MAX_VALUE / 2000u || now.ulong("mono_us") > ULong.MAX_VALUE / 2000u) continue
            val s = snapshot(fixture.obj("snapshot"))
            val (wire, present) = lease(fixture.getValue("lease"))
            val session = fixture.obj("session")
            val clock = LeaseTestClock(Instant.ofEpochMilli(now.getValue("unix_ms").jsonPrimitive.long), now.ulong("mono_us").toLong() * 1000)
            val identity = ContentAccessSessionIdentity("https://server.test", session.text("account_id"), "session", "login")
            val sessionCurrent = session.bool("current")
            val result = admitVerification(s, wire, present,
                VerificationRequestReceipt(receipt.text("nonce"), start.toLong() * 1000, identity, receipt.bool("requires_v2"), { sessionCurrent }), clock)
            when (val expected = verdict(fixture.getValue("verdict"))) {
                is AccessVerdict.Rejected -> assertEquals(name, expected.reason, (result as VerificationResult.Rejected).reason)
                is AccessVerdict.Accepted -> {
                    val proof = (result as VerificationResult.Accepted).verification
                    assertEquals(name, expected.grant is AccessGrant.Lease, proof.isV2)
                    val state = ContentAccessState(identity.serverUrl, s.accountId, s, 1, proof.bind(1), identity.sessionKey,
                        identity.loginGeneration, proof.isV2)
                    assertTrue(name, state.currentGrant(now.getValue("unix_ms").jsonPrimitive.long) != null)
                    for (check in fixture.getValue("checks").jsonArray) {
                        val at = check.jsonObject.obj("now")
                        clock.elapsed = at.ulong("mono_us").toLong() * 1000
                        clock.wall = Instant.ofEpochMilli(at.getValue("unix_ms").jsonPrimitive.long)
                        assertEquals("$name at $at", check.jsonObject.bool("current"),
                            state.currentGrant(at.getValue("unix_ms").jsonPrimitive.long) != null)
                    }
                }
            }
            replayed++
        }
        assertEquals(fixtures.size - 2, replayed)
    }
}
