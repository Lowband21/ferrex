package com.ferrex.android.core.detail

import com.ferrex.android.core.playback.elapsedNow
import com.ferrex.presentation.core.DetailFacts
import com.ferrex.presentation.core.DetailPageEvent
import com.ferrex.presentation.ffi.DetailPageHandle

/**
 * One detail surface's shared DetailPage controller (D17, I2). The host shows it the facts behind
 * the actions it renders, and a tap steps Activate with the revision of the view it was shown in:
 * Rust returns the action's effect only when that view is still current and the action is enabled
 * there, so a tap on a stale view, a disabled action or an absent one does nothing.
 */
internal class DetailPageSession {
    private val handle = DetailPageHandle()
    private var shown: DetailFacts? = null

    /** The revision of the view at [facts]; it is stepped only when the facts changed. */
    var revision: ULong = 0uL
        private set

    fun show(facts: DetailFacts): ULong {
        if (facts != shown) {
            shown = facts
            revision = handle.step(DetailPageEvent.Show(facts), elapsedNow()).revision
        }
        return revision
    }

    /** Steps a tap on [action] shown at [revision]; true when Rust returned its effect. */
    fun activate(revision: ULong, action: DetailPageAction): Boolean {
        val source = action.source ?: return false
        val effect = action.effect ?: return false
        return effect in handle.step(DetailPageEvent.Activate(revision, source), elapsedNow()).effects
    }
}
