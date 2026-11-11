package com.ferrex.android.core.collections

import com.ferrex.presentation.core.Authority
import java.util.concurrent.atomic.AtomicLong

private val testEpochs = AtomicLong()

/**
 * Test support: bind collection save as the app does for a native scope: the scope, and the
 * connection lifecycle's session for it (a new epoch for each new scope, as each new session has).
 */
fun CollectionSaveController.bind(authority: CollectionAuthority) {
    if (state.value.authority == authority) return
    scope(authority)
    bind(Authority(authority.userId, authority.serverUrl, testEpochs.incrementAndGet().toULong(), 0uL))
}
