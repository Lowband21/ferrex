package com.ferrex.android.tv.ui

import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.ui.components.BrowseIcon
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
import androidx.compose.ui.unit.sp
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

private val TvCompactActionMinWidth = 32.dp
private val TvCompactActionMaxWidth = 320.dp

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
                    modifier = Modifier.widthIn(min = TvCompactActionMinWidth, max = TvCompactActionMaxWidth),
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

/** Stable row actions; removing an action falls back within this same header. */
internal fun homeRowHeaderKeys(description: String, canOpen: Boolean): List<String> = buildList {
    if (description.isNotBlank()) add("info")
    if (canOpen) add("see-all")
}

/** Icons keep the row's actual description and admitted collection destination on demand. */
@Composable
internal fun TvHomeRowHeader(
    title: String,
    onSeeAll: (() -> Unit)?,
    focusRestorer: TvFocusRestorer,
    surfaceKey: String,
    autoFocus: Boolean,
    description: String = "",
    /**
     * The focused card's full line (title, then its details) where a compact tier shortens it on the
     * card: the one-line Continue Watching at 4 rows.
     */
    focusedLine: Pair<String, String>? = null,
) {
    val headerSurface = homeRowHeaderSurface(surfaceKey)
    val keys = homeRowHeaderKeys(description, onSeeAll != null)
    val infoRequester = remember(headerSurface) { FocusRequester() }
    val allRequester = remember(headerSurface) { FocusRequester() }
    var infoOpen by remember(headerSurface) { mutableStateOf(false) }
    var restoreInfo by remember(headerSurface) { mutableIntStateOf(0) }
    val focusAllowed = LocalTvFocusAllowed.current
    LaunchedEffect(focusAllowed, autoFocus, headerSurface, keys, restoreInfo) {
        if (focusAllowed && !infoOpen && (autoFocus || restoreInfo > 0) && keys.isNotEmpty()) {
            val item = if (restoreInfo > 0 && "info" in keys) "info" else
                focusRestorer.restoreItem(headerSurface, keys, keys.first())
            runCatching { (if (item == "info") infoRequester else allRequester).requestFocus() }
            restoreInfo = 0
        }
    }
    // One line tall: the actions are icon cells the height of the title line, not 48dp boxes. Inside
    // Home the row metrics size the line, so the header is exactly its slot of the shelf pitch.
    val rowMetrics = LocalTvRowMetrics.current
    val cell = rowMetrics?.header?.tvPx() ?: (with(androidx.compose.ui.platform.LocalDensity.current) {
        TvCompactTextRole.Section.lineHeight.sp.toDp()
    } + 2.dp)
    val icon = rowMetrics?.let { (it.headerLine * 0.7f).toInt().tvPx() } ?: 16.dp
    val iconTint = if (rowMetrics != null) com.ferrex.android.ui.theme.ModernBrowseTheme.Muted else com.ferrex.android.ui.theme.ModernBrowseTheme.Text
    val cellPresentation = TvControlPresentation.Compact.copy(minHeight = cell, contentPadding = PaddingValues(4.dp))
    val sidePadding = rowMetrics?.let { PaddingValues(start = it.railStart.tvPx(), end = it.railStart.tvPx()) }
        ?: TvCompactGeometry.homeLabelPadding
    Row(Modifier.fillMaxWidth().then(if (rowMetrics != null) Modifier.height(cell) else Modifier).padding(sidePadding),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            if (rowMetrics != null) {
                androidx.compose.material3.Text(title, Modifier.weight(1f, fill = false),
                    color = com.ferrex.android.ui.theme.ModernBrowseTheme.Text,
                    style = tvRowTextStyle(rowMetrics, TvCompactTextRole.Section), maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            } else {
                TvCompactText(title, TvCompactTextRole.Section, Modifier.weight(1f, fill = false), maxLines = 1)
            }
            if ("info" in keys) TvCompactButton(
                label = "About $title", contentDescription = "About $title",
                modifier = Modifier.size(cell).focusProperties { if (onSeeAll != null) right = allRequester },
                presentation = cellPresentation,
                onClick = { infoOpen = true }, focusRequester = infoRequester,
                testTag = FerrexQaTags.Tv.action(headerSurface, "info"),
                onFocused = { focusRestorer.record(headerSurface, "info") },
            ) { TvRowInfoIcon(icon, iconTint) }
            if (focusedLine != null && rowMetrics != null) Row(Modifier.weight(1f, fill = false).padding(start = 4.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(Modifier.size(width = 1.dp, height = rowMetrics.headerLine.tvPx())
                    .background(com.ferrex.android.ui.theme.ModernBrowseTheme.Muted.copy(alpha = .35f)))
                androidx.compose.material3.Text(focusedLine.first, Modifier.weight(1f, fill = false),
                    color = com.ferrex.android.ui.theme.ModernBrowseTheme.Text,
                    style = tvRowTextStyle(rowMetrics, TvCompactTextRole.WideTitle), maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                if (focusedLine.second.isNotBlank()) androidx.compose.material3.Text(focusedLine.second,
                    Modifier.weight(1f, fill = false), color = com.ferrex.android.ui.theme.ModernBrowseTheme.Muted,
                    style = tvRowTextStyle(rowMetrics, TvCompactTextRole.Metadata), maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            }
        }
        if (onSeeAll != null) TvCompactButton(
            label = "See all $title", contentDescription = "See all $title", onClick = onSeeAll,
            modifier = Modifier.size(cell).focusProperties { if ("info" in keys) left = infoRequester },
            presentation = cellPresentation,
            focusRequester = allRequester, testTag = FerrexQaTags.Tv.action(headerSurface, "see-all"),
            onFocused = { focusRestorer.record(headerSurface, "see-all") },
        ) { BrowseIcon("browse", size = icon, tint = iconTint) }
    }
    if (infoOpen && description.isNotBlank()) {
        fun closeInfo() { infoOpen = false; restoreInfo++ }
        Dialog(onDismissRequest = ::closeInfo, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            val descriptionRequester = remember { FocusRequester() }
            val descriptionScroll = rememberScrollState()
            val dialogScope = rememberCoroutineScope()
            var readingFocused by remember { mutableStateOf(false) }
            val stepPixels = with(androidx.compose.ui.platform.LocalDensity.current) { 72.dp.toPx() }
            LaunchedEffect(Unit) { descriptionRequester.requestFocus() }
            Surface(color = com.ferrex.android.ui.theme.ModernBrowseTheme.Drawer,
                contentColor = com.ferrex.android.ui.theme.ModernBrowseTheme.Text) {
                // Footer focus must not scroll the beginning of the information
                // away. The bounded reading viewport owns only its own scroll.
                Column(Modifier.widthIn(max = 420.dp).heightIn(max = 360.dp).padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    TvCompactText(title, TvCompactTextRole.Section)
                    Box(Modifier.fillMaxWidth().weight(1f, fill = false)
                        .focusRequester(descriptionRequester)
                        .onFocusChanged { readingFocused = it.isFocused }
                        .border(1.dp, if (readingFocused) com.ferrex.android.ui.theme.ModernBrowseTheme.Teal else
                            androidx.compose.ui.graphics.Color.Transparent, TvCompactGeometry.artShape)
                        .onPreviewKeyEvent { event ->
                            val delta = when {
                                event.key == Key.DirectionDown && descriptionScroll.canScrollForward -> stepPixels
                                event.key == Key.DirectionUp && descriptionScroll.canScrollBackward -> -stepPixels
                                else -> 0f
                            }
                            if (event.type == KeyEventType.KeyDown && delta != 0f) {
                                dialogScope.launch { descriptionScroll.scrollBy(delta) }; true
                            } else false
                        }
                        .focusable()
                        .verticalScroll(descriptionScroll)
                        .padding(4.dp)
                        .testTag(FerrexQaTags.Tv.action(headerSurface, "info-reading"))) {
                        TvCompactText(description)
                    }
                    TvCompactButton("Close", ::closeInfo, modifier = Modifier.heightIn(min = 48.dp),
                        testTag = FerrexQaTags.Tv.action(headerSurface, "info-close"))
                }
            }
        }
    }
}

@Composable
private fun TvRowInfoIcon(iconSize: androidx.compose.ui.unit.Dp = 16.dp,
    color: androidx.compose.ui.graphics.Color = com.ferrex.android.ui.theme.ModernBrowseTheme.Text) {
    androidx.compose.foundation.Canvas(Modifier.size(iconSize)) {
        val stroke = 1.1.dp.toPx()
        drawCircle(color, radius = size.minDimension / 2 - stroke, style = androidx.compose.ui.graphics.drawscope.Stroke(stroke))
        drawCircle(color, radius = stroke / 1.5f, center = androidx.compose.ui.geometry.Offset(size.width / 2, size.height * .30f))
        drawLine(color, androidx.compose.ui.geometry.Offset(size.width / 2, size.height * .46f),
            androidx.compose.ui.geometry.Offset(size.width / 2, size.height * .72f), strokeWidth = stroke,
            cap = androidx.compose.ui.graphics.StrokeCap.Round)
    }
}

@Composable
internal fun TvFullScreenSurface(
    paintBackground: Boolean = true,
    contentPadding: PaddingValues? = null,
    allowCompactFocusOverflow: Boolean = false,
    edgeToEdge: Boolean = false,
    content: @Composable BoxScope.() -> Unit,
) {
    val expandFocusClip = allowCompactFocusOverflow && !paintBackground && !edgeToEdge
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
                    .then(if (edgeToEdge) Modifier else Modifier.windowInsetsPadding(WindowInsets.safeDrawing))
                    .padding(contentPadding ?: PaddingValues(0.dp)),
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
