package com.ferrex.android.tv.ui

import androidx.compose.runtime.*
import com.ferrex.android.core.collections.SharingKind
import com.ferrex.android.core.collections.SharingTarget
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.ui.sharing.LocalSharingSession
import com.ferrex.android.ui.sharing.VisibilityDialog

@Composable
internal fun tvVisibilityAction(
    target: SharingTarget,
    title: String,
    visibility: String?,
    enabled: Boolean,
    changed: () -> Unit = {},
): TvButtonAction? {
    val session = LocalSharingSession.current ?: return null
    var opened by remember(session, target) { mutableStateOf(false) }
    if (opened && session.current()) key(session, target) {
        VisibilityDialog(session, target, title, dismiss = { opened = false }) {
            opened = false
            if (target.kind == SharingKind.Collection) session.refreshCollection()
            changed()
        }
    }
    val label = when (visibility) {
        "private" -> "Visibility · Private"
        "shared" -> "Visibility · Shared"
        "public" -> "Visibility · Public"
        else -> "Visibility"
    }
    return TvButtonAction("visibility", label, TvActionRole.Cache, enabled) {
        if (session.current()) opened = true
    }
}
