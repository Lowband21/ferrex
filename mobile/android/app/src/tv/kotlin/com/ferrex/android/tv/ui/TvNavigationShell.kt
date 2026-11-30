package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.qa.browseViewportDiagnostics

/** Browse lays out the same navigation controls within its contextual header. */
internal typealias TvBrowseNavigation = @Composable (Modifier, (@Composable RowScope.() -> Unit)?) -> Unit
internal val LocalTvBrowseNavigation = compositionLocalOf<TvBrowseNavigation?> { null }

private val CompactNavigationGap = 12.dp
private val HeaderButtonSize = 32.dp
internal val TvBrowseNavigationWidth = (HeaderButtonSize + CompactNavigationGap) * 3

/** Root header has one safe-area owner; compact leaves receive the remaining content inset. */
@Composable
internal fun TvNavigationShell(
    destination: String,
    title: String,
    enabled: Boolean,
    modalVisible: Boolean,
    connectionLabel: String,
    headerFocus: FocusRequester,
    onDestination: (String) -> Unit,
    onBack: (() -> Unit)? = null,
    onRefresh: (() -> Unit)? = null,
    onDiagnostics: () -> Unit,
    onNavigationInterrupted: () -> Unit = {},
    channelsEnabled: Boolean = false,
    modernTypography: Boolean = false,
    homeStageNavigation: Boolean = false,
    homeFocusRestorer: TvFocusRestorer? = null,
    content: @Composable (PaddingValues) -> Unit,
) {
    if (!enabled) { content(PaddingValues(0.dp)); return }
    var drawer by remember { mutableStateOf(false) }
    var more by remember { mutableStateOf(false) }
    var restoreHeader by remember { mutableStateOf(false) }
    val availableHeaderKeys = tvHomeHeaderKeys(channelsEnabled)
    val headerRequesters = remember(headerFocus) {
        TvHomeHeaderItems.associateWith { if (it == "home") headerFocus else FocusRequester() }
    }
    val headerEntry = remember(homeStageNavigation, homeFocusRestorer) {
        val target = homeFocusRestorer?.state?.lastTarget(homeFocusRestorer.screen)?.takeIf { it.surface == TvHomeHeaderSurface }
        if (homeStageNavigation && homeFocusRestorer != null && target != null) homeFocusRestorer.beginEntry().apply { expect(target) } else null
    }
    DisposableEffect(headerEntry, homeFocusRestorer) {
        onDispose { if (headerEntry != null) homeFocusRestorer?.endEntry(headerEntry) }
    }
    val retainedHeader = homeFocusRestorer?.restorationState?.lastTarget(homeFocusRestorer.screen)?.takeIf { it.surface == TvHomeHeaderSurface }
    val homeHeaderAllowed by rememberUpdatedState(homeStageNavigation && !modalVisible && !drawer && !more)
    val latestHeaderKeys by rememberUpdatedState(availableHeaderKeys)
    fun recordHeader(key: String) { homeFocusRestorer?.record(TvHomeHeaderSurface, key) }
    fun navigate(key: String, fromHomeHeader: Boolean = false) {
        if (fromHomeHeader || key == "home") {
            homeFocusRestorer?.cancelPendingFocusForNavigation()
            recordHeader(key)
        }
        onDestination(key)
    }
    fun close() { drawer = false; more = false; restoreHeader = true }
    LaunchedEffect(modalVisible) { if (modalVisible) { drawer = false; more = false } }
    // Entry and dialog-close restoration share this path. Observed focus/context
    // after attachment can supersede the captured header request.
    LaunchedEffect(homeStageNavigation, retainedHeader, availableHeaderKeys, modalVisible, drawer, more, homeFocusRestorer) {
        if (modalVisible || drawer || more) return@LaunchedEffect
        if (homeStageNavigation && retainedHeader != null && homeFocusRestorer != null) {
            requestTvHomeHeaderFocus(homeFocusRestorer, retainedHeader, { latestHeaderKeys }, { homeHeaderAllowed },
                attached = { withFrameNanos { } }, request = { key ->
                    runCatching { headerRequesters.getValue(key).requestFocus(); true }.getOrDefault(false)
                })
        } else if (restoreHeader) runCatching { headerFocus.requestFocus() }
        restoreHeader = false
    }
    val compactNavigation: TvBrowseNavigation = { modifier, browseControls ->
        Row(
            modifier.fillMaxWidth().heightIn(min = 36.dp).testTag("tv-sticky-header"),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(CompactNavigationGap),
        ) {
            HeaderButton("menu", "Open navigation", headerFocus) { onNavigationInterrupted(); drawer = true }
            onBack?.let { HeaderButton("back", "Back to Collections", onSelect = it) }
            if (browseControls != null) {
                browseControls()
            } else {
                Text(title, fontSize = 18.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-.6).sp, color = ModernBrowseTheme.Text, modifier = Modifier.weight(1f))
            }
            HeaderButton("search", "Search media") { onDestination("search") }
            HeaderButton(if (onRefresh != null) "refresh" else "more", if (onRefresh != null) "Refresh collections" else "More actions") { onNavigationInterrupted(); onRefresh?.invoke() ?: run { more = true } }
        }
    }
    val contextualBrowse = destination == "browse" && !homeStageNavigation
    ModernBrowseTypography(enabled = modernTypography || destination in setOf("home", "browse", "collections")) {
        Column(Modifier.fillMaxSize().browseViewportDiagnostics("tv-root").windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
            Spacer(Modifier.height(24.dp))
            if (homeStageNavigation) Row(Modifier.fillMaxWidth().height(36.dp).padding(horizontal = 36.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Ferrex", fontSize = 20.sp, fontWeight = FontWeight.SemiBold, color = ModernBrowseTheme.Text)
                Spacer(Modifier.width(14.dp))
                listOf("home" to "Home", "browse" to "Browse", "collections" to "Collections", "channels" to "Channels").forEach { (key,label) ->
                    TvCompactButton(label, { onNavigationInterrupted(); navigate(key, true) },
                        focusRequester = headerRequesters.getValue(key), onFocused = { recordHeader(key) },
                        selected = destination == key, enabled = key != "channels" || channelsEnabled,
                        contentDescription = "Open $label", testTag = "tv-home-nav:$key")
                }
                Spacer(Modifier.weight(1f))
                TvCompactButton("Search", { navigate("search", true) }, focusRequester = headerRequesters.getValue("search"),
                    onFocused = { recordHeader("search") }, contentDescription = "Search media")
                TvCompactButton("Account", { navigate("account", true) }, focusRequester = headerRequesters.getValue("account"),
                    onFocused = { recordHeader("account") }, contentDescription = "Account and server")
                HeaderButton("more", "More actions", headerRequesters.getValue("more"), onFocused = { recordHeader("more") }) {
                    homeFocusRestorer?.cancelPendingFocusForNavigation()
                    recordHeader("more"); onNavigationInterrupted(); more = true
                }
            } else if (!contextualBrowse) {
                compactNavigation(Modifier.height(36.dp).padding(horizontal = 36.dp), null)
            }
            CompositionLocalProvider(
                LocalTvFocusAllowed provides (!modalVisible && !drawer && !more),
                LocalTvBrowseNavigation provides compactNavigation.takeIf { contextualBrowse },
            ) {
                Box(Modifier.weight(1f)) { content(PaddingValues(start = 36.dp, top = 0.dp, end = 36.dp, bottom = 24.dp)) }
            }
        }
        if (drawer) {
            Dialog(onDismissRequest = ::close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
                BackHandler(onBack = ::close)
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = .47f)).clickable(onClick = ::close)) {
                    Surface(Modifier.width(240.dp).fillMaxHeight().clickable(enabled = false) {}, color = ModernBrowseTheme.Drawer, contentColor = ModernBrowseTheme.Text) {
                        val first = remember { FocusRequester() }
                        LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
                        Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing).padding(vertical = 20.dp)) {
                            Row(Modifier.fillMaxWidth().height(36.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                HeaderButton("close", "Close navigation", first, onSelect = ::close)
                                Text("FERREX", fontSize = 14.sp, fontWeight = FontWeight.Medium, letterSpacing = 2.sp, color = ModernBrowseTheme.Teal)
                            }
                            Column(Modifier.padding(12.dp)) {
                                listOf("home" to "Home", "browse" to "Browse", "collections" to "Collections", "channels" to "Channels").forEach { (key, label) ->
                                    TvDrawerItem(key, label, destination == key, key != "channels" || channelsEnabled) { close(); navigate(key) }
                                }
                            }
                            Spacer(Modifier.weight(1f))
                            Column(Modifier.padding(12.dp)) {
                                TvDrawerItem("search", "Search", destination == "search") { close(); onDestination("search") }
                                TvDrawerItem("account", "Account & Server", destination == "account") { close(); onDestination("account") }
                                if (connectionLabel.isNotBlank()) Row(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                                    Box(Modifier.size(6.dp).background(ModernBrowseTheme.Teal, androidx.compose.foundation.shape.CircleShape))
                                    Text(connectionLabel, fontSize = 12.sp, color = ModernBrowseTheme.Muted)
                                }
                            }
                        }
                    }
                }
            }
        }
        if (more) {
            Dialog(onDismissRequest = ::close) {
                Surface(color = ModernBrowseTheme.Drawer, contentColor = ModernBrowseTheme.Text) {
                    TvActionPanel(listOf(
                        TvActionPanelAction("account", "Account & Server", TvActionRole.Recovery) { close(); onDestination("account") },
                        TvActionPanelAction("diagnostics", "Diagnostics", TvActionRole.Recovery) { close(); onDiagnostics() },
                        TvActionPanelAction("close", "Close", TvActionRole.Back, onSelect = ::close),
                    ), Modifier.padding(20.dp), presentation = TvControlPresentation.Compact)
                }
            }
        }
    }
}

@Composable
private fun HeaderButton(icon: String, label: String, requester: FocusRequester? = null,
    onFocused: () -> Unit = {}, onSelect: () -> Unit) {
    TvFocusableSurface(onSelect, label, Modifier.size(HeaderButtonSize), focusRequester = requester, presentation = TvControlPresentation.Compact,
        containerColor = Color.Transparent, contentColor = ModernBrowseTheme.Text, onFocused = onFocused,
        testTag = "tv-header-$icon") { BrowseIcon(icon, size = 16.dp) }
}

@Composable
private fun TvDrawerItem(icon: String, label: String, selected: Boolean, enabled: Boolean = true, onSelect: () -> Unit) {
    val tint = if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .4f) else if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text
    TvFocusableSurface(onSelect, if (enabled) label else "$label unavailable", Modifier.fillMaxWidth().drawWithContent {
        drawContent()
        if (selected) drawRect(ModernBrowseTheme.Teal, Offset(0f, 14.dp.toPx()), Size(2.dp.toPx(), size.height - 28.dp.toPx()))
    }, enabled = enabled,
        presentation = TvControlPresentation.Compact.copy(minHeight = 36.dp, contentPadding = PaddingValues(horizontal = 16.dp)),
        containerColor = Color.Transparent, contentColor = tint) {
        BrowseIcon(icon, size = 16.dp, tint = tint)
        Spacer(Modifier.width(16.dp)); Text(label, fontSize = 14.sp, color = tint, modifier = Modifier.weight(1f))
    }
}
