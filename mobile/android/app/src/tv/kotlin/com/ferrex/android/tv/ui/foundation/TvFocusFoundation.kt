package com.ferrex.android.tv.ui.foundation

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.layout.layout
import androidx.compose.ui.graphics.drawscope.Stroke
import com.ferrex.android.ui.theme.ModernBrowseTheme
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.TextUnit
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.core.tvfocus.TvFocusRestoreState
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.components.colors
import com.ferrex.android.ui.components.statusTone
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.TvFocusTreatmentRole

val LocalTvFocusAllowed = compositionLocalOf { true }

@Stable
class TvFocusRestorer internal constructor(
    val screen: String,
    initialState: TvFocusRestoreState = TvFocusRestoreState(),
) {
    var state by mutableStateOf(initialState)
        private set
    // Snapshot-backed so derived reads of restorationState/gridRestorationPending observe entry
    // begin/end even when the focus history itself is unchanged (e.g. a fresh entry over equal history).
    private var entry by mutableStateOf<TvFocusEntryRestoration?>(null)
    private var recovery by mutableStateOf<TvGridDisappearanceRecovery?>(null)
    private var navigationGeneration = 0L
    private var hadGridCards: Boolean? = null
    private var emptyActionsFocused = false

    // Focus history remains truthful while automatic toolbar focus cannot replace an entry target.
    internal val restorationState: TvFocusRestoreState
        get() = entry?.takeIf { it.pending }?.history ?: pendingGridRecovery?.history ?: state
    internal val gridRestorationPending: Boolean get() = entry?.pending == true
    internal val pendingGridRecovery: TvGridDisappearanceRecovery? get() = recovery?.takeIf { it.pending }
    internal val currentFocusEntry: TvFocusEntryRestoration? get() = entry

    internal fun beginEntry(): TvFocusEntryRestoration = TvFocusEntryRestoration(state).also {
        entry?.cancel()
        recovery?.cancel()
        recovery = null
        hadGridCards = null
        emptyActionsFocused = false
        entry = it
    }

    internal fun endEntry(owner: TvFocusEntryRestoration) {
        owner.cancel()
        if (entry === owner) {
            entry = null
            recovery?.cancel()
            recovery = null
            hadGridCards = null
            emptyActionsFocused = false
        }
    }

    internal fun cancelPendingEntry() { entry?.cancel() }

    internal fun cancelPendingFocusForNavigation() {
        navigationGeneration++
        cancelPendingEntry()
        recovery?.cancel()
    }

    internal fun observeEmptyActionsFocus(owner: TvFocusEntryRestoration?, focused: Boolean) {
        if (owner != null && entry === owner) emptyActionsFocused = focused
    }

    internal fun gridCardPresenceChanged(hasCards: Boolean, allowed: Boolean = true) {
        val previous = hadGridCards
        hadGridCards = hasCards
        if (!hasCards || !allowed) { recovery?.cancel(); return }
        val owner = entry ?: return
        if (previous != false || owner.pending || !emptyActionsFocused) return
        val source = state.lastTarget(screen)?.takeIf { it.surface == TvGridFocusPolicy.SURFACE_EMPTY_ACTIONS } ?: return
        recovery?.cancel()
        recovery = TvGridDisappearanceRecovery(owner, navigationGeneration, source, state)
    }

    internal fun expectGridFocus(target: TvFocusKey): TvFocusEntryRestoration? =
        entry?.takeIf { it.pending }?.also { it.expect(target) }

    internal fun acceptsGridFocus(owner: TvFocusEntryRestoration, target: TvFocusKey): Boolean =
        entry === owner && owner.accepts(target)

    internal fun expectRecoveryFocus(target: TvFocusKey): TvGridDisappearanceRecovery? =
        pendingGridRecovery?.takeIf { target.surface == TvGridFocusPolicy.SURFACE_CARDS && entry === it.owner }
            ?.also { it.expect(target) }

    internal fun acceptsRecoveryFocus(owner: TvGridDisappearanceRecovery, target: TvFocusKey): Boolean =
        recovery === owner && entry === owner.owner && navigationGeneration == owner.navigationGeneration && owner.accepts(target)

    fun record(surface: String, item: String) {
        val target = TvFocusKey(screen = screen, surface = surface, item = item)
        state = state.record(target)
        entry?.observed(target)
        recovery?.observed(target)
    }

    fun restoreItem(
        surface: String,
        availableItems: Collection<String>,
        fallbackItem: String,
    ): String = restorationState.restore(
        screen = screen,
        surface = surface,
        availableItems = availableItems,
        fallbackItem = fallbackItem,
    ).target.item
}

@Composable
fun rememberTvFocusRestorer(screen: String): TvFocusRestorer = remember(screen) { TvFocusRestorer(screen) }

@Composable
fun TvScaffold(
    modifier: Modifier = Modifier,
    contentMaxWidth: Dp = FerrexDesignTokens.Tv.FormActionMaxWidth,
    horizontalPadding: Dp = FerrexDesignTokens.Space.ScreenTvHorizontal,
    verticalPadding: Dp = FerrexDesignTokens.Space.ScreenTvVertical,
    verticalArrangement: Arrangement.Vertical = Arrangement.Center,
    horizontalAlignment: Alignment.Horizontal = Alignment.CenterHorizontally,
    scrollable: Boolean = false,
    retainedScrollState: ScrollState? = null,
    paintBackground: Boolean = true,
    content: @Composable ColumnScope.() -> Unit,
) {
    val ownBackground = paintBackground && !com.ferrex.android.core.appearance.LocalSelectedBackground.current
    val surface: @Composable () -> Unit = {
        Surface(
            modifier = modifier.fillMaxSize(),
            color = androidx.compose.ui.graphics.Color.Transparent,
            contentColor = com.ferrex.android.ui.theme.ModernBrowseTheme.Text,
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .windowInsetsPadding(WindowInsets.safeDrawing)
                    .padding(horizontal = horizontalPadding, vertical = verticalPadding),
                contentAlignment = Alignment.Center,
            ) {
                val columnModifier = if (scrollable) {
                    Modifier
                        .widthIn(max = contentMaxWidth)
                        .fillMaxSize()
                        .verticalScroll(retainedScrollState ?: rememberScrollState())
                } else {
                    Modifier
                        .widthIn(max = contentMaxWidth)
                        .fillMaxWidth()
                }
                Column(
                    modifier = columnModifier,
                    horizontalAlignment = horizontalAlignment,
                    verticalArrangement = verticalArrangement,
                    content = content,
                )
            }
        }
    }
    if (ownBackground) {
        com.ferrex.android.core.appearance.SelectedBackgroundHost(
            enabled = !androidx.compose.ui.platform.LocalInspectionMode.current,
            modifier = Modifier.background(com.ferrex.android.ui.theme.ModernBrowseTheme.Canvas),
        ) { surface() }
    } else surface()
}

@Composable
fun TvTitle(title: String, subtitle: String, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.displaySmall,
            color = MaterialTheme.colorScheme.primary,
            fontWeight = FontWeight.Bold,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Md))
        Text(
            text = subtitle,
            style = MaterialTheme.typography.titleLarge,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xxxl))
    }
}

enum class TvFocusableStyle(val defaultActionRole: FerrexActionRole) {
    Primary(FerrexActionRole.Primary),
    Secondary(FerrexActionRole.Secondary),
    Destructive(FerrexActionRole.DestructiveReset),
}

/** Opt-in metrics for approved compact browse surfaces; existing detail/player defaults remain. */
data class TvControlPresentation(
    val minHeight: Dp,
    val contentPadding: PaddingValues,
    val textSize: TextUnit,
    val gap: Dp,
) {
    companion object {
        val Compact = TvControlPresentation(32.dp, PaddingValues(horizontal = 8.dp, vertical = 4.dp), 12.sp, 8.dp)
    }
}

/** Give a clipped viewport room for the separate outline without moving its controls. */
fun Modifier.tvCompactFocusViewport(): Modifier = layout { measurable, constraints ->
    val gutter = 4.5.dp.roundToPx()
    val expanded = constraints.copy(
        minWidth = constraints.minWidth + gutter * 2,
        maxWidth = if (constraints.hasBoundedWidth) constraints.maxWidth + gutter * 2 else constraints.maxWidth,
        minHeight = constraints.minHeight + gutter * 2,
        maxHeight = if (constraints.hasBoundedHeight) constraints.maxHeight + gutter * 2 else constraints.maxHeight,
    )
    val placeable = measurable.measure(expanded)
    layout((placeable.width - gutter * 2).coerceAtLeast(0), (placeable.height - gutter * 2).coerceAtLeast(0)) {
        placeable.placeRelative(-gutter, -gutter)
    }
}

@Composable
fun TvFocusableSurface(
    onClick: () -> Unit,
    semanticLabel: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    style: TvFocusableStyle = TvFocusableStyle.Secondary,
    tone: FerrexStatusTone = style.defaultActionRole.statusTone(),
    focusRequester: FocusRequester? = null,
    minHeight: Dp = FerrexDesignTokens.Focus.TvButtonMinHeight,
    focusTreatmentRole: TvFocusTreatmentRole = TvFocusTreatmentRole.Action,
    contentPadding: PaddingValues = PaddingValues(
        horizontal = FerrexDesignTokens.Space.Xxl,
        vertical = FerrexDesignTokens.Space.Md,
    ),
    testTag: String? = null,
    onFocused: () -> Unit = {},
    compact: Boolean = false,
    selected: Boolean = false,
    containerColor: Color? = null,
    contentColor: Color? = null,
    presentation: TvControlPresentation? = null,
    containerShape: Shape? = null,
    showFocusDecoration: Boolean = true,
    onFocusStateChanged: (Boolean) -> Unit = {},
    content: @Composable RowScope.() -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    val useCompact = compact || presentation != null
    val focusTreatment = FerrexDesignTokens.Focus.tvTreatment(focusTreatmentRole)
    val scale by animateFloatAsState(
        targetValue = if (useCompact) 1f else if (focused) focusTreatment.focusedScale else focusTreatment.restingScale,
        animationSpec = tween(FerrexDesignTokens.Motion.FocusMillis),
        label = "tvFocusableScale",
    )
    val shape = containerShape ?: if (useCompact) RoundedCornerShape(4.dp) else FerrexDesignTokens.Shapes.FocusSurface
    val toneColors = tone.colors()
    val colors = tvFocusableColors(style = style, tone = tone, focused = focused, enabled = enabled)
    val border = when {
        useCompact || !showFocusDecoration -> null
        focused -> BorderStroke(focusTreatment.focusedBorder, toneColors.accent)
        focusTreatment.restingBorder.value > 0f && enabled -> BorderStroke(
            focusTreatment.restingBorder,
            toneColors.border.copy(alpha = 0.58f),
        )
        focusTreatment.restingBorder.value > 0f -> BorderStroke(
            focusTreatment.restingBorder,
            MaterialTheme.colorScheme.onSurface.copy(alpha = 0.12f),
        )
        else -> null
    }

    Surface(
        modifier = modifier
            .heightIn(min = presentation?.minHeight ?: minHeight)
            .then(if (testTag != null) Modifier.testTag(testTag) else Modifier)
            .then(if (focusRequester != null) Modifier.focusRequester(focusRequester) else Modifier)
            .onFocusChanged {
                focused = it.isFocused
                onFocusStateChanged(it.isFocused)
                if (it.isFocused) onFocused()
            }
            .scale(scale)
            .drawWithContent {
                drawContent()
                if (useCompact && focused && showFocusDecoration) {
                    val width = 1.5.dp.toPx()
                    val gap = 3.dp.toPx() + width / 2
                    drawRoundRect(ModernBrowseTheme.Teal, Offset(-gap, -gap), Size(size.width + gap * 2, size.height + gap * 2),
                        cornerRadius = CornerRadius(4.dp.toPx() + gap), style = Stroke(width))
                }
                if (useCompact && selected) drawLine(ModernBrowseTheme.Teal, Offset(0f, size.height - 1.dp.toPx()), Offset(size.width, size.height - 1.dp.toPx()), 2.dp.toPx())
            }
            .tvRemoteActivation(enabled = enabled, onActivate = onClick)
            .semantics(mergeDescendants = true) {
                role = Role.Button
                contentDescription = semanticLabel
                if (enabled) {
                    onClick(label = semanticLabel) {
                        onClick()
                        true
                    }
                } else {
                    disabled()
                }
            }
            .focusable(enabled = enabled),
        shape = shape,
        color = containerColor ?: if (useCompact) Color.Transparent else colors.container,
        contentColor = contentColor ?: if (useCompact) {
            if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .4f) else if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text
        } else colors.content,
        border = border,
        tonalElevation = if (focused && !useCompact) focusTreatment.focusedElevation else FerrexDesignTokens.Space.None,
    ) {
        Row(
            modifier = Modifier.padding(presentation?.contentPadding ?: contentPadding),
            horizontalArrangement = Arrangement.Center,
            verticalAlignment = Alignment.CenterVertically,
            content = content,
        )
    }
}

@Composable
fun TvFocusableButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    style: TvFocusableStyle = TvFocusableStyle.Secondary,
    tone: FerrexStatusTone = style.defaultActionRole.statusTone(),
    focusRequester: FocusRequester? = null,
    focusTreatmentRole: TvFocusTreatmentRole = TvFocusTreatmentRole.Action,
    contentDescription: String = label,
    testTag: String? = null,
    onFocused: () -> Unit = {},
    minHeight: Dp = FerrexDesignTokens.Focus.TvButtonMinHeight,
    contentPadding: PaddingValues = PaddingValues(horizontal = FerrexDesignTokens.Space.Xxl, vertical = FerrexDesignTokens.Space.Md),
    compact: Boolean = false,
    selected: Boolean = false,
    containerColor: Color? = null,
    contentColor: Color? = null,
    presentation: TvControlPresentation? = null,
    content: @Composable RowScope.() -> Unit = {
        Text(label, style = MaterialTheme.typography.titleMedium.let { if (presentation != null) it.copy(fontSize = presentation.textSize) else it }, fontWeight = FontWeight.SemiBold)
    },
) {
    TvFocusableSurface(
        onClick = onClick,
        semanticLabel = contentDescription,
        modifier = modifier,
        enabled = enabled,
        style = style,
        tone = tone,
        focusRequester = focusRequester,
        focusTreatmentRole = focusTreatmentRole,
        testTag = testTag,
        onFocused = onFocused,
        minHeight = minHeight, contentPadding = contentPadding,
        compact = compact, selected = selected, containerColor = containerColor, contentColor = contentColor, presentation = presentation,
        content = content,
    )
}

enum class TvActionRole(val sharedActionRole: FerrexActionRole) {
    Primary(FerrexActionRole.Primary),
    Retry(FerrexActionRole.Retry),
    Back(FerrexActionRole.Secondary),
    Cache(FerrexActionRole.Cache),
    Recovery(FerrexActionRole.Secondary),
    SettingsExit(FerrexActionRole.Secondary),
    Destructive(FerrexActionRole.DestructiveReset),
}

data class TvActionPanelAction(
    val key: String,
    val label: String,
    val role: TvActionRole,
    val enabled: Boolean = true,
    val busy: Boolean = false,
    val contentDescription: String = label,
    val onSelect: () -> Unit,
) {
    init {
        require(key.isNotBlank()) { "key must not be blank" }
        require(label.isNotBlank()) { "label must not be blank" }
        require(contentDescription.isNotBlank()) { "contentDescription must not be blank" }
    }
}

@Composable
fun TvActionPanel(
    actions: List<TvActionPanelAction>,
    modifier: Modifier = Modifier,
    title: String? = null,
    supportingText: String? = null,
    focusRestorer: TvFocusRestorer? = null,
    surfaceKey: String = "actions",
    autoFocus: Boolean = true,
    buttonMaxWidth: Dp = FerrexDesignTokens.Tv.ActionPanelMaxWidth,
    presentation: TvControlPresentation? = null,
    onFocusWithinChanged: (Boolean) -> Unit = {},
) {
    if (actions.isEmpty()) return

    val keys = actions.map { it.key }
    val requesters = remember(keys) { actions.associate { it.key to FocusRequester() } }
    val enabledActions = actions.filter { it.enabled && !it.busy }
    val fallbackKey = enabledActions.firstOrNull()?.key
    val restoredKey = fallbackKey?.let { fallback ->
        focusRestorer?.restoreItem(
            surface = surfaceKey,
            availableItems = enabledActions.map { it.key },
            fallbackItem = fallback,
        ) ?: fallback
    }

    androidx.compose.runtime.LaunchedEffect(autoFocus, keys, restoredKey) {
        if (autoFocus && restoredKey != null) {
            runCatching {
                (requesters[restoredKey] ?: requesters[fallbackKey])?.requestFocus()
            }
        }
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag(FerrexQaTags.Tv.surface(surfaceKey))
            .onFocusChanged { onFocusWithinChanged(it.hasFocus) }
            .focusGroup(),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(presentation?.gap ?: FerrexDesignTokens.Space.Md),
    ) {
        title?.let {
            TheaterPlateText(
                text = it,
                role = TheaterPlateTypographyRole.RecoveryTitle,
                densityRole = TheaterPlateDensityRole.Tv1080p,
                textAlign = TextAlign.Center,
            )
        }
        supportingText?.takeIf { it.isNotBlank() }?.let {
            TheaterPlateText(
                text = it,
                role = TheaterPlateTypographyRole.RecoveryCopy,
                densityRole = TheaterPlateDensityRole.Tv1080p,
                textAlign = TextAlign.Center,
            )
        }
        actions.forEach { action ->
            val actionTone = action.role.statusTone()
            TvFocusableButton(
                label = action.label,
                enabled = action.enabled && !action.busy,
                style = action.role.focusableStyle(),
                tone = actionTone,
                focusTreatmentRole = action.role.focusTreatmentRole(),
                contentDescription = action.contentDescription,
                onClick = action.onSelect,
                presentation = presentation,
                focusRequester = requesters[action.key],
                testTag = FerrexQaTags.Tv.action(surfaceKey, action.key),
                onFocused = { focusRestorer?.record(surface = surfaceKey, item = action.key) },
                modifier = Modifier
                    .widthIn(max = buttonMaxWidth)
                    .fillMaxWidth(),
            ) {
                if (action.busy) {
                    CircularProgressIndicator(
                        modifier = Modifier
                            .padding(end = FerrexDesignTokens.Space.Md)
                            .size(FerrexDesignTokens.Space.Xxl),
                        color = actionTone.colors().accent,
                        strokeWidth = FerrexDesignTokens.Focus.TvRestingBorder,
                    )
                }
                Text(action.label, style = MaterialTheme.typography.titleMedium.let { if (presentation != null) it.copy(fontSize = presentation.textSize) else it }, fontWeight = FontWeight.SemiBold)
            }
        }
    }
}

private data class TvFocusableColors(
    val container: Color,
    val content: Color,
)

@Composable
private fun tvFocusableColors(
    style: TvFocusableStyle,
    tone: FerrexStatusTone,
    focused: Boolean,
    enabled: Boolean,
): TvFocusableColors {
    val scheme = MaterialTheme.colorScheme
    if (!enabled) {
        return TvFocusableColors(
            container = Color.Transparent,
            content = scheme.onSurface.copy(alpha = FerrexDesignTokens.StatusAlpha.DisabledContent),
        )
    }

    val semanticColors = tone.colors()
    return when (style) {
        TvFocusableStyle.Primary -> TvFocusableColors(
            container = if (focused) scheme.primary else semanticColors.container.copy(alpha = 0.82f),
            content = if (focused) scheme.onPrimary else semanticColors.content,
        )
        TvFocusableStyle.Secondary -> TvFocusableColors(
            container = if (focused) semanticColors.container.copy(alpha = 0.92f) else Color.Transparent,
            content = semanticColors.content,
        )
        TvFocusableStyle.Destructive -> TvFocusableColors(
            container = if (focused) scheme.error else semanticColors.container,
            content = if (focused) scheme.onError else semanticColors.content,
        )
    }
}

private fun TvActionRole.statusTone(): FerrexStatusTone = sharedActionRole.statusTone()

private fun TvActionRole.focusableStyle(): TvFocusableStyle = when (this) {
    TvActionRole.Primary,
    TvActionRole.Retry -> TvFocusableStyle.Primary
    TvActionRole.Destructive -> TvFocusableStyle.Destructive
    TvActionRole.Back,
    TvActionRole.Cache,
    TvActionRole.Recovery,
    TvActionRole.SettingsExit -> TvFocusableStyle.Secondary
}

private fun TvActionRole.focusTreatmentRole(): TvFocusTreatmentRole = when (this) {
    TvActionRole.Recovery -> TvFocusTreatmentRole.Recovery
    TvActionRole.Destructive -> TvFocusTreatmentRole.Destructive
    TvActionRole.Primary,
    TvActionRole.Retry,
    TvActionRole.Back,
    TvActionRole.Cache,
    TvActionRole.SettingsExit -> TvFocusTreatmentRole.Action
}

private fun Modifier.tvRemoteActivation(
    enabled: Boolean,
    onActivate: () -> Unit,
): Modifier = if (!enabled) {
    this
} else {
    onPreviewKeyEvent { event ->
        if (!event.key.isTvActivationKey()) return@onPreviewKeyEvent false
        when (event.type) {
            KeyEventType.KeyDown -> true
            KeyEventType.KeyUp -> {
                onActivate()
                true
            }
            else -> false
        }
    }
}

private fun Key.isTvActivationKey(): Boolean = this == Key.DirectionCenter || this == Key.Enter || this == Key.NumPadEnter
