package com.ferrex.android.ui.home

import com.ferrex.android.core.companion.CompanionAuthority
import com.ferrex.android.core.companion.CompanionState
import com.ferrex.android.core.companion.ReceiverKey

/** The disposition belongs to the rendered Play entry, including through local preparation. */
internal data class PhonePlaybackDestination private constructor(
    val local: Boolean,
    private val authority: CompanionAuthority?,
    private val generation: Long,
    private val selectionSequence: Long,
    private val destination: ReceiverKey?,
    private val selected: ReceiverKey?,
) {
    fun isCurrent(state: CompanionState, currentlyLocal: Boolean): Boolean =
        local == currentlyLocal && authority == state.authority && generation == state.generation &&
            selectionSequence == state.selectionSequence && destination == state.destination?.key &&
            selected == state.selection?.target?.key

    companion object {
        fun capture(displayed: CompanionState, local: Boolean) = PhonePlaybackDestination(local, displayed.authority,
            displayed.generation, displayed.selectionSequence, displayed.destination?.key, displayed.selection?.target?.key)
    }
}
