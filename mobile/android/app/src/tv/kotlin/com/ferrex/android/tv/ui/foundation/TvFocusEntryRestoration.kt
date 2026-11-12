package com.ferrex.android.tv.ui.foundation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.core.tvfocus.TvFocusRestoreState

/** One composition entry owns its restoration, independently of incidental focus observations. */
@Stable
internal class TvFocusEntryRestoration(val history: TvFocusRestoreState) {
    var pending by mutableStateOf(true)
        private set
    private var target: TvFocusKey? = null

    fun expect(target: TvFocusKey) { if (pending) this.target = target }
    fun observed(target: TvFocusKey) { if (this.target == target) cancel() }
    fun accepts(target: TvFocusKey): Boolean = pending && this.target == target
    fun cancel() { pending = false }
}

/** A removed, focused surface may hand off focus without reviving cancelled entry restoration. */
@Stable
internal class TvGridDisappearanceRecovery(
    val owner: TvFocusEntryRestoration,
    val navigationGeneration: Long,
    val source: TvFocusKey,
    val history: TvFocusRestoreState,
) {
    var pending by mutableStateOf(true)
        private set
    private var target: TvFocusKey? = null

    fun expect(target: TvFocusKey) { if (pending) this.target = target }
    fun observed(target: TvFocusKey) { if (this.target == target) cancel() }
    fun accepts(target: TvFocusKey): Boolean = pending && this.target == target
    fun cancel() { pending = false }
}

@Composable
internal fun RememberTvFocusEntry(restorer: TvFocusRestorer) {
    val entry = remember(restorer) { restorer.beginEntry() }
    DisposableEffect(restorer, entry) { onDispose { restorer.endEntry(entry) } }
}

@Composable
internal fun RememberTvGridDisappearanceRecovery(restorer: TvFocusRestorer, hasCards: Boolean) {
    val allowed = LocalTvFocusAllowed.current
    SideEffect { restorer.gridCardPresenceChanged(hasCards, allowed) }
}

internal fun TvFocusRestorer.observeNavigationKey(key: Key, type: KeyEventType) {
    if (type == KeyEventType.KeyDown && key in entryNavigationKeys) cancelPendingFocusForNavigation()
}

private val entryNavigationKeys = setOf(
    Key.DirectionUp, Key.DirectionDown, Key.DirectionLeft, Key.DirectionRight,
    Key.DirectionCenter, Key.Enter, Key.NumPadEnter, Key.Back, Key.Escape,
)

/** Observe input before child focus movement/activation; leave normal key handling untouched. */
internal fun Modifier.cancelTvFocusEntryOnNavigation(restorer: TvFocusRestorer?): Modifier = onPreviewKeyEvent { event ->
    restorer?.observeNavigationKey(event.key, event.type)
    false
}
