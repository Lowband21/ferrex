package com.ferrex.android.ui.library

import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.connectivity.CatalogCardFacts
import com.ferrex.connectivity.catalogCardCaption

@Immutable
data class LibraryCaption(val primary: String, val secondary: String? = null)

/** The order holds only a scalar. Do the join and format only for composed cells. */
@Composable
internal fun rememberLibraryCaption(
    card: LibraryMediaCard, info: BrowseMediaPresentation?, wide: Boolean,
): LibraryCaption = remember(card.cardSort, card.releaseDate, card.subtitle, card.route.mediaType, info, wide) {
    if (card.cardSort == null && (!wide || info == null)) return@remember LibraryCaption(card.subtitle)
    val year = info?.year ?: card.releaseDate?.take(4) ?: card.subtitle.substringBefore(" • ")
    val video = info?.video
    val facts = CatalogCardFacts(
        series = card.route.mediaType == BrowseMediaType.Series,
        year = year.toIntOrNull(),
        availableSeasons = info?.availableSeasons?.takeIf { it in 0..65535 }?.toUShort(),
        numberOfSeasons = info?.numberOfSeasons?.takeIf { it in 1..65535 }?.toUShort(),
        runtimeMinutes = (video?.runtimeMinutes ?: info?.runtimeMinutes)?.takeIf { it > 0 }?.toUInt(),
        ratingTenths = video?.ratingTenths?.takeIf { it in 0..100 }?.toUByte(),
        contentRating = video?.contentRating,
        resolution = video?.resolution?.takeIf { it > 0 }?.toUInt(),
        fileSize = video?.fileSize?.takeIf { it > 0L }?.toULong(),
        bitrate = video?.bitrate?.takeIf { it > 0L }?.toULong(),
    )
    val lines = catalogCardCaption(card.cardSort, facts, wide)
    val extra = buildList {
        lines.technical?.let(::add)
        if (wide) info?.genres?.ifEmpty { video?.genres.orEmpty() }
            ?.asSequence()?.filter(String::isNotBlank)?.take(2)?.forEach(::add)
    }
    LibraryCaption(lines.primary.ifBlank { card.subtitle }, extra.joinToString(" · ").takeIf(String::isNotBlank))
}

internal fun fittingFacts(text: String, fits: (String) -> Boolean): String {
    var candidate = text
    while (!fits(candidate)) {
        val split = maxOf(candidate.lastIndexOf(" · "), candidate.lastIndexOf(" • "))
        if (split < 0) {
            // Keep dates readable on a very narrow column or at large font sizes.
            return candidate.removePrefix("Added ").removePrefix("Watched ")
                .removePrefix("Created ").removePrefix("Pop. ")
        }
        candidate = candidate.substring(0, split)
    }
    return candidate
}

/** Drop optional facts as units using the actual font and column width. TalkBack keeps the full line. */
@Composable
internal fun LibraryFactLine(
    value: String,
    style: TextStyle,
    color: Color,
    modifier: Modifier = Modifier,
) {
    // Simple year labels and short values need no subcomposition.
    if (value.length <= 8 && '·' !in value && '•' !in value) {
        Text(value, modifier, style = style, color = color, maxLines = 1, softWrap = false, overflow = TextOverflow.Ellipsis)
        return
    }
    BoxWithConstraints(modifier) {
        val measurer = rememberTextMeasurer()
        val width = constraints.maxWidth
        // Use the exact same metrics as the short year above. Merging the
        // surrounding body style changes the caption's line height.
        val visible = remember(value, width, style, measurer) {
            fittingFacts(value) {
                measurer.measure(it, style, softWrap = false).size.width <= width
            }
        }
        Text(visible, style = style, color = color, maxLines = 1, softWrap = false, overflow = TextOverflow.Ellipsis,
            modifier = if (visible == value) Modifier else Modifier.semantics { contentDescription = value })
    }
}

/** Keep the existing title block height. A single-line title can leave
 * room for two rows of facts even on TV's compact grid. */
@Composable
internal fun LibraryWideFacts(
    caption: LibraryCaption, title: String, titleStyle: TextStyle, style: TextStyle,
    color: Color, textHeight: Dp, gap: Dp, hasSecondLine: Boolean, reserved: Boolean = false,
) {
    BoxWithConstraints {
        val measurer = rememberTextMeasurer()
        val width = constraints.maxWidth
        val density = LocalDensity.current
        val showSecond = reserved || (!caption.secondary.isNullOrBlank() && (hasSecondLine ||
            remember(title, width, measurer, density, titleStyle, style, textHeight, gap) {
                val heading = measurer.measure(title, titleStyle, constraints = Constraints(maxWidth = width)).size.height
                val line = measurer.measure("2024", style, softWrap = false).size.height
                heading + 2 * line <= with(density) { textHeight.roundToPx() - 2 * gap.roundToPx() }
            }))
        val single = if (showSecond || caption.secondary == null) caption.primary else
            listOf(caption.primary, caption.secondary).filter(String::isNotBlank).joinToString(" · ")
        Column {
            if (reserved || single.isNotBlank()) LibraryFactLine(single, style, color)
            if (showSecond) {
                Spacer(Modifier.height(gap))
                LibraryFactLine(caption.secondary.orEmpty(), style, color)
            }
        }
    }
}
