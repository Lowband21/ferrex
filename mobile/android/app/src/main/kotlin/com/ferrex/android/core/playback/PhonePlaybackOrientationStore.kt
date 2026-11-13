package com.ferrex.android.core.playback

import android.content.Context

/** Unscoped device preference, deliberately excluded from backup and device transfer. */
internal class PhonePlaybackOrientationStore(context: Context) {
    private val preferences = context.applicationContext.getSharedPreferences("phone-playback-orientation-v1", Context.MODE_PRIVATE)

    fun read(): PhonePlaybackOrientationPreference {
        val orientation = preferences.getString("orientation", null)?.let { saved ->
            PhonePlaybackOrientation.entries.firstOrNull { it.name == saved }
        } ?: PhonePlaybackOrientation.Landscape
        return PhonePlaybackOrientationPreference(preferences.getBoolean("locked", true), orientation)
    }

    fun write(value: PhonePlaybackOrientationPreference) {
        preferences.edit().putBoolean("locked", value.locked).putString("orientation", value.orientation.name).apply()
    }
}
