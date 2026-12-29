package com.ferrex.android.ui.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.detail.DetailWatchBar
import com.ferrex.android.core.detail.WatchBarItem
import com.ferrex.android.core.detail.WatchBarTarget
import com.ferrex.android.core.detail.WatchBarWidth
import com.ferrex.android.core.detail.browseIcon
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.components.textStyle
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.presentation.core.BarPlace
import com.ferrex.presentation.ffi.watchBarMoreLabel

private val BarIcon = 48.dp
private val BarGap = 6.dp
/** Material's own, beside a button's label. */
private val BarPlayPadding = 24.dp

/** What [PhoneWatchBar] takes of a row [width] wide, so what it plays is always named in full. */
@Composable
internal fun rememberPhoneBarWidth(width: Dp): WatchBarWidth {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val play = TheaterPlateTypographyRole.ActionLabel.textStyle(TheaterPlateDensityRole.PhonePortrait)
    return remember(width, density, play, measurer) {
        WatchBarWidth(width.value.toDouble(), BarIcon.value.toDouble(), BarGap.value.toDouble()) { item ->
            if (item.place != BarPlace.PRIMARY) BarIcon.value.toDouble() else {
                val text = measurer.measure(item.label, play, maxLines = 1, softWrap = false)
                // A whole unit over, since a label measured to the pixel may still ellipsize.
                (BarPlayPadding * 2 + 1.dp + with(density) { text.size.width.toDp() }).value.toDouble()
            }
        }
    }
}

/** The page's only watch bar. The selected season uses [PhoneWatchMenu] beside its tabs. */
@Composable
internal fun PhoneWatchBar(bar: DetailWatchBar, itemTag: (WatchBarItem) -> String?,
    onSelect: (WatchBarItem) -> Unit) {
    val playable = bar.primary?.enabled == true
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(BarGap)) {
        bar.primary?.let { play ->
            MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(
                primary = ModernBrowseTheme.PlayAction, onPrimary = ModernBrowseTheme.OnPlayAction,
            )) {
                PhoneBarButton(play, FerrexActionRole.Primary, "phone-detail-playback", Modifier.weight(1f)) { onSelect(play) }
            }
        }
        bar.inline.forEach { item ->
            val itemTestTag = if (item.place == BarPlace.SAVE) "detail-save" else "phone-detail-watch"
            // Where nothing plays, saving is the main thing left to do.
            if (item.place == BarPlace.SAVE && !playable) PhoneBarButton(item, FerrexActionRole.Primary, itemTestTag, Modifier.weight(1f)) { onSelect(item) }
            else IconButton({ onSelect(item) }, Modifier.size(BarIcon).testTag(itemTestTag).semantics { contentDescription = item.name }, item.enabled) {
                BrowseIcon(item.icon.browseIcon, tint = if (item.enabled) ModernBrowseTheme.Teal else ModernBrowseTheme.Muted)
            }
        }
        PhoneWatchMenu(bar.more, "phone-detail-more", itemTag, onSelect = onSelect)
    }
}

/** A season menu names its scope even if its tab has scrolled out of view. */
@Composable
internal fun PhoneWatchMenu(items: List<WatchBarItem>, tag: String, itemTag: (WatchBarItem) -> String?,
    season: String? = null, onSelect: (WatchBarItem) -> Unit) {
    if (items.isEmpty()) return
    var menuOpen by remember(tag, season) { mutableStateOf(false) }
    val name = remember(season) { if (season == null) watchBarMoreLabel().en else "$season options" }
    Box {
        IconButton({ menuOpen = true }, Modifier.size(BarIcon).testTag(tag).semantics { contentDescription = name }) { BrowseIcon("more") }
        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
            if (season != null) {
                Text(season, Modifier.padding(horizontal = 16.dp, vertical = 8.dp), style = MaterialTheme.typography.titleSmall)
                HorizontalDivider()
            }
            items.forEachIndexed { index, item ->
                if (index > 0 && items[index - 1].place == BarPlace.RECOVERY && item.place != BarPlace.RECOVERY) {
                    HorizontalDivider()
                }
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(item.name)
                            item.reason?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                        }
                    },
                    onClick = { menuOpen = false; onSelect(item) },
                    modifier = itemTag(item)?.let { Modifier.testTag(it) } ?: Modifier,
                    leadingIcon = { BrowseIcon(item.icon.browseIcon, tint = if (item.enabled) ModernBrowseTheme.Text else ModernBrowseTheme.Muted) },
                    enabled = item.enabled,
                )
            }
        }
    }
}

@Composable
private fun PhoneBarButton(item: WatchBarItem, role: FerrexActionRole, tag: String, modifier: Modifier, onSelect: () -> Unit) =
    FerrexActionButton(label = item.label, role = role, onClick = onSelect, enabled = item.enabled, testTag = tag, contentDescription = item.name,
        modifier = modifier.heightIn(min = 48.dp))

/** A page's control runs through its Rust controller; one this app adds runs itself. */
internal fun WatchBarItem.select(onAction: (com.ferrex.android.core.detail.DetailPageAction) -> Unit) = when (val target = target) {
    is WatchBarTarget.Action -> onAction(target.action)
    is WatchBarTarget.Extra -> target.extra.onSelect()
}
