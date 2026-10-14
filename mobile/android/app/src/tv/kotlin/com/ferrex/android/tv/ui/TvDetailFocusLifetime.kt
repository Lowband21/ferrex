package com.ferrex.android.tv.ui

import com.ferrex.android.core.detail.DetailPageModel
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.tvfocus.TvDetailFocusPolicy
import com.ferrex.android.ui.detail.DetailStagePresentation

/** Back remains a safe target when a retained action, recovery block or media rail disappears. */
internal fun tvDetailPreferredSurface(page: DetailPageModel?, presentation: DetailStagePresentation?,
    last: String?, connectionEnabled: Boolean): String {
    val available = buildSet {
        add(TvDetailFocusPolicy.SURFACE_BACK)
        if (connectionEnabled) add(TvDetailFocusPolicy.SURFACE_CONNECTION)
        if (page?.actions?.zip(presentation?.actionShelf?.actions.orEmpty())?.any { (action, rendered) ->
                action.kind != DetailPageActionKind.Back && rendered.enabled } == true) add(TvDetailFocusPolicy.SURFACE_ACTIONS)
        presentation?.slabs?.forEach { slab ->
            if (page?.recovery?.actions?.zip(slab.actions)?.any { (action, rendered) ->
                    action.kind != DetailPageActionKind.Back && rendered.enabled } == true)
                add(TvDetailFocusPolicy.recoverySurface(slab.testTag))
        }
        page?.rails?.filter { it.items.isNotEmpty() }?.forEach { add(TvDetailFocusPolicy.railSurface(it.stableKey)) }
    }
    return last?.takeIf { it in available } ?: TvDetailFocusPolicy.SURFACE_BACK
}
