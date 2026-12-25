package com.ferrex.android.tv.ui.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.detail.DetailWatchBar
import com.ferrex.android.core.detail.WatchBarItem
import com.ferrex.android.core.detail.WatchBarWidth
import com.ferrex.android.core.detail.browseIcon
import com.ferrex.android.tv.ui.TvCompactGeometry
import com.ferrex.android.tv.ui.TvCompactText
import com.ferrex.android.tv.ui.TvCompactTextRole
import com.ferrex.android.tv.ui.TvScaledDialog
import com.ferrex.android.tv.ui.tvCompactTextStyle
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.TvControlPresentation
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.presentation.core.BarPlace
import com.ferrex.presentation.core.CouchFocus
import com.ferrex.presentation.core.CouchRow
import com.ferrex.presentation.ffi.watchBarMoreLabel

private val BarHeight = 36.dp
private val BarGap = 8.dp
private val BarPadding = 12.dp
private val BarIconSize = 15.dp
private val BarIconGap = 7.dp
private val MorePadding = 10.dp
private val MoreIconSize = 16.dp
private val BarButton = TvControlPresentation(BarHeight, PaddingValues(horizontal = BarPadding), 13.sp, BarGap)
private val BarSquare = TvControlPresentation(BarHeight, PaddingValues(horizontal = MorePadding), 13.sp, BarGap)

private fun barTextRole(place: BarPlace) = if (place == BarPlace.PRIMARY) TvCompactTextRole.ContinueTitle else TvCompactTextRole.Control

/** What [TvWatchBar] takes of a row [width] wide, so nothing in it is ever cut off. */
@Composable
internal fun rememberTvBarWidth(width: Dp): WatchBarWidth {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val play = tvCompactTextStyle(barTextRole(BarPlace.PRIMARY))
    val control = tvCompactTextStyle(barTextRole(BarPlace.TOGGLE))
    return remember(width, density, play, control, measurer) {
        WatchBarWidth(width.value.toDouble(), (MoreIconSize + MorePadding * 2).value.toDouble(), BarGap.value.toDouble()) { item ->
            val text = measurer.measure(item.label, if (item.place == BarPlace.PRIMARY) play else control, maxLines = 1, softWrap = false)
            // A whole unit over, since a label measured to the pixel may still ellipsize.
            (BarPadding * 2 + BarIconSize + BarIconGap + 1.dp + with(density) { text.size.width.toDp() }).value.toDouble()
        }
    }
}

/**
 * A page's watch controls in one row: what Play does first, `⋯` last, and between them what Rust
 * places there ([DetailWatchBar]). A control that cannot be used keeps its place and takes focus, so
 * the line under the bar can say why.
 */
@Composable
internal fun TvWatchBar(bar: DetailWatchBar, couch: TvCouchPage, progress: Float?, onSelect: (WatchBarItem) -> Unit,
    onMore: () -> Unit, modifier: Modifier = Modifier) {
    Row(modifier.testTag("tv-watch-bar"), horizontalArrangement = Arrangement.spacedBy(BarGap),
        verticalAlignment = Alignment.CenterVertically) {
        bar.row.forEachIndexed { index, place ->
            // Keyed by place, so the toggle stays one control when pressing it changes its label.
            key(place) {
                val focus = CouchFocus(CouchRow.Bar, index.toUInt())
                if (place == BarPlace.MORE) {
                    TvFocusableSurface(onMore, watchBarMoreLabel().en, enabled = LocalTvFocusAllowed.current,
                        focusRequester = couch.requester(focus), onFocused = { couch.focused(focus) },
                        presentation = BarSquare, containerColor = ModernBrowseTheme.DetailsAction,
                        contentColor = ModernBrowseTheme.Text, testTag = "tv-watch-bar:more") { BrowseIcon("more", size = MoreIconSize) }
                } else bar.item(place)?.let { item ->
                    TvBarButton(item, place == BarPlace.PRIMARY, progress.takeIf { place == BarPlace.PRIMARY },
                        couch.requester(focus), { couch.focused(focus) }) { if (item.enabled) onSelect(item) }
                }
            }
        }
    }
}

/** Copper is Play's alone (ModernBrowseTheme); its lower edge shows how far playback got. */
@Composable
private fun TvBarButton(item: WatchBarItem, primary: Boolean, progress: Float?, requester: FocusRequester,
    onFocused: () -> Unit, onSelect: () -> Unit) {
    val play = primary && item.enabled
    val content = when {
        !item.enabled -> ModernBrowseTheme.Muted.copy(alpha = .6f)
        play -> ModernBrowseTheme.Canvas
        else -> ModernBrowseTheme.Text
    }
    TvFocusableSurface(onSelect, listOfNotNull(item.name, item.reason).joinToString(". "),
        Modifier.drawWithContent {
            drawContent()
            if (play && progress != null) {
                val line = 3.dp.toPx()
                val inset = 4.dp.toPx()
                val width = size.width - 2 * inset
                drawRect(ModernBrowseTheme.Canvas.copy(alpha = .25f), Offset(inset, size.height - line - inset / 2), Size(width, line))
                drawRect(ModernBrowseTheme.Canvas, Offset(inset, size.height - line - inset / 2), Size(width * progress, line))
            }
        },
        enabled = LocalTvFocusAllowed.current, focusRequester = requester, onFocused = onFocused, presentation = BarButton,
        containerColor = if (play) ModernBrowseTheme.PlayAction else ModernBrowseTheme.DetailsAction, contentColor = content,
        testTag = "tv-watch-bar:${item.place.name.lowercase()}") {
        BrowseIcon(item.icon.browseIcon, size = BarIconSize, tint = content)
        Spacer(Modifier.width(BarIconGap))
        TvCompactText(item.label, barTextRole(item.place), maxLines = 1, color = content)
    }
}

/** One line of a [TvOptionsPanel]. */
internal class TvOption(val key: String, val icon: String, val label: String, val enabled: Boolean, val reason: String?,
    val onSelect: () -> Unit)

/** What waits behind `⋯`, and a season's own controls: full names, one under another, and why any is off. */
@Composable
internal fun TvOptionsPanel(title: String, detail: String?, options: List<TvOption>, onDismiss: () -> Unit) {
    TvScaledDialog(onDismiss) {
        val requesters = remember(options.map { it.key }) { options.associate { it.key to FocusRequester() } }
        val first = (options.firstOrNull { it.enabled } ?: options.firstOrNull())?.key
        LaunchedEffect(first) {
            androidx.compose.runtime.withFrameNanos { }
            first?.let { runCatching { requesters.getValue(it).requestFocus() } }
        }
        Surface(shape = TvCompactGeometry.artShape, color = ModernBrowseTheme.Drawer, contentColor = ModernBrowseTheme.Text) {
            Column(Modifier.width(300.dp).padding(16.dp).testTag("tv-options"), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                TvCompactText(title, TvCompactTextRole.Section, maxLines = 1)
                detail?.let { TvCompactText(it, TvCompactTextRole.Metadata) }
                Spacer(Modifier.size(4.dp))
                Column(Modifier.heightIn(max = 380.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    options.forEach { option ->
                        val tint = if (option.enabled) ModernBrowseTheme.Text else ModernBrowseTheme.Muted.copy(alpha = .6f)
                        TvFocusableSurface({ if (option.enabled) { onDismiss(); option.onSelect() } },
                            listOfNotNull(option.label, option.reason).joinToString(". "), Modifier.fillMaxWidth(),
                            focusRequester = requesters.getValue(option.key), presentation = BarButton, containerColor = Color.Transparent,
                            contentColor = tint, testTag = "tv-option:${option.key}") {
                            BrowseIcon(option.icon, size = BarIconSize, tint = tint)
                            Spacer(Modifier.width(10.dp))
                            Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
                                TvCompactText(option.label, TvCompactTextRole.Control, color = tint)
                                option.reason?.let { TvCompactText(it, TvCompactTextRole.Metadata) }
                            }
                        }
                    }
                }
            }
        }
    }
}
