package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRestorer
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.FerrexIssueAccess
import com.ferrex.android.ui.qa.browseViewportDiagnostics
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography

private val sidebarDestinations = listOf(
    "home" to "Home", "browse" to "Browse", "collections" to "Collections", "channels" to "Channels",
)
private val sidebarUtilities = listOf("search" to "Search", "party" to "Devices", "account" to "Account & Server", "more" to "More actions")

/** About two thirds of the former 64dp rail: a 32dp icon cell with a 5dp margin each side. */
internal val TvSidebarWidth = 42.dp
private val SidebarInset = 5.dp
private val SidebarItemHeight = 36.dp

/** The sidebar's Back: its name says where it goes, and [requester] lets a page hand it the remote. */
internal class TvSidebarBack(val label: String, val requester: FocusRequester, val onBack: () -> Unit)

@OptIn(ExperimentalComposeUiApi::class)
@Composable
internal fun TvNavigationShell(
    destination: String,
    title: String,
    enabled: Boolean,
    modalVisible: Boolean,
    headerFocus: FocusRequester,
    onDestination: (String) -> Unit,
    /** Where Back goes from a page opened from another one; none on a destination's own page. */
    back: TvSidebarBack? = null,
    /** The page shown, when it is not its destination's root: a new one starts its own focus. */
    visit: Any? = null,
    onRefresh: (() -> Unit)? = null,
    onDiagnostics: () -> Unit,
    onNavigationInterrupted: () -> Unit = {},
    channelsEnabled: Boolean = false,
    modernTypography: Boolean = false,
    homeFocusRestorer: TvFocusRestorer? = null,
    onWatchParty: (() -> Unit)? = null,
    onConnections: (() -> Unit)? = null,
    content: @Composable (PaddingValues) -> Unit,
) {
    if (!enabled) {
        content(PaddingValues(0.dp))
        return
    }
    var more by remember { mutableStateOf(false) }
    var returnTo by remember { mutableStateOf<String?>(null) }
    var lastPaneFocus by remember(destination, visit) { mutableStateOf<FocusRequester?>(null) }
    val pageActions = remember(destination, visit) { TvPageActions() }
    val connectionFocus = remember { FocusRequester() }
    var restoreConnectionFocus by remember(destination, visit) { mutableStateOf(false) }
    val requesters = remember(headerFocus) {
        TvHomeHeaderItems.associateWith { if (it == "home") headerFocus else FocusRequester() }
    }
    val home = destination == "home" && visit == null
    val availableKeys = tvHomeHeaderKeys(channelsEnabled, onWatchParty != null)
    val retainedHeader = if (home) homeFocusRestorer?.restorationState?.lastTarget(homeFocusRestorer.screen)
        ?.takeIf { it.surface == TvHomeHeaderSurface } else null
    val allowed = LocalTvFocusAllowed.current && !modalVisible && !more
    val latestKeys by rememberUpdatedState(availableKeys)
    val latestAllowed by rememberUpdatedState(allowed && home)
    LaunchedEffect(home, allowed, homeFocusRestorer) {
        if (!allowed) return@LaunchedEffect
        if (restoreConnectionFocus) {
            restoreConnectionFocus = false
            if (onConnections != null) {
                withFrameNanos { }
                connectionFocus.requestFocus()
                return@LaunchedEffect
            }
        }
        val target = returnTo
        if (target != null && target in availableKeys) {
            withFrameNanos { }
            if (target in latestKeys) requesters.getValue(target).requestFocus()
            returnTo = null
        } else if (homeFocusRestorer != null && retainedHeader != null) {
            requestTvHomeHeaderFocus(homeFocusRestorer, retainedHeader, { latestKeys }, { latestAllowed },
                attached = { withFrameNanos { } }, request = { key ->
                    runCatching { requesters.getValue(key).requestFocus(); true }.getOrDefault(false)
                })
        }
    }
    LaunchedEffect(modalVisible) { if (modalVisible) more = false }

    fun select(key: String) {
        onNavigationInterrupted()
        if (home || key == "home") {
            homeFocusRestorer?.cancelPendingFocusForNavigation()
            homeFocusRestorer?.record(TvHomeHeaderSurface, key)
        }
        when (key) {
            "more" -> more = true
            "party" -> onWatchParty?.let { returnTo = key; it() }
            else -> onDestination(key)
        }
    }

    ModernBrowseTypography(enabled = modernTypography || destination in setOf("home", "browse", "collections")) {
        CompositionLocalProvider(LocalTvFocusAllowed provides allowed) {
            Row(Modifier.fillMaxSize().browseViewportDiagnostics("tv-root").windowInsetsPadding(WindowInsets.safeDrawing)) {
                Column(
                    Modifier.width(TvSidebarWidth).fillMaxHeight()
                        .background(ModernBrowseTheme.Drawer).testTag("tv-navigation-sidebar")
                        .verticalScroll(rememberScrollState()).focusRestorer().focusGroup()
                        .onPreviewKeyEvent { event ->
                            if (event.type != KeyEventType.KeyDown || event.key != Key.DirectionRight) {
                                false
                            } else {
                                lastPaneFocus?.let { requester ->
                                    runCatching { requester.requestFocus(); true }.getOrDefault(false)
                                } ?: false
                            }
                        }
                        .padding(horizontal = SidebarInset, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    // Back keeps its slot on every page, so nothing below it moves when a page opens.
                    if (back == null) Spacer(Modifier.height(SidebarItemHeight))
                    else SidebarItem("back", back.label, selected = false, enabled = true, requester = back.requester,
                        onFocused = {}, onSelect = back.onBack)
                    (sidebarDestinations + sidebarUtilities).forEach { (key, label) ->
                        if (key == "party" && onWatchParty == null) return@forEach
                        if (key == "search") {
                            // Keep one stable slot between destinations and utilities.
                            BackToTopSlot(pageActions, requesters.getValue("search")) {
                                onNavigationInterrupted()
                                lastPaneFocus = null
                                // The temporary action is about to disappear. Leave the
                                // remote on a permanent control until the page takes it.
                                (requesters[destination] ?: headerFocus).requestFocus()
                            }
                        }
                        SidebarItem(
                            key = key,
                            label = label,
                            selected = key == destination,
                            enabled = key != "channels" || channelsEnabled,
                            requester = requesters.getValue(key),
                            onFocused = { if (home) homeFocusRestorer?.record(TvHomeHeaderSurface, key) },
                            onSelect = { select(key) },
                        )
                    }
                    // Keep every permanent destination at its usual height.
                    if (onConnections != null) {
                        SidebarItem("connections", "Connections", selected = false, enabled = true,
                            requester = connectionFocus, onFocused = {}, onSelect = {
                                onNavigationInterrupted()
                                restoreConnectionFocus = true
                                onConnections()
                            })
                    }
                    // The warning button follows all permanent destinations. A
                    // failed background read cannot add a stop among the cast.
                    FerrexIssueAccess { count, review ->
                        val focus = remember { FocusRequester() }
                        var held by remember { mutableStateOf(false) }
                        LaunchedEffect(count) {
                            if (count == 0 && held) {
                                held = false
                                requesters.getValue("more").requestFocus()
                            }
                        }
                        if (count > 0) {
                            TvFocusableSurface(
                                review, "Review issues ($count)",
                                Modifier.fillMaxWidth().onFocusChanged { held = it.hasFocus },
                                enabled = allowed, focusRequester = focus,
                                testTag = "tv-sidebar:issues",
                                presentation = TvControlPresentation.Compact.copy(minHeight = SidebarItemHeight,
                                    contentPadding = PaddingValues(0.dp)),
                                containerColor = Color.Transparent, contentColor = ModernBrowseTheme.Text,
                            ) {
                                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                    BrowseIcon("warning", size = 16.dp, tint = ModernBrowseTheme.Text)
                                    androidx.compose.material3.Text(count.toString(),
                                        style = androidx.compose.material3.MaterialTheme.typography.labelSmall, maxLines = 1)
                                }
                            }
                        }
                    }
                }
                val recordPaneFocus: ((FocusRequester) -> Unit)? =
                    if (allowed) ({ requester -> lastPaneFocus = requester }) else null
                CompositionLocalProvider(LocalTvPaneFocus provides recordPaneFocus, LocalTvPageActions provides pageActions) {
                    Column(
                        Modifier.weight(1f).fillMaxHeight().clipToBounds().focusGroup(),
                    ) {
                        // A title opened from Collections has its page to itself.
                        if (destination == "collections" && visit == null) {
                            Row(Modifier.fillMaxWidth().tvHeaderRow(contextual = true)
                                .padding(horizontal = TvCompactGeometry.pageSideInset).height(TvHeaderHeight),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                TvCompactText(title, TvCompactTextRole.Section, Modifier.weight(1f), maxLines = 1)
                                onRefresh?.let {
                                    TvHeaderCell("Refresh collections", it, Modifier.size(TvHeaderHeight),
                                        icon = "refresh", iconOnly = true)
                                }
                            }
                        }
                        Box(Modifier.weight(1f).fillMaxWidth()) { content(PaddingValues(0.dp)) }
                    }
                }
            }
        }
        if (more) {
            val dismiss = { returnTo = "more"; more = false }
            TvScaledDialog(onDismissRequest = dismiss) {
                BackHandler(onBack = dismiss)
                Surface(color = ModernBrowseTheme.Drawer, contentColor = ModernBrowseTheme.Text) {
                    TvActionPanel(listOf(
                        TvActionPanelAction("account", "Account & Server", TvActionRole.Recovery) { more = false; select("account") },
                        TvActionPanelAction("diagnostics", "Diagnostics", TvActionRole.Recovery) { more = false; onDiagnostics() },
                        TvActionPanelAction("close", "Close", TvActionRole.Back, onSelect = dismiss),
                    ), Modifier.padding(20.dp), presentation = TvControlPresentation.Compact)
                }
            }
        }
    }
}

@Composable
private fun BackToTopSlot(actions: TvPageActions, next: FocusRequester, leave: () -> Unit) {
    val action = actions.backToTop
    val allowed = LocalTvFocusAllowed.current
    val visible = action != null && allowed
    val requester = remember { FocusRequester() }
    var focused by remember { mutableStateOf(false) }
    if (!visible && focused && allowed) {
        // A pointer can scroll the page while the remote is on this slot.
        SideEffect {
            focused = false
            next.requestFocus()
        }
    }
    val duration = FerrexDesignTokens.Motion.SurfaceMillis
    val activate: () -> Unit = {
        if (visible && action != null && actions.backToTop === action) {
            leave()
            action()
        }
    }
    Box(Modifier.fillMaxWidth().height(SidebarItemHeight), contentAlignment = Alignment.Center) {
        AnimatedVisibility(visible, enter = fadeIn(tween(duration)), exit = fadeOut(tween(duration))) {
            if (visible) {
                Box(Modifier.onFocusChanged { focused = it.hasFocus }
                    .pointerInput(action) { detectTapGestures { activate() } }) {
                    SidebarItem("back-to-top", "Back to top", selected = false, enabled = true,
                        requester = requester, onFocused = {}, onSelect = activate)
                }
            } else {
                BrowseIcon("back-to-top")
            }
        }
    }
}

@Composable
private fun SidebarItem(
    key: String,
    label: String,
    selected: Boolean,
    enabled: Boolean,
    requester: FocusRequester,
    onFocused: () -> Unit,
    onSelect: () -> Unit,
) {
    val allowed = enabled && LocalTvFocusAllowed.current
    val tint = when {
        !enabled -> ModernBrowseTheme.Muted.copy(alpha = .4f)
        selected -> ModernBrowseTheme.Teal
        else -> ModernBrowseTheme.Text
    }
    TvFocusableSurface(
        onSelect, if (enabled) label else "$label unavailable",
        Modifier.fillMaxWidth()
            .semantics { this.selected = selected }
            .drawWithContent {
                drawContent()
                if (selected) {
                    val inset = 8.dp.toPx()
                    drawRect(ModernBrowseTheme.Teal, Offset(0f, inset), Size(2.dp.toPx(), size.height - 2 * inset))
                }
            },
        enabled = allowed, focusRequester = requester, onFocused = onFocused,
        testTag = "tv-sidebar:$key",
        presentation = TvControlPresentation.Compact.copy(minHeight = SidebarItemHeight, contentPadding = PaddingValues(horizontal = 6.dp)),
        containerColor = Color.Transparent, contentColor = tint,
    ) {
        BrowseIcon(if (key == "party") "devices" else key, size = 20.dp, tint = tint)
    }
}
