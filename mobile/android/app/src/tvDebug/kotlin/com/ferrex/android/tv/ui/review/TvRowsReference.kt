package com.ferrex.android.tv.ui.review

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.Poster
import com.ferrex.android.tv.ui.PosterPlaceholder
import com.ferrex.android.tv.ui.TvCompactGeometry
import com.ferrex.android.tv.ui.TvCompactTextRole
import com.ferrex.android.tv.ui.TvPosterEntry
import com.ferrex.android.tv.ui.TvResumeReading
import com.ferrex.android.tv.ui.TvRowCaption
import com.ferrex.android.tv.ui.TvRowMetrics
import com.ferrex.android.tv.ui.TvWideMaterial
import com.ferrex.android.tv.ui.tvCompactTextStyle
import com.ferrex.android.tv.ui.tvRowMetrics
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Where a compact tier shows the focused card's full line. Compared on this reference only. */
internal enum class TvFocusedLineAnchor { HeaderStart, AboveCard }

private val ReferenceShelves = listOf("Recently Added Movies", "Recently Added Series", "Unwatched", "Comfort Rewatches",
    "Award Winners", "Documentaries", "Family Night")

/**
 * Debug-only Home at a chosen number of rows, laid out from [tvRowMetrics] slots with the real art
 * components. It previews the rows design on a real display before Home adopts it; it is not
 * production UI and has no focus handling. The "focused" card is drawn, not focused.
 */
@Composable
internal fun TvRowsReference(
    rows: Int,
    posters: List<TvPosterEntry>,
    resumes: List<TvPosterEntry>,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    scope: ServerCacheScope,
    scrolled: Boolean = false,
    focusedCard: Int = 2,
    anchor: TvFocusedLineAnchor = TvFocusedLineAnchor.HeaderStart,
) {
    require(posters.isNotEmpty() && resumes.isNotEmpty())
    Row(Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas)) {
        BoxWithConstraints(Modifier.fillMaxHeight().weight(1f)) {
            val density = LocalDensity.current
            val capacity = constraints.maxHeight
            val m = remember(capacity, density.density, density.fontScale, rows) {
                tvRowMetrics(capacity, density.density, density.fontScale, rows)
            }
            Column(Modifier.fillMaxSize().clipToBounds()) {
                Spacer(Modifier.height(m.top.px()))
                val shelves = if (scrolled) m.rows else m.rows - m.resumePitches
                if (!scrolled) {
                    ResumeSection(m, resumes, images, loader, scope, focusedCard, anchor)
                    Spacer(Modifier.height(m.gap.px()))
                }
                repeat(shelves) { index ->
                    val focused = if (scrolled && index == 1) focusedCard else null
                    PosterShelf(m, ReferenceShelves[index % ReferenceShelves.size], posters, index * 11, focused,
                        anchor, images, loader, scope)
                    if (index < shelves - 1) Spacer(Modifier.height(m.gap.px()))
                }
            }
        }
    }
}

@Composable
private fun Int.px(): Dp = with(LocalDensity.current) { this@px.toDp() }

@Composable
private fun TvRowMetrics.style(role: TvCompactTextRole): TextStyle =
    tvCompactTextStyle(role).copy(fontSize = textSp(role).sp, lineHeight = lineSp(role).sp)

@Composable
private fun ResumeSection(
    m: TvRowMetrics,
    entries: List<TvPosterEntry>,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    scope: ServerCacheScope,
    focusedCard: Int,
    anchor: TvFocusedLineAnchor,
) {
    val focused = entries[focusedCard % entries.size]
    val line = if (m.density.resumeReading == TvResumeReading.Line) {
        focused.title to listOfNotNull(focused.subtitle, focused.tertiary).joinToString(" · ")
    } else null
    Column(Modifier.fillMaxWidth().height(m.resumeSlot.px())) {
        ReferenceHeader(m, "Continue Watching", icons = false, line = line, anchor = anchor,
            focusedX = m.railStart + focusedCard * (m.resumeWidth + m.cardGap))
        Spacer(Modifier.height(m.headingGap.px()))
        LazyRow(
            Modifier.fillMaxWidth(),
            userScrollEnabled = false,
            contentPadding = PaddingValues(start = m.railStart.px(), end = m.railEnd.px()),
            horizontalArrangement = Arrangement.spacedBy(m.cardGap.px()),
        ) {
            items(24) { index ->
                val entry = entries[index % entries.size]
                TvWideMaterial(entry, images, loader, scope, Modifier.width(m.resumeWidth.px()),
                    artworkFocused = index == focusedCard, artworkHeight = m.resumeHeight.px()) {
                    ResumeReading(m, entry)
                }
            }
        }
    }
}

@Composable
private fun ResumeReading(m: TvRowMetrics, entry: TvPosterEntry) {
    // Reserved lines fall at the end of the block, never between its lines.
    Column(Modifier.fillMaxWidth().height(m.resumeReading.px()).padding(horizontal = m.readingPadding.px(),
        vertical = m.readingPadding.px())) {
        when (m.density.resumeReading) {
            TvResumeReading.Line -> Row(verticalAlignment = Alignment.CenterVertically) {
                ReferenceText(entry.title, m.style(TvCompactTextRole.WideTitle), ModernBrowseTheme.Text,
                    Modifier.weight(1f, fill = false))
                entry.tertiary?.let { ReferenceText(" · $it", m.style(TvCompactTextRole.Metadata), ModernBrowseTheme.Muted) }
            }
            TvResumeReading.TitleAndSubtitle -> {
                ReferenceText(entry.title, m.style(TvCompactTextRole.WideTitle), ModernBrowseTheme.Text)
                Spacer(Modifier.height(m.readingGap.px()))
                ReferenceText(entry.subtitle, m.style(TvCompactTextRole.Metadata), ModernBrowseTheme.Muted)
            }
            TvResumeReading.Full -> {
                ReferenceText(entry.title, m.style(TvCompactTextRole.WideTitle), ModernBrowseTheme.Text, maxLines = 2)
                Spacer(Modifier.height(m.readingGap.px()))
                ReferenceText(entry.subtitle, m.style(TvCompactTextRole.Metadata), ModernBrowseTheme.Muted)
                Spacer(Modifier.height(m.readingGap.px()))
                ReferenceText(entry.playbackLabel ?: entry.actionLabel, m.style(TvCompactTextRole.Body), ModernBrowseTheme.Text)
            }
        }
    }
}

@Composable
private fun PosterShelf(
    m: TvRowMetrics,
    title: String,
    entries: List<TvPosterEntry>,
    offset: Int,
    focusedCard: Int?,
    anchor: TvFocusedLineAnchor,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    scope: ServerCacheScope,
) {
    val line = focusedCard?.takeIf { m.density.caption == TvRowCaption.None }?.let {
        val entry = entries[(offset + it) % entries.size]
        entry.title to entry.subtitle
    }
    Column(Modifier.fillMaxWidth().height(m.shelf.px())) {
        ReferenceHeader(m, title, icons = true, line = line, anchor = anchor,
            focusedX = m.railStart + (focusedCard ?: 0) * (m.posterWidth + m.cardGap))
        Spacer(Modifier.height(m.headingGap.px()))
        LazyRow(
            Modifier.fillMaxWidth(),
            userScrollEnabled = false,
            contentPadding = PaddingValues(start = m.railStart.px(), end = m.railEnd.px()),
            horizontalArrangement = Arrangement.spacedBy(m.cardGap.px()),
        ) {
            items(40) { index -> ReferencePoster(m, entries[(offset + index) % entries.size], index == focusedCard, images, loader, scope) }
        }
    }
}

@Composable
private fun ReferencePoster(
    m: TvRowMetrics,
    entry: TvPosterEntry,
    focused: Boolean,
    images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    scope: ServerCacheScope,
) {
    Column(Modifier.width(m.posterWidth.px())) {
        Box(Modifier.size(m.posterWidth.px(), m.posterHeight.px()).clip(TvCompactGeometry.artShape)
            .then(if (focused) Modifier.border(m.focusRing.px(), ModernBrowseTheme.Teal, TvCompactGeometry.artShape) else Modifier)) {
            if (entry.imageKey == null) PosterPlaceholder("No poster") else Poster(entry.imageKey, entry.title,
                entry.publicFallbackPath, images, loader, scope)
        }
        if (m.density.caption != TvRowCaption.None) {
            Spacer(Modifier.height(m.captionGap.px()))
            ReferenceText(entry.title, m.style(TvCompactTextRole.CardTitle), ModernBrowseTheme.Text,
                Modifier.height(m.cardTitleLine.px()))
        }
        if (m.density.caption == TvRowCaption.TitleAndMetadata) {
            Spacer(Modifier.height(m.captionLineGap.px()))
            ReferenceText(entry.subtitle, m.style(TvCompactTextRole.Metadata), ModernBrowseTheme.Muted,
                Modifier.height(m.metadataLine.px()))
        }
    }
}

/** Row title, the focused card's line in compact tiers, and header-height icon cells (no boxes). */
@Composable
private fun ReferenceHeader(
    m: TvRowMetrics,
    title: String,
    icons: Boolean,
    line: Pair<String, String>?,
    anchor: TvFocusedLineAnchor,
    focusedX: Int,
) {
    val spacing = m.cardGap
    Layout(
        modifier = Modifier.fillMaxWidth().height(m.header.px()),
        content = {
            ReferenceText(title, m.style(TvCompactTextRole.Section), ModernBrowseTheme.Text)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (line != null) {
                    if (anchor == TvFocusedLineAnchor.HeaderStart) {
                        Box(Modifier.width(1.dp).height(m.headerLine.px()).background(ModernBrowseTheme.Muted.copy(alpha = .35f)))
                    }
                    ReferenceText(line.first, m.style(TvCompactTextRole.WideTitle), ModernBrowseTheme.Text)
                    ReferenceText(line.second, m.style(TvCompactTextRole.Metadata), ModernBrowseTheme.Muted)
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(m.cardGap.px())) {
                if (icons) {
                    BrowseIcon("status", size = (m.headerLine * 0.7f).toInt().px(), tint = ModernBrowseTheme.Muted)
                    BrowseIcon("browse", size = (m.headerLine * 0.7f).toInt().px(), tint = ModernBrowseTheme.Muted)
                }
            }
        },
    ) { measurables, constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val iconCells = measurables[2].measure(loose)
        val iconsX = constraints.maxWidth - m.railStart - iconCells.width
        val heading = measurables[0].measure(loose.copy(maxWidth = (iconsX - m.railStart - spacing).coerceAtLeast(0)))
        val headingEnd = m.railStart + heading.width + spacing
        val focusedLine = measurables[1].measure(loose.copy(maxWidth = (iconsX - spacing - headingEnd).coerceAtLeast(0)))
        layout(constraints.maxWidth, constraints.maxHeight) {
            fun centered(height: Int) = (constraints.maxHeight - height) / 2
            heading.place(m.railStart, centered(heading.height))
            iconCells.place(iconsX, centered(iconCells.height))
            val lineX = when (anchor) {
                TvFocusedLineAnchor.HeaderStart -> headingEnd
                TvFocusedLineAnchor.AboveCard -> focusedX.coerceAtMost(iconsX - spacing - focusedLine.width).coerceAtLeast(headingEnd)
            }
            focusedLine.place(lineX, centered(focusedLine.height))
        }
    }
}

@Composable
private fun ReferenceText(text: String, style: TextStyle, color: Color, modifier: Modifier = Modifier, maxLines: Int = 1) {
    Text(text, modifier, color = color, style = style, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
}
