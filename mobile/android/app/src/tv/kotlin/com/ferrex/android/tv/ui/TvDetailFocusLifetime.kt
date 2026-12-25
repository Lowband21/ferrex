package com.ferrex.android.tv.ui

import com.ferrex.android.core.detail.DetailPageModel
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.tvfocus.TvDetailFocusPolicy
import com.ferrex.android.ui.detail.DetailStagePresentation

/**
 * Back remains a safe target when a retained action, recovery block or media rail disappears. Every
 * row that takes focus is listed: a row missing here reads as gone, and landing on it would send the
 * remote back to Play.
 */
internal fun tvDetailPreferredSurface(page: DetailPageModel?, presentation: DetailStagePresentation?,
    last: String?, connectionEnabled: Boolean): String {
    val available = buildSet {
        add(TvDetailFocusPolicy.SURFACE_BACK)
        if (connectionEnabled) add(TvDetailFocusPolicy.SURFACE_CONNECTION)
        if (page?.actions?.zip(presentation?.actionShelf?.actions.orEmpty())?.any { (action, rendered) ->
                action.kind != DetailPageActionKind.Back && rendered.enabled } == true) add(TvDetailFocusPolicy.SURFACE_ACTIONS)
        presentation?.let { tvDetailVisibleSlabs(page, it) }?.forEach { slab ->
            if (page?.recovery?.actions?.zip(slab.actions)?.any { (action, rendered) ->
                    action.kind != DetailPageActionKind.Back && rendered.enabled } == true)
                add(TvDetailFocusPolicy.recoverySurface(slab.testTag))
        }
        if (page?.seasonSelector?.actions?.any { it.enabled } == true) add(TvDetailFocusPolicy.SURFACE_SEASON_ACTIONS)
        if (page?.parentLinks?.isNotEmpty() == true) add(TvDetailFocusPolicy.SURFACE_PARENTS)
        page?.rails?.filter { it.items.isNotEmpty() }?.forEach { add(TvDetailFocusPolicy.railSurface(it.stableKey)) }
    }
    return last?.takeIf { it in available } ?: TvDetailFocusPolicy.SURFACE_ACTIONS.takeIf { it in available } ?: TvDetailFocusPolicy.SURFACE_BACK
}

/** Healthy local bookkeeping is not a recovery destination; real errors keep their actions. */
internal fun tvDetailVisibleSlabs(page: DetailPageModel?, presentation: DetailStagePresentation) = presentation.slabs.filter { slab ->
    val freshness = page?.recovery?.freshness
    val loaded = page != null && page.emptyState == null
    val healthyCache = loaded && freshness?.kind in setOf(
        com.ferrex.android.core.detail.DetailFreshnessKind.Fresh,
        com.ferrex.android.core.detail.DetailFreshnessKind.Empty,
        com.ferrex.android.core.detail.DetailFreshnessKind.Syncing,
    ) && slab.title == freshness?.title
    !healthyCache && (slab.actions.isNotEmpty() || page?.emptyState != null ||
        slab.tone == com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone.Warning ||
        slab.tone == com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone.StaleOffline)
}.let { visible ->
    // Every slab shares page.recovery.actions. Present that shelf once and use
    // this same result for focus restoration so removed duplicates cannot trap focus.
    var recoveryShown = false
    visible.map { slab ->
        if (slab.actions.isEmpty()) slab
        else if (recoveryShown) slab.copy(actions = emptyList())
        else slab.also { recoveryShown = true }
    }
}
