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
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.search.phoneSearchNeedsCompactEditing
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.launch
import com.ferrex.android.ui.qa.browseViewportDiagnostics

private val PhoneShellHeaderHeight = 48.dp
private val PhoneShellHeaderInset = 8.dp
private val BrowseLibraryNameSize = 16.sp
private val BrowseScopeChevronWidth = 14.dp
private val BrowseScopeChevronGap = 8.dp

internal data class PhoneBrowseHeaderPresentation(
    val libraryName: String?,
    val layout: PhoneLibraryViewMode,
    val activeFilterCount: Int,
    val onOpenLibraryChooser: () -> Unit,
    val onOpenSortFilter: () -> Unit,
    val onLayout: (PhoneLibraryViewMode) -> Unit,
    val panels: PhoneBrowsePanels,
)

@Composable
internal fun AuthenticatedPhoneShell(
    selectedDestination: PhoneShellDestination,
    onDestinationSelected: (PhoneShellDestination) -> Unit,
    inspectionTitle: String? = null,
    onInspectionBack: () -> Unit = {},
    browseHeader: PhoneBrowseHeaderPresentation? = null,
    connection: AuthenticatedConnectionUi? = null,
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
                        if (connection != null) Row(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                            Box(Modifier.size(6.dp).clip(RoundedCornerShape(3.dp)).background(connection.connectionColor()))
                            Text(connection.title, color = ModernBrowseTheme.Muted, fontSize = 12.sp)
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
                val currentBrowse = browseHeader?.takeIf {
                    selectedDestination == PhoneShellDestination.Libraries && inspectionTitle == null && !nowPlayingSelected
                }
                val browseFit = currentBrowse?.let { phoneBrowseHeaderFit(it.libraryName, safeWidth) }
                Scaffold(
                    modifier = Modifier.fillMaxSize().browseViewportDiagnostics("phone-root"),
                    containerColor = if (LocalSelectedBackground.current) Color.Transparent else ModernBrowseTheme.Canvas,
                    contentColor = ModernBrowseTheme.Text,
                    contentWindowInsets = WindowInsets.safeDrawing,
                    bottomBar = { companionStrip?.invoke() },
                    topBar = {
                        if (!compactSearchEditing) {
                            Column(
                                Modifier.fillMaxWidth().background(ModernBrowseTheme.Canvas.copy(alpha = .93f))
                                    .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                                    .padding(horizontal = PhoneShellHeaderInset).testTag("phone-sticky-header"),
                            ) {
                                Row(
                                    Modifier.fillMaxWidth().then(if (currentBrowse == null) Modifier.height(PhoneShellHeaderHeight)
                                        else Modifier.heightIn(min = PhoneShellHeaderHeight)),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    ShellIconButton("menu", "Open navigation", enabled = !modalVisible) { scope.launch { drawer.open() } }
                                    if (nowPlayingSelected) ShellIconButton("back", "Back to browsing", onClick = onNowPlayingBack)
                                    if (inspectionTitle != null) ShellIconButton("back", "Back", onClick = onInspectionBack)
                                    if (currentBrowse != null && browseFit != null) {
                                        PhoneBrowseLibraryPicker(currentBrowse, !modalVisible, Modifier.weight(1f))
                                        if (browseFit.inline) PhoneBrowseHeaderControls(currentBrowse, browseFit, !modalVisible)
                                    } else {
                                        Text(if (nowPlayingSelected) "Now Playing" else inspectionTitle ?: selectedDestination.shellLabel(), fontSize = 20.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                    }
                                    if (selectedDestination == PhoneShellDestination.Home && inspectionTitle == null && !nowPlayingSelected && connection != null) {
                                        PhoneHomeConnectionIndicator(connection, enabled = !modalVisible) { select(PhoneShellDestination.AccountServer) }
                                    }
                                    ShellIconButton("search", "Search media", enabled = !modalVisible) { select(PhoneShellDestination.Search) }
                                    Box {
                                        val refresh = selectedDestination == PhoneShellDestination.Collections && inspectionTitle == null
                                        ShellIconButton(if (refresh) "refresh" else "more", if (refresh) "Refresh collections" else "More actions", enabled = !modalVisible) {
                                            if (refresh) onRefreshCollections() else more = true
                                        }
                                        DropdownMenu(expanded = more && !modalVisible, onDismissRequest = { more = false }) {
                                            if (selectedDestination == PhoneShellDestination.Home && onManageHome != null && !nowPlayingSelected)
                                                DropdownMenuItem(text = { Text("Manage Home") }, onClick = { more = false; onManageHome() })
                                            if (currentBrowse != null) {
                                                if (onSaveBrowse != null) DropdownMenuItem(text = { Text("Save collection") }, onClick = { more = false; onSaveBrowse() })
                                                DropdownMenuItem(
                                                    text = { Text("Library status") },
                                                    onClick = { more = false; currentBrowse.panels.open = PhoneBrowsePanel.Status },
                                                    modifier = Modifier.testTag(FerrexQaTags.Phone.LibraryIndexStatus),
                                                )
                                                DropdownMenuItem(
                                                    text = { Text("Library recovery") },
                                                    onClick = { more = false; currentBrowse.panels.open = PhoneBrowsePanel.Recovery },
                                                    modifier = Modifier.testTag(FerrexQaTags.Phone.LibraryRecovery),
                                                )
                                            } else DropdownMenuItem(text = { Text("Account") }, onClick = { select(PhoneShellDestination.AccountServer) })
                                            DropdownMenuItem(text = { Text("Diagnostics") }, onClick = { more = false; onOpenDiagnostics() })
                                        }
                                    }
                                }
                                if (currentBrowse != null && browseFit != null && !browseFit.inline) {
                                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                                        PhoneBrowseHeaderControls(currentBrowse, browseFit, !modalVisible)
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

private data class PhoneBrowseHeaderFit(
    val inline: Boolean,
    val layoutToggle: Boolean,
    val choiceWidths: List<Dp>,
)

@Composable
private fun phoneBrowseHeaderFit(libraryName: String?, safeWidth: Dp): PhoneBrowseHeaderFit {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val labelStyle = LocalTextStyle.current
    val available = (safeWidth - PhoneShellHeaderInset * 2).coerceAtLeast(0.dp)
    val modeWidths = PhoneLibraryViewMode.entries.map { mode ->
        val width = with(density) {
            measurer.measure(mode.name, labelStyle.copy(fontSize = PhoneViewSwitchTextSize), maxLines = 1).size.width.toDp()
        }
        maxOf(48.dp, width + PhoneViewSwitchLabelInset * 2 + 1.dp)
    }
    val scopeWidth = with(density) {
        measurer.measure(
            libraryName ?: "Choose library",
            labelStyle.copy(fontSize = BrowseLibraryNameSize, fontWeight = FontWeight.SemiBold),
            maxLines = 1,
        ).size.width.toDp()
    } + BrowseScopeChevronWidth + BrowseScopeChevronGap
    // Leave the full library name beside the menu, sort, search and more buttons before fitting layout.
    val availableForLayout = available - PhoneShellHeaderHeight * 4 - scopeWidth.coerceAtLeast(48.dp)
    val pairFits = availableForLayout >= modeWidths.fold(0.dp) { total, width -> total + width }
    val toggleFits = !pairFits && availableForLayout >= PhoneShellHeaderHeight
    val maxChoiceWidth = ((available - PhoneShellHeaderHeight) / modeWidths.size).coerceAtLeast(48.dp)
    return PhoneBrowseHeaderFit(pairFits || toggleFits, toggleFits, modeWidths.map { it.coerceAtMost(maxChoiceWidth) })
}

@Composable
private fun PhoneBrowseLibraryPicker(header: PhoneBrowseHeaderPresentation, enabled: Boolean, modifier: Modifier) {
    val label = header.libraryName ?: "Choose library"
    Row(
        modifier.heightIn(min = PhoneShellHeaderHeight)
            .clickable(enabled = enabled, role = Role.Button, onClick = header.onOpenLibraryChooser)
            .semantics { contentDescription = header.libraryName?.let { "Choose library: $it" } ?: label },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(BrowseScopeChevronGap),
    ) {
        Text(label, fontSize = BrowseLibraryNameSize, fontWeight = FontWeight.SemiBold, maxLines = 1,
            overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        BrowseIcon("down", size = BrowseScopeChevronWidth, tint = ModernBrowseTheme.Muted)
    }
}

@Composable
private fun PhoneBrowseHeaderControls(header: PhoneBrowseHeaderPresentation, fit: PhoneBrowseHeaderFit, enabled: Boolean) {
    Row(Modifier.testTag(FerrexQaTags.Phone.LibraryTabs), verticalAlignment = Alignment.CenterVertically) {
        PhoneToolbarAction("Sort/filter", "☷", FerrexQaTags.Phone.libraryControl("sort"),
            badge = header.activeFilterCount, enabled = enabled && header.libraryName != null, onClick = header.onOpenSortFilter)
        if (fit.layoutToggle) {
            val showingPosters = header.layout == PhoneLibraryViewMode.Posters
            val next = if (showingPosters) PhoneLibraryViewMode.Wide else PhoneLibraryViewMode.Posters
            PhoneToolbarAction(
                "${header.layout.name} layout. Switch to ${next.name}.",
                if (showingPosters) "poster-layout" else "wide-layout",
                FerrexQaTags.Phone.libraryControl("layout"),
                enabled = enabled,
            ) { header.onLayout(next) }
        } else {
            Row(Modifier.selectableGroup(), verticalAlignment = Alignment.CenterVertically) {
                PhoneLibraryViewMode.entries.forEachIndexed { index, mode ->
                    PhoneViewSwitch(mode.name, header.layout == mode, Modifier.width(fit.choiceWidths[index]), enabled, maxLines = 1) {
                        header.onLayout(mode)
                    }
                }
            }
        }
    }
}

@Composable
internal fun PhoneHomeConnectionIndicator(health: AuthenticatedConnectionUi, enabled: Boolean = true, onOpenAccount: () -> Unit) {
    IconButton(onClick = onOpenAccount, enabled = enabled,
        modifier = Modifier.size(48.dp).testTag("phone-header-connection").semantics {
            contentDescription = "Connection status, open Account"
            stateDescription = health.title
        }) {
        Box(Modifier.size(8.dp).clip(androidx.compose.foundation.shape.CircleShape).background(health.connectionColor()))
    }
}

@Composable
private fun AuthenticatedConnectionUi.connectionColor(): Color = when {
    online -> ModernBrowseTheme.Teal
    checking -> ModernBrowseTheme.Muted
    else -> MaterialTheme.colorScheme.error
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
