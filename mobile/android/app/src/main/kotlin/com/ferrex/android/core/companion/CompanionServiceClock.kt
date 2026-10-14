package com.ferrex.android.core.companion

import java.time.Instant

/** Bounds service time without a phone wall clock: start gives expiry upper bound, arrival gives issue lower bound. */
class CompanionServiceClock private constructor(private val serverAtStart: Instant, private val requestStartMillis: Long,
                                                private val responseArrivalMillis: Long) {
    fun instant(nowMillis: Long): Instant {
        require(nowMillis >= requestStartMillis)
        return serverAtStart.plusMillis(nowMillis - requestStartMillis)
    }
    fun deadline(iso: String): Long = Math.addExact(requestStartMillis,
        java.time.Duration.between(serverAtStart, Instant.parse(iso)).toMillis())
    fun issueInstant(nowMillis: Long): Instant {
        require(nowMillis >= responseArrivalMillis)
        return serverAtStart.plusMillis(nowMillis - responseArrivalMillis)
    }
    companion object {
        fun capture(serverTime: String, requestStartMillis: Long, responseArrivalMillis: Long = requestStartMillis): CompanionServiceClock {
            require(responseArrivalMillis >= requestStartMillis)
            return CompanionServiceClock(Instant.parse(serverTime), requestStartMillis, responseArrivalMillis)
        }
    }
}
