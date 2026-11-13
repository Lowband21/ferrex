package com.ferrex.android.core.playback

/** Device presentation only; changing it never launches or prepares a player. */
enum class PhonePlaybackOrientation {
    Portrait, Landscape, ReversePortrait, ReverseLandscape;

    companion object {
        /** Rotation is in Surface.ROTATION_* quarter turns, including naturally landscape displays. */
        fun fromDisplay(portrait: Boolean, rotation: Int): PhonePlaybackOrientation {
            val naturalPortrait = if (rotation % 2 == 0) portrait else !portrait
            return if (naturalPortrait) when (rotation) {
                1 -> Landscape
                2 -> ReversePortrait
                3 -> ReverseLandscape
                else -> Portrait
            } else when (rotation) {
                1 -> ReversePortrait
                2 -> ReverseLandscape
                3 -> Portrait
                else -> Landscape
            }
        }
    }
}

data class PhonePlaybackOrientationPreference(
    val locked: Boolean = true,
    val orientation: PhonePlaybackOrientation = PhonePlaybackOrientation.Landscape,
) {
    fun withLock(locked: Boolean, currentOrientation: PhonePlaybackOrientation) = copy(
        locked = locked,
        orientation = if (locked) currentOrientation else orientation,
    )
}
