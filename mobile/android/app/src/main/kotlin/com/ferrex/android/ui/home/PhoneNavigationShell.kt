package com.ferrex.android.ui.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.core.auth.AuthConnectionHealth
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.search.phoneSearchNeedsCompactEditing
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.launch
import com.ferrex.android.ui.qa.browseViewportDiagnostics

private val PhoneShellHeaderHeight = 48.dp

@Composable
internal fun AuthenticatedPhoneShell(
    selectedDestination: PhoneShellDestination,
    onDestinationSelected: (PhoneShellDestination) -> Unit,
    inspectionTitle: String? = null,
    onInspectionBack: () -> Unit = {},
    libraryScopeLabel: String = "Choose libraries",
    onOpenLibraryChooser: () -> Unit = {},
    connectionLabel: String = "",
    modalVisible: Boolean = false,
    nowPlayingSelected: Boolean = false,
    onOpenNowPlaying: (() -> Unit)? = null,
    onNowPlayingBack: () -> Unit = {},
    companionStrip: (@Composable () -> Unit)? = null,
    onRefreshCollections: () -> Unit = {},
    onOpenDiagnostics: () -> Unit = {},
    onManageHome: (() -> Unit)? = null,
    onSaveBrowse: (() -> Unit)? = null,
    content: @Composable (PaddingValues) -> Unit,
) {
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val selectDestination by rememberUpdatedState(onDestinationSelected)
    val openNowPlaying by rememberUpdatedState(onOpenNowPlaying)
    val connectionHealth = AuthConnectionHealth.entries.firstOrNull { it.name == connectionLabel }
    var more by remember { mutableStateOf(false) }
    fun select(destination: PhoneShellDestination) {
        more = false
        // Destination changes replace this shell's saveable owner and cancel its scope.
        // Save Closed before handing navigation to the current root callback.
        scope.launch { drawer.close(); selectDestination(destination) }
    }
    LaunchedEffect(modalVisible) { if (modalVisible) { drawer.close(); more = false } }
    BackHandler(drawer.isOpen && !modalVisible) { scope.launch { drawer.close() } }
    ModernBrowseTypography(enabled = nowPlayingSelected || inspectionTitle != null || selectedDestination in setOf(PhoneShellDestination.Home, PhoneShellDestination.Libraries, PhoneShellDestination.Collections, PhoneShellDestination.Channels)) {
        ModalNavigationDrawer(
            drawerState = drawer,
            gesturesEnabled = !modalVisible,
            scrimColor = Color.Black.copy(alpha = .47f),
            drawerContent = {
                ModalDrawerSheet(
                    modifier = Modifier.width(280.dp).testTag("phone-navigation-drawer"),
                    drawerContainerColor = ModernBrowseTheme.Drawer,
                    drawerShape = RectangleShape,
                    drawerContentColor = ModernBrowseTheme.Text,
                    windowInsets = WindowInsets.safeDrawing,
                ) {
                    Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        ShellIconButton("close", "Close navigation") { scope.launch { drawer.close() } }
                        Text("FERREX", fontSize = 15.sp, letterSpacing = 2.sp, color = ModernBrowseTheme.Teal, fontWeight = FontWeight.Medium)
                    }
                    Column(Modifier.padding(horizontal = 12.dp, vertical = 16.dp)) {
                        listOf(PhoneShellDestination.Home, PhoneShellDestination.Libraries, PhoneShellDestination.Collections, PhoneShellDestination.Channels).forEach { destination ->
                            DrawerRow(destination.shellLabel(), destination.shellIcon(), if (inspectionTitle != null) destination == PhoneShellDestination.Collections else selectedDestination == destination) { select(destination) }
                        }
                        onOpenNowPlaying?.let {
                            DrawerRow("Now Playing", "channels", nowPlayingSelected) {
                                more = false
                                scope.launch { drawer.close(); openNowPlaying?.invoke() }
                            }
                        }
                    }
                    Spacer(Modifier.weight(1f))
                    Column(Modifier.padding(12.dp)) {
                        DrawerRow("Search", "search", selectedDestination == PhoneShellDestination.Search) { select(PhoneShellDestination.Search) }
                        DrawerRow("Account", "account", selectedDestination == PhoneShellDestination.AccountServer) { select(PhoneShellDestination.AccountServer) }
                        if (connectionLabel.isNotBlank()) Row(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                            Box(Modifier.size(6.dp).clip(RoundedCornerShape(3.dp)).background(connectionHealth.connectionColor()))
                            Text(connectionHealth?.connectionTitle() ?: connectionLabel, color = ModernBrowseTheme.Muted, fontSize = 12.sp)
                        }
                    }
                }
            },
        ) {
            BoxWithConstraints(Modifier.fillMaxSize()) {
                val safePadding = WindowInsets.safeDrawing.asPaddingValues()
                val direction = LocalLayoutDirection.current
                var measuredBottomAllocation by remember { mutableStateOf(0.dp) }
                // Scaffold supplies the bar's measured height (including its own insets), or the
                // bottom safe inset when no bar is emitted. Both obstructions share the bottom edge.
                val bottomObstruction = maxOf(safePadding.calculateBottomPadding(), measuredBottomAllocation)
                // Budget the ordinary header even while it is absent, avoiding a show/hide feedback loop.
                val ordinaryBodyHeight = (maxHeight - safePadding.calculateTopPadding() -
                    bottomObstruction - PhoneShellHeaderHeight).coerceAtLeast(0.dp)
                val safeWidth = (maxWidth - safePadding.calculateLeftPadding(direction) -
                    safePadding.calculateRightPadding(direction)).coerceAtLeast(0.dp)
                val rootSearch = selectedDestination == PhoneShellDestination.Search &&
                    inspectionTitle == null && !nowPlayingSelected
                val compactSearchEditing = rootSearch && !modalVisible &&
                    phoneSearchNeedsCompactEditing(safeWidth, ordinaryBodyHeight)
                Scaffold(
                    modifier = Modifier.fillMaxSize().browseViewportDiagnostics("phone-root"),
                    containerColor = if (LocalSelectedBackground.current) Color.Transparent else ModernBrowseTheme.Canvas,
                    contentColor = ModernBrowseTheme.Text,
                    contentWindowInsets = WindowInsets.safeDrawing,
                    bottomBar = { companionStrip?.invoke() },
                    topBar = {
                        if (!compactSearchEditing) {
                            Row(
                                Modifier.fillMaxWidth().background(ModernBrowseTheme.Canvas.copy(alpha = .93f))
                                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                                    .height(PhoneShellHeaderHeight).padding(horizontal = 8.dp).testTag("phone-sticky-header"),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                ShellIconButton("menu", "Open navigation", enabled = !modalVisible) { scope.launch { drawer.open() } }
                                if (nowPlayingSelected) ShellIconButton("back", "Back to browsing", onClick = onNowPlayingBack)
                                if (inspectionTitle != null) ShellIconButton("back", "Back", onClick = onInspectionBack)
                                if (selectedDestination == PhoneShellDestination.Libraries && inspectionTitle == null && !nowPlayingSelected) {
                                    Row(Modifier.weight(1f).height(48.dp).clickable(enabled = !modalVisible, role = androidx.compose.ui.semantics.Role.Button, onClick = onOpenLibraryChooser).semantics { contentDescription = "Choose library: $libraryScopeLabel" }, verticalAlignment = Alignment.CenterVertically) {
                                        Text("Browse", fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                                        Spacer(Modifier.width(8.dp))
                                        Text(libraryScopeLabel, fontSize = 11.sp, color = ModernBrowseTheme.Muted, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                        BrowseIcon("down", size = 14.dp)

                                    }
                                } else Text(if (nowPlayingSelected) "Now Playing" else inspectionTitle ?: selectedDestination.shellLabel(), fontSize = 20.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                if (selectedDestination == PhoneShellDestination.Home && inspectionTitle == null && !nowPlayingSelected && connectionHealth != null) {
                                    PhoneHomeConnectionIndicator(connectionHealth, enabled = !modalVisible) { select(PhoneShellDestination.AccountServer) }
                                }
                                ShellIconButton("search", "Search media") { select(PhoneShellDestination.Search) }
                                Box {
                                    val refresh = selectedDestination == PhoneShellDestination.Collections && inspectionTitle == null
                                    ShellIconButton(if (refresh) "refresh" else "more", if (refresh) "Refresh collections" else "More actions") {
                                        if (refresh) onRefreshCollections() else more = true
                                    }
                                    DropdownMenu(expanded = more && !modalVisible, onDismissRequest = { more = false }) {
                                        if (selectedDestination == PhoneShellDestination.Home && onManageHome != null && !nowPlayingSelected)
                                            DropdownMenuItem(text = { Text("Manage Home") }, onClick = { more = false; onManageHome() })
                                        if (selectedDestination == PhoneShellDestination.Libraries && inspectionTitle == null && onSaveBrowse != null && !nowPlayingSelected)
                                            DropdownMenuItem(text = { Text("Save collection") }, onClick = { more = false; onSaveBrowse() })
                                        DropdownMenuItem(text = { Text("Account") }, onClick = { select(PhoneShellDestination.AccountServer) })
                                        DropdownMenuItem(text = { Text("Diagnostics") }, onClick = { more = false; onOpenDiagnostics() })
                                    }
                                }
                            }
                        }
                    },
                    content = { padding ->
                        val bottom = padding.calculateBottomPadding()
                        SideEffect { measuredBottomAllocation = bottom }
                        // A present bottom bar replaces Scaffold's bottom inset, so retain IME
                        // clearance for Search without adding insets already included by the strip.
                        val visibleBottom = maxOf(bottom, safePadding.calculateBottomPadding())
                        val contentPadding = if (rootSearch && visibleBottom > bottom) PaddingValues(
                            start = padding.calculateStartPadding(direction),
                            top = padding.calculateTopPadding(),
                            end = padding.calculateEndPadding(direction),
                            bottom = visibleBottom,
                        ) else padding
                        // Destinations apply this padding to their viewport. Mark it consumed so
                        // nested safe-drawing controls do not reserve the same system bars again.
                        Box(Modifier.consumeWindowInsets(contentPadding)) {
                            content(contentPadding)
                        }
                    },
                )
            }
        }
    }
}

@Composable
internal fun PhoneHomeConnectionIndicator(health: AuthConnectionHealth, enabled: Boolean = true, onOpenAccount: () -> Unit) {
    IconButton(onClick = onOpenAccount, enabled = enabled,
        modifier = Modifier.size(48.dp).testTag("phone-header-connection").semantics {
            contentDescription = "Connection status, open Account"
            stateDescription = health.connectionTitle()
        }) {
        Box(Modifier.size(8.dp).clip(androidx.compose.foundation.shape.CircleShape).background(health.connectionColor()))
    }
}

private fun AuthConnectionHealth.connectionTitle(): String = when (this) {
    AuthConnectionHealth.Online -> "Online"
    AuthConnectionHealth.Offline -> "Offline"
    AuthConnectionHealth.Probing -> "Reconnecting"
}

@Composable
private fun AuthConnectionHealth?.connectionColor(): Color = when (this) {
    AuthConnectionHealth.Online -> ModernBrowseTheme.Teal
    AuthConnectionHealth.Offline -> MaterialTheme.colorScheme.error
    AuthConnectionHealth.Probing, null -> ModernBrowseTheme.Muted
}

@Composable
private fun ShellIconButton(icon: String, label: String, enabled: Boolean = true, onClick: () -> Unit) {
    IconButton(onClick, modifier = Modifier.size(48.dp).semantics { contentDescription = label }.testTag("phone-header-$icon"), enabled = enabled) { BrowseIcon(icon) }
}

@Composable
private fun DrawerRow(label: String, icon: String, selected: Boolean, enabled: Boolean = true, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().height(48.dp).clip(RoundedCornerShape(4.dp))
        .drawWithContent {
            drawContent()
            if (selected) drawRect(ModernBrowseTheme.Teal, Offset(0f, 14.dp.toPx()), Size(2.dp.toPx(), size.height - 28.dp.toPx()))
        }
        .clickable(enabled = enabled, onClick = onClick).semantics { contentDescription = if (enabled) label else "$label unavailable" }
        .padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        BrowseIcon(icon, tint = if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .4f) else if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text)
        Text(label, fontSize = 14.sp, color = if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .4f) else if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text)
    }
}

private fun PhoneShellDestination.shellLabel() = when (this) { PhoneShellDestination.Libraries -> "Browse"; PhoneShellDestination.AccountServer -> "Account"; else -> label }
private fun PhoneShellDestination.shellIcon() = when (this) { PhoneShellDestination.Home -> "home"; PhoneShellDestination.Libraries -> "browse"; PhoneShellDestination.Collections -> "collections"; PhoneShellDestination.Channels -> "channels"; PhoneShellDestination.Search -> "search"; PhoneShellDestination.AccountServer -> "account" }
