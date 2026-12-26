package com.ferrex.android.ui.components

import android.content.Context

// Both entry points make the same promise, including when the last
// playable library is gone and erasure is only reachable in Account.
internal const val STORY_OPT_IN = "Let this server remember the parts you watch so you can replay earlier scenes. " +
    "When you pause or ask for a replay, Story can read embedded subtitles from those parts and show lines or captions. " +
    "You can turn Story off and erase these ranges at any time."
internal const val STORY_ERASE_WARNING = "Turn off Story and erase played ranges, saved Story edits and edit progress " +
    "for this account on all devices? Ordinary watch history stays intact."

// A device preference only. No account, title, quotes or scene data.
internal class StoryCardPreference(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("story-display-v1", Context.MODE_PRIVATE)
    var hidden: Boolean
        get() = prefs.getBoolean("hidden-on-pause", false)
        set(value) { prefs.edit().putBoolean("hidden-on-pause", value).apply() }
}

internal fun storyVisibilityLabel(hidden: Boolean) = if (hidden) "Show pause cards on this device"
    else "Hide pause cards on this device"
