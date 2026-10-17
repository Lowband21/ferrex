package com.ferrex.android.tv.ui

import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed

import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvControlPresentation
import com.ferrex.android.tv.ui.foundation.TvFocusableButton
import com.ferrex.android.tv.ui.foundation.TvFocusableStyle
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.tvCompactFocusViewport
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.components.statusTone
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theme.FerrexDesignTokens

@Composable
internal fun TvButtonRow(
    actions: List<TvButtonAction>,
    modifier: Modifier = Modifier,
    title: String? = null,
    supportingText: String? = null,
    focusRestorer: TvFocusRestorer? = null,
    surfaceKey: String = "actions",
    autoFocus: Boolean = false,
    compact: Boolean = false,
    entryFocusRequester: FocusRequester? = null,
    onMoveDown: (() -> Boolean)? = null,
    onMoveUp: (() -> Boolean)? = null,
) {
    if (actions.isEmpty()) return
    val keys = actions.map { it.key }
    val requesters = remember(keys) { actions.associate { it.key to FocusRequester() } }
    val enabledKeys = actions.filter { it.enabled }.map { it.key }
    val restoredKey = enabledKeys.firstOrNull()?.let { fallback ->
        focusRestorer?.restoreItem(surfaceKey, enabledKeys, fallback) ?: fallback
    }
    val focusAllowed = LocalTvFocusAllowed.current
    LaunchedEffect(focusAllowed, autoFocus, restoredKey, keys) {
        if (focusAllowed && autoFocus && restoredKey != null) {
            runCatching { (entryFocusRequester ?: requesters[restoredKey])?.requestFocus() }
        }
    }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag(FerrexQaTags.Tv.surface(surfaceKey)),
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
    ) {
        title?.let { TvSectionHeader(it) }
        supportingText?.takeIf { it.isNotBlank() }?.let {
            if (compact) TvCompactText(it, maxLines = 2) else TheaterPlateText(
                text = it,
                role = TheaterPlateTypographyRole.ActionSubtitle,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .then(if (compact) Modifier.tvCompactFocusViewport() else Modifier)
                .horizontalScroll(rememberScrollState())
                .then(if (compact) Modifier.padding(TvCompactGeometry.focusViewportInset) else Modifier)
                .onPreviewKeyEvent { event ->
                    event.type == KeyEventType.KeyDown && when (event.key) {
                        Key.DirectionDown -> onMoveDown?.invoke() ?: false
                        Key.DirectionUp -> onMoveUp?.invoke() ?: false
                        else -> false
                    }
                }
                .focusGroup(),
            horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Md),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            actions.forEach { action ->
                if (compact) TvCompactButton(
                    label = action.label,
                    onClick = action.onSelect,
                    enabled = action.enabled,
                    role = action.role,
                    focusRequester = if (action.key == restoredKey) entryFocusRequester ?: requesters[action.key] else requesters[action.key],
                    testTag = FerrexQaTags.Tv.action(surfaceKey, action.key),
                    onFocused = { focusRestorer?.record(surfaceKey, action.key) },
                    selected = action.selected,
                    modifier = Modifier.widthIn(min = 32.dp, max = 320.dp),
                ) else TvFocusableButton(
                    label = action.label,
                    onClick = action.onSelect,
                    enabled = action.enabled,
                    style = action.role.toFocusableStyle(),
                    tone = action.role.sharedActionRole.statusTone(),
                    focusRequester = requesters[action.key],
                    testTag = FerrexQaTags.Tv.action(surfaceKey, action.key),
                    onFocused = { focusRestorer?.record(surfaceKey, action.key) },
                    modifier = Modifier.widthIn(
                        min = FerrexDesignTokens.Tv.ActionMinWidth,
                        max = FerrexDesignTokens.Tv.ActionMaxWidth,
                    ),
                )
            }
        }
    }
}

@Composable
internal fun TvStateCopy(title: String, body: String, loading: Boolean = false, compact: Boolean = false) {
    if (compact) {
        Column(Modifier.fillMaxWidth(), verticalArrangement=Arrangement.spacedBy(4.dp)) {
            TvCompactText(title,TvCompactTextRole.Section)
            TvCompactText(if(loading) "$body Loading…" else body)
        }
        return
    }
    val isError = title.contains("failed", ignoreCase = true) || title.contains("unavailable", ignoreCase = true)
    FerrexStageSurface(
        variant = if (loading) FerrexStageSurfaceVariant.StatusSlab else FerrexStageSurfaceVariant.EmptyState,
        density = FerrexStageDensityFamily.TenFoot,
        tone = if (isError) FerrexStageSurfaceTone.Error else FerrexStageSurfaceTone.StaleOffline,
        modifier = Modifier.fillMaxWidth(),
        contentDescription = title,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs)) {
            TheaterPlateText(
                text = title,
                role = TheaterPlateTypographyRole.StatusTitle,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
            TheaterPlateText(
                text = if (loading) "$body Loading…" else body,
                role = TheaterPlateTypographyRole.StatusCopy,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
        }
    }
}

@Composable
internal fun TvCompactActionPanel(
    actions: List<TvActionPanelAction>,
    modifier: Modifier = Modifier,
    title: String? = null,
    supportingText: String? = null,
    focusRestorer: TvFocusRestorer? = null,
    surfaceKey: String = "actions",
    autoFocus: Boolean = true,
    buttonMaxWidth: androidx.compose.ui.unit.Dp = 420.dp,
    onFocusWithinChanged: (Boolean) -> Unit = {},
) {
    Column(modifier.fillMaxWidth(), verticalArrangement=Arrangement.spacedBy(8.dp)) {
        title?.let { TvCompactText(it,TvCompactTextRole.Section) }
        supportingText?.takeIf { it.isNotBlank() }?.let { TvCompactText(it) }
        TvActionPanel(actions=actions,focusRestorer=focusRestorer,surfaceKey=surfaceKey,autoFocus=autoFocus,
            buttonMaxWidth=buttonMaxWidth,presentation=TvControlPresentation.Compact,onFocusWithinChanged=onFocusWithinChanged)
    }
}

@Composable
internal fun TvSectionHeader(title: String) {
    TvCompactText(title, TvCompactTextRole.Section)
}

internal fun homeRowHeaderSurface(surfaceKey: String): String = "$surfaceKey:header"

/** The supplied callback is admitted by the root for a real collection destination. */
@Composable
internal fun TvHomeRowHeader(
    title: String,
    onSeeAll: (() -> Unit)?,
    focusRestorer: TvFocusRestorer,
    surfaceKey: String,
    autoFocus: Boolean,
) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        TvCompactText(title, TvCompactTextRole.Section, Modifier.weight(1f), maxLines = 2)
        if (onSeeAll != null) {
            val headerSurface = homeRowHeaderSurface(surfaceKey)
            val requester = remember(headerSurface) { FocusRequester() }
            val focusAllowed = LocalTvFocusAllowed.current
            LaunchedEffect(focusAllowed, autoFocus, headerSurface) {
                if (focusAllowed && autoFocus) runCatching { requester.requestFocus() }
            }
            TvCompactButton(
                label = "See all",
                onClick = onSeeAll,
                focusRequester = requester,
                testTag = FerrexQaTags.Tv.action(headerSurface, "see-all"),
                onFocused = { focusRestorer.record(headerSurface, "see-all") },
            )
        }
    }
}

@Composable
internal fun TvFullScreenSurface(
    paintBackground: Boolean = true,
    contentPadding: PaddingValues? = null,
    allowCompactFocusOverflow: Boolean = false,
    content: @Composable BoxScope.() -> Unit,
) {
    val expandFocusClip = allowCompactFocusOverflow && !paintBackground
    val ownBackground = paintBackground && !com.ferrex.android.core.appearance.LocalSelectedBackground.current
    val surface: @Composable () -> Unit = {
        Surface(
            modifier = Modifier.fillMaxSize()
                .then(if (expandFocusClip) Modifier.tvCompactFocusViewport() else Modifier),
            color = androidx.compose.ui.graphics.Color.Transparent,
            contentColor = com.ferrex.android.ui.theme.ModernBrowseTheme.Text,
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .then(if (expandFocusClip) Modifier.padding(TvCompactGeometry.focusViewportInset) else Modifier)
                    .windowInsetsPadding(WindowInsets.safeDrawing)
                    .padding(contentPadding ?: PaddingValues(
                        horizontal = FerrexDesignTokens.Space.ScreenTvHorizontal,
                        vertical = FerrexDesignTokens.Tv.FullScreenVerticalPadding,
                    )),
                content = content,
            )
        }
    }
    if (ownBackground) {
        com.ferrex.android.core.appearance.SelectedBackgroundHost(
            enabled = !androidx.compose.ui.platform.LocalInspectionMode.current,
            modifier = Modifier.background(com.ferrex.android.ui.theme.ModernBrowseTheme.Canvas),
        ) { surface() }
    } else surface()
}

internal fun TvActionRole.toFocusableStyle(): TvFocusableStyle = when (this) {
    TvActionRole.Primary,
    TvActionRole.Retry -> TvFocusableStyle.Primary
    TvActionRole.Destructive -> TvFocusableStyle.Destructive
    TvActionRole.Back,
    TvActionRole.Cache,
    TvActionRole.Recovery,
    TvActionRole.SettingsExit -> TvFocusableStyle.Secondary
}

internal data class TvButtonAction(
    val key: String,
    val label: String,
    val role: TvActionRole,
    val enabled: Boolean = true,
    val selected: Boolean = false,
    val onSelect: () -> Unit,
)
