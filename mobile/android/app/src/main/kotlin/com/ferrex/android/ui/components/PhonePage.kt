package com.ferrex.android.ui.components

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.launch

// Keep clearance in the scrollable tail, never in the viewport. Toggling
// the button must not move items or change a saved item index.
@Composable
private fun PaddingValues.withClearance(bottomInset: Dp = 0.dp) = PaddingValues(
    start = calculateStartPadding(LocalLayoutDirection.current),
    top = calculateTopPadding(),
    end = calculateEndPadding(LocalLayoutDirection.current),
    bottom = maxOf(calculateBottomPadding(), 72.dp + bottomInset),
)

@Composable
internal fun PhonePageColumn(
    modifier: Modifier = Modifier,
    state: LazyListState = rememberLazyListState(),
    listModifier: Modifier = Modifier,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    verticalArrangement: Arrangement.Vertical = Arrangement.Top,
    content: LazyListScope.() -> Unit,
) {
    Box(modifier, propagateMinConstraints = true) {
        // Compact sheets should still wrap short lists. Reserve the tail
        // as soon as scrolling is possible, including a restored position.
        val scrolls = state.canScrollForward || state.canScrollBackward || state.firstVisibleItemIndex > 0
        LazyColumn(listModifier, state, if (scrolls) contentPadding.withClearance() else contentPadding,
            verticalArrangement = verticalArrangement, content = content)
        PhoneBackToTop(state, state::depths) {
            // Bound the animated part of a long return. Don't compose and
            // request artwork for every intervening page.
            if (state.firstVisibleItemIndex > state.layoutInfo.visibleItemsInfo.size * 3) {
                state.scrollToItem(0, state.layoutInfo.viewportSize.height)
            }
            state.animateScrollToItem(0)
        }
    }
}

@Composable
internal fun PhonePageGrid(
    columns: GridCells,
    modifier: Modifier = Modifier,
    state: LazyGridState,
    gridModifier: Modifier = Modifier,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    verticalArrangement: Arrangement.Vertical = Arrangement.Top,
    horizontalArrangement: Arrangement.Horizontal = Arrangement.Start,
    bottomInset: Dp = 0.dp,
    showShortcut: Boolean = true,
    shortcutRightInset: Dp = 16.dp,
    content: LazyGridScope.() -> Unit,
) {
    Box(modifier, propagateMinConstraints = true) {
        val scrolls = state.canScrollForward || state.canScrollBackward || state.firstVisibleItemIndex > 0
        LazyVerticalGrid(columns, gridModifier, state, if (scrolls) contentPadding.withClearance(bottomInset) else contentPadding,
            verticalArrangement = verticalArrangement, horizontalArrangement = horizontalArrangement, content = content)
        if (showShortcut) PhoneBackToTop(state, state::depths, bottomInset, shortcutRightInset) {
            if (state.firstVisibleItemIndex > state.layoutInfo.visibleItemsInfo.size * 3) {
                state.scrollToItem(0, state.layoutInfo.viewportSize.height)
            }
            state.animateScrollToItem(0)
        }
    }
}

@Composable
internal fun BoxScope.PhoneBackToTop(
    owner: Any,
    depths: () -> Flow<PageDepth>,
    bottomInset: Dp = 0.dp,
    rightInset: Dp = 16.dp,
    scroll: suspend () -> Unit,
) = key(owner) {
    val shown by rememberBackToTopVisible(owner, depths)
    val jobs = rememberCoroutineScope()
    val duration = FerrexDesignTokens.Motion.SurfaceMillis
    Box(Modifier.matchParentSize().padding(bottom = bottomInset), contentAlignment = AbsoluteAlignment.BottomRight) {
        AnimatedVisibility(shown, enter = fadeIn(tween(duration)), exit = fadeOut(tween(duration))) {
            // Remove hit testing and semantics as soon as the fade out starts.
            val action = if (!shown) Modifier else Modifier
                .testTag("phone-back-to-top")
                .semantics { contentDescription = "Back to top" }
                .clickable(role = Role.Button) { jobs.launch { scroll() } }
            Box(Modifier.absolutePadding(left = 16.dp, top = 16.dp, right = rightInset, bottom = 16.dp)
                .size(48.dp).shadow(5.dp, CircleShape)
                .clip(CircleShape).background(ModernBrowseTheme.Drawer)
                .border(1.dp, ModernBrowseTheme.Teal.copy(alpha = .44f), CircleShape)
                .then(action), contentAlignment = Alignment.Center) {
                BrowseIcon("back-to-top", size = 24.dp, tint = ModernBrowseTheme.Teal)
            }
        }
    }
}
