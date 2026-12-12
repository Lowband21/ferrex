package com.ferrex.android.core.remote

import kotlin.random.Random

/** A single dropped socket gets the fast retry. If upgrades or Welcome
 * repeatedly fail, spread out the work until an actual round trip succeeds,
 * the network changes, or the owner starts a new session. */
internal class RemoteReconnect {
    private var due = 0L
    private var ceiling = 250L

    fun ready(now: Long) = now >= due

    fun lost(now: Long) {
        due = now + Random.nextLong(maxOf(250L, ceiling / 2), ceiling + 1)
        ceiling = minOf(8_000L, ceiling * 2)
    }

    fun reset() {
        due = 0L
        ceiling = 250L
    }
}
