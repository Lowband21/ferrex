package com.ferrex.android.core.companion

import java.time.Instant
import java.util.UUID

/** One immutable service-clock capture for C1/connected timestamp-bound UUIDv7 admission. */
data class CompanionRequestIdentity(val id: String, val issuedAt: String, val monotonicMillis: Long) {
    companion object {
        fun issue(clock: CompanionServiceClock, monotonicMillis: Long): CompanionRequestIdentity {
            val instant = clock.issueInstant(monotonicMillis)
            val timestamp = instant.toEpochMilli()
            require(timestamp in 0..0xffffffffffffL)
            val random = UUID.randomUUID()
            val most = (timestamp shl 16) or 0x7000L or (random.mostSignificantBits and 0x0fffL)
            val least = (random.leastSignificantBits and 0x3fffffffffffffffL) or Long.MIN_VALUE
            return CompanionRequestIdentity(UUID(most, least).toString(), instant.toString(), monotonicMillis)
        }
        fun timestamp(id: String): Instant {
            val uuid = UUID.fromString(id)
            require(uuid.version() == 7 && uuid.variant() == 2)
            return Instant.ofEpochMilli(uuid.mostSignificantBits ushr 16)
        }
    }
}
