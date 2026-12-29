package com.ferrex.android.ui.home

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.ui.admin.ServerIconSign
import com.ferrex.android.ui.admin.ServerSign
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.search.phoneSearchNeedsCompactEditing
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.launch
import com.ferrex.android.ui.qa.browseViewportDiagnostics

// Both bars are about 2/3 of their earlier 56dp and 64dp, so more of the screen is media. The global
// bar keeps 40dp cells: at 37dp its icons felt cramped.
private val PhoneShellHeaderHeight = 40.dp
private val PhoneBrowseHeaderHeight = 43.dp
private val PhoneHeaderDivider = ModernBrowseTheme.Muted.copy(alpha = .24f).compositeOver(ModernBrowseTheme.Canvas)
private val BrowseLibraryNameSize = 16.sp
// Line heights of the library name and its count: tight enough for the 43dp bar at font scale 1.
private val BrowseLibraryNameLine = 20.sp
private val BrowseCountLine = 14.sp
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
    val countLabel: String = "",
    val queryDescription: String = "",
    val indexed: Boolean = true,
    val hasStatus: Boolean = true,
)

@Composable
internal fun AuthenticatedPhoneShell(
    selectedDestination: PhoneShellDestination,
    onDestinationSelected: (PhoneShellDestination) -> Unit,
    inspectionTitle: String? = null,
    onInspectionBack: () -> Unit = {},
    onConnections: (() -> Unit)? = null,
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
    onOpenWatchParty: (() -> Unit)? = null,
    /** How many things on the server need its administrator. */
    serverCalls: Int = 0,
    content: @Composable (PaddingValues) -> Unit,
) {
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val selectDestination by rememberUpdatedState(onDestinationSelected)
    val openNowPlaying by rememberUpdatedState(onOpenNowPlaying)
    val openWatchParty by rememberUpdatedState(onOpenWatchParty)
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
                    Row(Modifier.fillMaxWidth().height(PhoneShellHeaderHeight).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        ShellIconButton("close", "Close navigation") { scope.launch { drawer.close() } }
                        Text("FERREX", fontSize = 15.sp, letterSpacing = 2.sp, color = ModernBrowseTheme.Teal, fontWeight = FontWeight.Medium)
                    }
                    Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 16.dp)) {
                        listOf(PhoneShellDestination.Home, PhoneShellDestination.Libraries, PhoneShellDestination.Collections, PhoneShellDestination.Channels).forEach { destination ->
                            DrawerRow(destination.shellLabel(), destination.shellIcon(), if (inspectionTitle != null) destination == PhoneShellDestination.Collections else selectedDestination == destination) { select(destination) }
                        }
                        if (onOpenNowPlaying == null) onOpenWatchParty?.let {
                            DrawerRow("Watch party", "party", false) {
                                more = false
                                scope.launch { drawer.close(); openWatchParty?.invoke() }
                            }
                        }
                        onOpenNowPlaying?.let {
                            DrawerRow("Devices", "devices", nowPlayingSelected) {
                                more = false
                                scope.launch { drawer.close(); openNowPlaying?.invoke() }
                            }
                        }
                    }
                    Column(Modifier.padding(12.dp)) {
                        DrawerRow("Search", "search", selectedDestination == PhoneShellDestination.Search) { select(PhoneShellDestination.Search) }
                        DrawerRow("Account", "account", selectedDestination == PhoneShellDestination.AccountServer, serverCalls = serverCalls) { select(PhoneShellDestination.AccountServer) }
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
                                    .testTag("phone-sticky-header"),
                            ) {
                                Row(
                                    Modifier.fillMaxWidth().height(PhoneShellHeaderHeight).headerBaseline(),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    // Account has an icon of its own on Home and once it is open.
                                    val accountIcon = inspectionTitle == null && !nowPlayingSelected &&
                                        (selectedDestination == PhoneShellDestination.AccountServer || selectedDestination == PhoneShellDestination.Home && connection != null)
                                    ShellIconButton("menu", "Open navigation", enabled = !modalVisible, serverCalls = if (accountIcon) 0 else serverCalls) { scope.launch { drawer.open() } }
                                    if (nowPlayingSelected) ShellIconButton("back", "Back to browsing", onClick = onNowPlayingBack)
                                    if (inspectionTitle != null) ShellIconButton("back", "Back", onClick = onInspectionBack)
                                    // The global row identifies the destination, never the current library.
                                    if (selectedDestination !in setOf(PhoneShellDestination.AccountServer, PhoneShellDestination.Search) || nowPlayingSelected || inspectionTitle != null) ShellIconButton(
                                        if (nowPlayingSelected) "channels" else if (inspectionTitle != null) "collections" else selectedDestination.shellIcon(),
                                        if (nowPlayingSelected) "Devices" else inspectionTitle ?: selectedDestination.shellLabel(),
                                        enabled = !modalVisible,
                                        selected = true,
                                    ) { if (!nowPlayingSelected && inspectionTitle == null) select(selectedDestination) }
                                    Spacer(Modifier.weight(1f))
                                    if (inspectionTitle != null && onConnections != null && safeWidth >= PhoneShellHeaderHeight * 6)
                                        CollectionConnectionsButton(safeWidth - PhoneShellHeaderHeight * 5, !modalVisible, onConnections)
                                    ShellIconButton("search", "Search media", enabled = !modalVisible, selected = rootSearch) { select(PhoneShellDestination.Search) }
                                    Box {
                                        val refresh = selectedDestination == PhoneShellDestination.Collections && inspectionTitle == null
                                        ShellIconButton(if (refresh) "refresh" else "more", if (refresh) "Refresh collections" else "More actions", enabled = !modalVisible) {
                                            if (refresh) onRefreshCollections() else more = true
                                        }
                                        DropdownMenu(expanded = more && !modalVisible, onDismissRequest = { more = false }) {
                                            if (inspectionTitle != null && onConnections != null)
                                                DropdownMenuItem(text = { Text("Connections") }, onClick = { more = false; onConnections() })
                                            if (selectedDestination == PhoneShellDestination.Home && onManageHome != null && !nowPlayingSelected)
                                                DropdownMenuItem(text = { Text("Manage Home") }, onClick = { more = false; onManageHome() })
                                            if (currentBrowse != null) {
                                                if (onSaveBrowse != null) DropdownMenuItem(text = { Text("Save collection") }, onClick = { more = false; onSaveBrowse() })
                                                if (currentBrowse.hasStatus) DropdownMenuItem(
                                                    text = { Text("Library status") },
                                                    onClick = { more = false; currentBrowse.panels.open = PhoneBrowsePanel.Status },
                                                    modifier = Modifier.testTag(FerrexQaTags.Phone.LibraryIndexStatus),
                                                )
                                                if (currentBrowse.indexed) DropdownMenuItem(
                                                    text = { Text("Library recovery") },
                                                    onClick = { more = false; currentBrowse.panels.open = PhoneBrowsePanel.Recovery },
                                                    modifier = Modifier.testTag(FerrexQaTags.Phone.LibraryRecovery),
                                                )
                                            } else DropdownMenuItem(text = { Text("Account") }, onClick = { select(PhoneShellDestination.AccountServer) },
                                                trailingIcon = if (serverCalls > 0) ({ ServerSign(serverCalls) }) else null)
                                            DropdownMenuItem(text = { Text("Diagnostics") }, onClick = { more = false; onOpenDiagnostics() })
                                        }
                                    }
                                    if (selectedDestination == PhoneShellDestination.AccountServer && inspectionTitle == null && !nowPlayingSelected) {
                                        ShellIconButton("account", "Account", enabled = !modalVisible, selected = true, serverCalls = serverCalls) { select(PhoneShellDestination.AccountServer) }
                                    }
                                    if (selectedDestination == PhoneShellDestination.Home && inspectionTitle == null && !nowPlayingSelected && connection != null) {
                                        PhoneHomeConnectionIndicator(connection, enabled = !modalVisible, serverCalls = serverCalls) { select(PhoneShellDestination.AccountServer) }
                                    }
                                }
                                if (currentBrowse != null) {
                                    // Larger font scales grow the bar to fit the name and count lines with 4dp above and below.
                                    val browseHeight = maxOf(PhoneBrowseHeaderHeight,
                                        ((BrowseLibraryNameLine.value + BrowseCountLine.value) * LocalDensity.current.fontScale + 8f).dp)
                                    val cellWidth = if (safeWidth >= 360.dp) 58.dp else 48.dp
                                    val maximumPickerWidth = (safeWidth - cellWidth * (if (currentBrowse.indexed) 3 else 2) - 12.dp).coerceIn(48.dp, 148.dp)
                                    val pickerWidth = phoneBrowsePickerWidth(currentBrowse.libraryName, currentBrowse.countLabel, maximumPickerWidth)
                                    Row(Modifier.fillMaxWidth().height(browseHeight).headerBaseline(), verticalAlignment = Alignment.CenterVertically) {
                                        PhoneBrowseLibraryPicker(currentBrowse, !modalVisible, Modifier.width(pickerWidth))
                                        PhoneBrowseGroupHint(currentBrowse.panels, Modifier.weight(1f).fillMaxHeight())
                                        if (currentBrowse.indexed || currentBrowse.libraryName != null) {
                                            PhoneBrowseHeaderControls(currentBrowse, cellWidth, !modalVisible)
                                        }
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

/** Occupy only the space left after measuring the controls. The adjustable
 * rail already exposes the label and count to accessibility services. */
@Composable
internal fun PhoneBrowseGroupHint(panels: PhoneBrowsePanels, modifier: Modifier) {
    // The saved-view FlowRow also queries intrinsic sizes. Keep its spacer
    // independent of the label and never subcompose during measurement.
    var room by remember { mutableStateOf(IntSize.Zero) }
    Box(modifier.onSizeChanged { room = it }) {
        AnimatedContent(
            modifier = Modifier.matchParentSize(),
            contentAlignment = Alignment.Center,
            targetState = panels.cursor?.toolbarLabel,
            contentKey = { it != null }, // Change the text in place during a fling.
            transitionSpec = { (fadeIn(tween(90)) togetherWith fadeOut(tween(140))).using(null) },
            label = "Library group",
        ) { label ->
            if (label != null) Box(contentAlignment = Alignment.Center) {
                val measurer = rememberTextMeasurer()
                val density = LocalDensity.current
                val style = LocalTextStyle.current.copy(fontWeight = FontWeight.SemiBold,
                    fontSize = 15.sp, lineHeight = 20.sp, letterSpacing = 0.sp, fontFeatureSettings = "tnum")
                val compact = style.copy(fontSize = 12.sp, lineHeight = 16.sp)
                fun fits(s: TextStyle, padded: Boolean): Boolean {
                    val text = measurer.measure(label, s, maxLines = 1, softWrap = false).size
                    return with(density) {
                        val width = if (padded) maxOf(26.dp.roundToPx(), text.width + 2 * 8.dp.roundToPx()) else text.width
                        val height = if (padded) maxOf(26.dp.roundToPx(), text.height + 2 * 3.dp.roundToPx()) else text.height
                        width <= room.width && height <= room.height
                    }
                }
                val padded = fits(style, true)
                if (padded || fits(compact, false)) {
                    val tint = ModernBrowseTheme.Teal
                    val background = if (padded) Modifier.background(tint.copy(alpha = .12f), RoundedCornerShape(50))
                        .sizeIn(minWidth = 26.dp, minHeight = 26.dp).padding(horizontal = 8.dp, vertical = 3.dp)
                        else Modifier
                    Box(Modifier.testTag("library-scroll-group").clearAndSetSemantics { }.then(background),
                        contentAlignment = Alignment.Center) {
                        Text(label, color = tint, style = if (padded) style else compact, softWrap = false, maxLines = 1)
                    }
                }
            }
        }
    }
}

@Composable
private fun phoneBrowsePickerWidth(libraryName: String?, countLabel: String, maximum: Dp): Dp {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val labelStyle = LocalTextStyle.current.copy(fontSize = BrowseLibraryNameSize, fontWeight = FontWeight.SemiBold)
    val labelWidth = with(density) {
        measurer.measure(libraryName ?: "Choose library", labelStyle, maxLines = 1, softWrap = false).size.width.toDp()
    }
    val countWidth = with(density) {
        measurer.measure(countLabel, LocalTextStyle.current.copy(fontSize = 11.sp), maxLines = 1, softWrap = false).size.width.toDp()
    }
    return (maxOf(labelWidth + BrowseScopeChevronWidth + BrowseScopeChevronGap, countWidth) + 32.dp).coerceIn(48.dp, maximum)
}

@Composable
private fun PhoneBrowseLibraryPicker(header: PhoneBrowseHeaderPresentation, enabled: Boolean, modifier: Modifier) {
    val label = header.libraryName ?: "Choose library"
    Column(
        modifier.fillMaxHeight().headerCell()
            .clickable(enabled = enabled, role = Role.Button, onClick = header.onOpenLibraryChooser)
            .semantics {
                contentDescription = header.libraryName?.let { "Choose library: $it" } ?: label
                stateDescription = header.countLabel
            }
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(BrowseScopeChevronGap)) {
            Text(label, fontSize = BrowseLibraryNameSize, lineHeight = BrowseLibraryNameLine, fontWeight = FontWeight.SemiBold, maxLines = 1,
                overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            BrowseIcon("down", size = BrowseScopeChevronWidth, tint = ModernBrowseTheme.Muted)
        }
        if (header.countLabel.isNotEmpty()) Text(header.countLabel, fontSize = 11.sp, lineHeight = BrowseCountLine,
            color = ModernBrowseTheme.Muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun PhoneBrowseHeaderControls(header: PhoneBrowseHeaderPresentation, cellWidth: Dp, enabled: Boolean) {
    Row(Modifier.fillMaxHeight().testTag(FerrexQaTags.Phone.LibraryTabs), verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.fillMaxHeight().background(Color(0xFF081116)).headerCell().drawWithContent {
            drawContent()
            drawLine(PhoneHeaderDivider, Offset(0f, 0f), Offset(0f, size.height), 1.dp.toPx())
        }.selectableGroup()) {
            listOf(PhoneLibraryViewMode.Wide, PhoneLibraryViewMode.Posters).forEach { mode ->
                Box(Modifier.width(cellWidth).fillMaxHeight().drawWithContent {
                        if (header.layout == mode) drawRect(Color(0xFF2B4852))
                        drawContent()
                        if (header.layout == mode) drawRect(ModernBrowseTheme.Teal, Offset(0f, size.height - 3.dp.toPx()), Size(size.width, 3.dp.toPx()))
                    }
                    .selectable(selected = header.layout == mode, enabled = enabled, role = Role.RadioButton) {
                        if (header.layout != mode) header.onLayout(mode)
                    }
                    .semantics { contentDescription = "${mode.name} layout"; selected = header.layout == mode }
                    .testTag(FerrexQaTags.Phone.libraryControl("layout-${mode.name.lowercase()}")),
                    contentAlignment = Alignment.Center) {
                    BrowseIcon(if (mode == PhoneLibraryViewMode.Posters) "poster-layout" else "wide-layout",
                        tint = if (header.layout == mode) ModernBrowseTheme.Text else ModernBrowseTheme.Muted)
                }
            }
        }
        if (header.indexed) Box(Modifier.width(cellWidth).fillMaxHeight().headerCell()
            .clickable(enabled = enabled && header.libraryName != null, role = Role.Button, onClick = header.onOpenSortFilter)
            .semantics { contentDescription = "Sort/filter"; stateDescription = header.queryDescription.ifEmpty { "${header.activeFilterCount} active filters" } }
            .testTag(FerrexQaTags.Phone.libraryControl("sort")), contentAlignment = Alignment.Center) {
            BrowseIcon("sort-filter", tint = if (enabled && header.libraryName != null) ModernBrowseTheme.Text else ModernBrowseTheme.Muted.copy(alpha = .4f))
            if (header.activeFilterCount > 0) Badge(Modifier.align(Alignment.TopEnd).padding(top = 4.dp, end = 4.dp),
                containerColor = ModernBrowseTheme.Teal, contentColor = ModernBrowseTheme.Canvas) {
                Text(header.activeFilterCount.toString())
            }
        }
    }
}

private fun Modifier.headerBaseline(): Modifier = drawWithContent {
    drawContent()
    // An opaque rule keeps selected cells from tinting the row-owned divider.
    val height = 1.dp.toPx().toInt().coerceAtLeast(1).toFloat()
    drawRect(PhoneHeaderDivider, Offset(0f, size.height - height), Size(size.width, height))
}

/** Native full-cell hit targets; dividers separate controls without inset button boxes. */
private fun Modifier.headerCell(selected: Boolean = false, selectionUnderline: Boolean = true): Modifier = drawWithContent {
    if (selected) drawRect(ModernBrowseTheme.Teal.copy(alpha = .12f))
    drawContent()
    val divider = PhoneHeaderDivider
    drawLine(divider, Offset(size.width, 0f), Offset(size.width, size.height), 1.dp.toPx())
    if (selected && selectionUnderline) drawRect(ModernBrowseTheme.Teal, Offset(0f, size.height - 2.dp.toPx()), Size(size.width, 2.dp.toPx()))
}

@Composable
internal fun PhoneHomeConnectionIndicator(health: AuthenticatedConnectionUi, enabled: Boolean = true, serverCalls: Int = 0, onOpenAccount: () -> Unit) {
    Box(Modifier.width(PhoneShellHeaderHeight).height(PhoneShellHeaderHeight).headerCell()
        .clickable(enabled = enabled, role = Role.Button, onClick = onOpenAccount)
        .testTag("phone-header-connection").semantics {
            contentDescription = "Connection status, open Account"
            stateDescription = health.title
        }, contentAlignment = Alignment.Center) {
        BrowseIcon("account")
        Box(Modifier.align(Alignment.TopEnd).padding(7.dp).size(6.dp).clip(androidx.compose.foundation.shape.CircleShape).background(health.connectionColor()))
        ServerIconSign(serverCalls, Modifier.align(Alignment.BottomEnd).padding(3.dp))
    }
}

@Composable
private fun AuthenticatedConnectionUi.connectionColor(): Color = when {
    online -> ModernBrowseTheme.Teal
    checking -> ModernBrowseTheme.Muted
    else -> MaterialTheme.colorScheme.error
}

// The collection header has five fixed cells for navigation and search.
// Use the remaining width for a name, preserving the icon at larger type.
@Composable
private fun CollectionConnectionsButton(room: Dp, enabled: Boolean, open: () -> Unit) {
    val label = "Connections"
    val style = LocalTextStyle.current.copy(fontSize = 14.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold)
    val size = rememberTextMeasurer().measure(label, style, maxLines = 1, softWrap = false).size
    val density = LocalDensity.current
    val width = with(density) { size.width.toDp() } + 16.dp
    if (room < width || with(density) { size.height.toDp() } > PhoneShellHeaderHeight) {
        ShellIconButton("connections", label, enabled = enabled, onClick = open)
        return
    }
    val ink = if (enabled) ModernBrowseTheme.Teal else ModernBrowseTheme.Muted.copy(alpha = .4f)
    Row(Modifier.height(PhoneShellHeaderHeight).headerCell()
        .clickable(enabled = enabled, role = Role.Button, onClick = open)
        .testTag("phone-header-connections").padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (room >= width + 24.dp) BrowseIcon("connections", size = 18.dp, tint = ink)
        Text(label, style = style, color = ink, maxLines = 1)
    }
}

@Composable
private fun ShellIconButton(icon: String, label: String, enabled: Boolean = true, selected: Boolean = false, serverCalls: Int = 0, onClick: () -> Unit) {
    Box(Modifier.size(PhoneShellHeaderHeight).headerCell(selected, selectionUnderline = false)
        .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
        .semantics { contentDescription = label; this.selected = selected }
        .testTag("phone-header-$icon"), contentAlignment = Alignment.Center) {
        BrowseIcon(icon, tint = if (enabled) ModernBrowseTheme.Text else ModernBrowseTheme.Muted.copy(alpha = .4f))
        ServerIconSign(serverCalls, Modifier.align(Alignment.BottomEnd).padding(3.dp))
    }
}

@Composable
private fun DrawerRow(label: String, icon: String, selected: Boolean, enabled: Boolean = true, serverCalls: Int = 0, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().height(48.dp).clip(RoundedCornerShape(4.dp))
        .drawWithContent {
            drawContent()
            if (selected) drawRect(ModernBrowseTheme.Teal, Offset(0f, 14.dp.toPx()), Size(2.dp.toPx(), size.height - 28.dp.toPx()))
        }
        .clickable(enabled = enabled, onClick = onClick).semantics { contentDescription = if (enabled) label else "$label unavailable" }
        .padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        BrowseIcon(icon, tint = if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .4f) else if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text)
        Text(label, fontSize = 14.sp, color = if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .4f) else if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text)
        ServerSign(serverCalls)
    }
}

private fun PhoneShellDestination.shellLabel() = when (this) { PhoneShellDestination.Libraries -> "Browse"; PhoneShellDestination.AccountServer -> "Account"; else -> label }
private fun PhoneShellDestination.shellIcon() = when (this) { PhoneShellDestination.Home -> "home"; PhoneShellDestination.Libraries -> "browse"; PhoneShellDestination.Collections -> "collections"; PhoneShellDestination.Channels -> "channels"; PhoneShellDestination.Search -> "search"; PhoneShellDestination.AccountServer -> "account" }
