package com.ferrex.android.core.playback

import android.app.Activity
import android.app.Application
import android.os.Bundle
import java.util.Collections
import java.util.IdentityHashMap

/** Process-owned UI presence for receiver admission, independent of phone/TV Activity implementations. */
internal class PlaybackActivityVisibility(private val changed: (Boolean) -> Unit) : Application.ActivityLifecycleCallbacks {
    private val started = Collections.newSetFromMap(IdentityHashMap<Activity, Boolean>())
    private var closed = false
    val visible: Boolean get() = started.isNotEmpty()

    override fun onActivityStarted(activity: Activity) {
        if (closed) return
        val before = visible
        started.add(activity)
        if (before != visible) changed(visible)
    }

    override fun onActivityStopped(activity: Activity) = remove(activity)
    override fun onActivityDestroyed(activity: Activity) = remove(activity)
    private fun remove(activity: Activity) {
        val before = visible
        started.remove(activity)
        if (before != visible) changed(visible)
    }

    fun close() {
        closed = true
        val before = visible
        started.clear()
        if (before) changed(false)
    }

    override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit
    override fun onActivityResumed(activity: Activity) = Unit
    override fun onActivityPaused(activity: Activity) = Unit
    override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
}
