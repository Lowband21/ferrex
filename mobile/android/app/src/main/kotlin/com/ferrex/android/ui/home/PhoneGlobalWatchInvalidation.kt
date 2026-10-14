package com.ferrex.android.ui.home

import com.ferrex.android.core.companion.wire.MediaId
import com.ferrex.android.core.watch.GlobalWatchPresentationPort

/** Existing Detail bus listener only: one current resolved target, with no mutation or new read owner. */
internal suspend fun refreshPhoneGlobalWatchAfterInvalidation(port: GlobalWatchPresentationPort?, target: MediaId?,
    callerCurrent: () -> Boolean) {
    if (port != null && target != null && callerCurrent()) port.refresh(listOf(target)).await()
}
