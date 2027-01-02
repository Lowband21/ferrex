package com.ferrex.android.ui.detail

import androidx.compose.runtime.*
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.companion.wire.MediaId
import com.ferrex.android.core.companion.wire.WireUuid
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.watch.*
import com.ferrex.android.ui.components.RereadAfterOutage
import com.ferrex.presentation.core.DetailKind
import com.ferrex.presentation.core.WatchCommand
import com.ferrex.presentation.core.WatchFacts
import com.ferrex.presentation.core.WatchKnowledge
import kotlinx.coroutines.Deferred

/** The manual watch record's actions, each with the dispatch it runs (D11), and the facts Rust read. */
internal data class PhoneDetailManualWatch(val actions: List<Pair<DetailPageAction, (() -> Deferred<ManualWatchOutcome>)?>>,
    val facts: com.ferrex.presentation.core.DetailFacts? = null) {
    /** The dispatch for [action], when it is one of these and enabled. */
    fun dispatch(action: DetailPageAction): (() -> Deferred<ManualWatchOutcome>)? =
        actions.firstOrNull { it.first == action }?.second?.takeIf { action.enabled }
}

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

/** The page can render before its progress read starts. Keep absence quiet for this visit,
 * including the first composition. A different visit always gets its own completion flag. */
@Composable
internal fun rememberDetailWatchLoading(repository: WatchRepository?, detail: DetailLoadResult?, visit: Any,
    stillCurrent: () -> Boolean): Boolean {
    val loading = remember(repository, detail, visit) {
        mutableStateOf(repository != null && detail != null && detail !is DetailLoadResult.Missing)
    }
    LaunchedEffect(loading) {
        if (loading.value) {
            repository?.refreshDetailProgress(detail, stillCurrent)
            loading.value = false
        }
    }
    return loading.value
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
    RereadAfterOutage { if (target != null && visible && visitCurrent()) port?.refresh(listOf(target)) }
    return remember(port, target, visit, state) {
        if (port != null && target != null) port.presentation(target, visitCurrent) else null
    }
}

/**
 * D11 on the phone: the global watch record's facts go through the shared projection, so the
 * toggle (with "Updating…" while a write is pending), Undo last and Retry watch action come from
 * Rust with their Availability and copy. Global facts choose the toggle; ordinary
 * completion/Resume never supplies its revision.
 */
internal fun phoneDetailManualWatch(page: DetailPageModel, presentation: GlobalWatchPresentation?,
    networkEnabled: Boolean, dispatchAvailable: Boolean, networkMessage: String? = null): PhoneDetailManualWatch? {
    val route = page.route ?: return null
    val kind = when {
        page.kind == DetailPageKind.Movie && route.mediaType == BrowseMediaType.Movie -> MediaId.Kind.Movie
        page.kind == DetailPageKind.Episode && route.mediaType == BrowseMediaType.Episode -> MediaId.Kind.Episode
        else -> return null
    }
    val target = runCatching { MediaId(kind, WireUuid(route.mediaId)) }.getOrNull() ?: return null
    val displayed = presentation?.takeIf { it.target == target && it.item?.mediaId == target }
    val known = displayed?.item
    val phase = displayed?.operation?.phase
    val facts = WatchFacts(
        knowledge = when {
            known != null -> WatchKnowledge.Known(known.isWatched, serverProgress = false)
            presentation?.loading == true -> WatchKnowledge.Loading
            else -> WatchKnowledge.Unavailable
        },
        pending = phase == ManualWatchPhase.Sending,
        // The toggle needs a settled record and its callback for the direction Rust picks. While the
        // record is first read, Rust shows it waiting in its place.
        manual = dispatchAvailable && (known == null && presentation?.loading == true ||
            known != null && displayed != null && !displayed.loading &&
            (if (known.isWatched) displayed.markUnwatched else displayed.markWatched) != null),
        clear = false,
        undo = dispatchAvailable && displayed?.undo != null,
        failedWrite = dispatchAvailable && phase == ManualWatchPhase.RecoveryRequired && displayed?.recover != null,
    )
    val detailFacts = DetailPageActions.watchFacts(if (kind == MediaId.Kind.Movie) DetailKind.MOVIE else DetailKind.EPISODE,
        facts, networkEnabled, networkMessage)
    val actions = DetailPageActions.watchActions(detailFacts, target.id.value).mapNotNull { (action, command) ->
        val dispatch = when (command) {
            WatchCommand.MARK_WATCHED -> displayed?.markWatched
            WatchCommand.MARK_UNWATCHED -> displayed?.markUnwatched
            WatchCommand.UNDO -> displayed?.undo
            WatchCommand.RETRY_WRITE -> displayed?.recover
            // The page's own watch actions carry Retry watch state and Clear progress.
            WatchCommand.RELOAD, WatchCommand.CLEAR_PROGRESS -> return@mapNotNull null
        }
        action to dispatch
    }
    return PhoneDetailManualWatch(actions, detailFacts)
}
