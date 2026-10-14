package com.ferrex.android.ui.detail

import androidx.compose.runtime.*
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.wire.MediaId
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.watch.*
import kotlinx.coroutines.Deferred

internal data class PhoneDetailManualWatch(val action: DetailPageAction, val dispatch: (() -> Deferred<ManualWatchOutcome>)?)

/** Only the currently resolved concrete logical media can become a manual watch subject. */
internal fun phoneManualWatchTarget(detail: DetailLoadResult?): MediaId? {
    val route = detail?.route ?: return null
    val id = when (detail) {
        is DetailLoadResult.Movie -> detail.detail.id.takeIf { route.mediaType == BrowseMediaType.Movie }
        is DetailLoadResult.Episode -> detail.detail.id.takeIf { route.mediaType == BrowseMediaType.Episode }
        else -> null
    } ?: return null
    if (route.mediaId != id) return null
    return runCatching { MediaId(if (route.mediaType == BrowseMediaType.Movie) MediaId.Kind.Movie else MediaId.Kind.Episode, WireUuid(id)) }.getOrNull()
}

/** Read-only UI visit binding to the one repository port. It owns no watch state or operation. */
@Composable
internal fun rememberPhoneDetailGlobalWatch(port: GlobalWatchPresentationPort?, target: MediaId?, visit: Any,
    visible: Boolean, visitCurrent: () -> Boolean): GlobalWatchPresentation? {
    val empty = remember { mutableStateOf(GlobalWatchState()) }
    val state by port?.state?.collectAsState() ?: empty
    LaunchedEffect(port, target, visit, visible) {
        if (port != null && target != null && visible && visitCurrent()) port.refresh(listOf(target)).await()
    }
    return remember(port, target, visit, state) {
        if (port != null && target != null) port.presentation(target, visitCurrent) else null
    }
}

/** Global facts choose the manual action; ordinary completion/Resume never supplies its revision. */
internal fun phoneDetailManualWatch(page: DetailPageModel, presentation: GlobalWatchPresentation?,
    networkEnabled: Boolean, dispatchAvailable: Boolean): PhoneDetailManualWatch? {
    val route = page.route ?: return null
    val kind = when {
        page.kind == DetailPageKind.Movie && route.mediaType == BrowseMediaType.Movie -> MediaId.Kind.Movie
        page.kind == DetailPageKind.Episode && route.mediaType == BrowseMediaType.Episode -> MediaId.Kind.Episode
        else -> return null
    }
    val target = runCatching { MediaId(kind, WireUuid(route.mediaId)) }.getOrNull() ?: return null
    val displayed = presentation?.takeIf { it.target == target && it.item?.mediaId == target }
    val known = displayed?.item
    val clear = known?.isWatched == true
    val callback = if (known == null) null else if (clear) displayed?.markUnwatched else displayed?.markWatched
    val enabled = known != null && displayed?.loading == false && callback != null && dispatchAvailable && networkEnabled
    val reason = when {
        !networkEnabled -> "Watch changes unavailable while offline"
        presentation?.target != target -> "Watch state unavailable"
        known == null -> presentation?.error?.takeIf { it.isNotBlank() } ?: if (presentation?.loading == true) "Loading watch state" else "Watch state unavailable"
        else -> displayed?.operation?.message?.takeIf { it.isNotBlank() } ?: displayed?.error?.takeIf { it.isNotBlank() } ?: "Watch changes unavailable"
    }
    return PhoneDetailManualWatch(DetailPageAction(
        if (clear) DetailPageActionKind.MarkUnwatched else DetailPageActionKind.MarkWatched,
        if (known == null) "Watch state unavailable" else if (clear) "Mark unwatched" else "Mark watched",
        DetailActionRole.Secondary, enabled = enabled, disabledReason = reason.takeUnless { enabled },
        targetId = target.id.value, targetWatched = known?.let { !it.isWatched }), callback.takeIf { enabled })
}
