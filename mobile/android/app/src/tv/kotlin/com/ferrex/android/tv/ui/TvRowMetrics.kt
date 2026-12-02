package com.ferrex.android.tv.ui

import kotlin.math.ceil
import kotlin.math.roundToInt

/** Poster caption lines reserved for a row density. A fixed reservation keeps every shelf one pitch tall. */
internal enum class TvRowCaption { TitleAndMetadata, Title, None }

/** Reading plane under Continue Watching art. */
internal enum class TvResumeReading { TitleAndSubtitle, Line, Full }

/**
 * Rows on Home: the per-device density choice. [scale] sizes chrome and text only. Shelf
 * geometry comes from [tvRowMetrics] in whole pixels, so the chosen number of shelves fills
 * the Home viewport on every display.
 */
internal data class TvRowDensity(
    val rows: Int,
    val scale: Float,
    val caption: TvRowCaption,
    val resumePitches: Int,
    val resumeReading: TvResumeReading,
) {
    companion object {
        val Supported = 2..5
        const val DefaultRows = 3

        fun of(rows: Int): TvRowDensity = when (rows.coerceIn(Supported)) {
            2 -> TvRowDensity(2, 1.15f, TvRowCaption.TitleAndMetadata, 1, TvResumeReading.TitleAndSubtitle)
            3 -> TvRowDensity(3, 0.86f, TvRowCaption.TitleAndMetadata, 1, TvResumeReading.TitleAndSubtitle)
            4 -> TvRowDensity(4, 0.76f, TvRowCaption.Title, 1, TvResumeReading.Line)
            else -> TvRowDensity(5, 0.68f, TvRowCaption.None, 2, TvResumeReading.Full)
        }
    }
}

/** Absolute size (sp) below which a TV text role stops shrinking with the row scale. */
internal val TvCompactTextRole.floorSp: Float
    get() = when (this) {
        TvCompactTextRole.Heading, TvCompactTextRole.Section -> 12f
        TvCompactTextRole.WideTitle, TvCompactTextRole.ContinueTitle -> 11f
        TvCompactTextRole.CardTitle, TvCompactTextRole.Control -> 10f
        TvCompactTextRole.Body, TvCompactTextRole.Metadata -> 9f
    }

internal fun TvCompactTextRole.scaledSp(scale: Float): Float = maxOf(size * scale, floorSp)

internal fun TvCompactTextRole.scaledLineSp(scale: Float): Float = scaledSp(scale) * lineHeight.toFloat() / size

/**
 * Home geometry for one measured viewport, in physical pixels. Media shelves are [pitch] apart
 * and every section occupies whole pitches, so a window that starts on a section edge also ends
 * on one: no shelf is ever partly shown and no blank band grows below the last one. The spacing
 * the owner tuned (shelf gap, heading gap, page insets) and the focus ring do not scale.
 */
internal data class TvRowMetrics(
    val density: TvRowDensity,
    /** Shelves that fill the viewport. Fewer than requested only when the viewport cannot hold them. */
    val rows: Int,
    val pixelsPerDp: Float,
    val fontScale: Float,
    val top: Int,
    /** Bottom inset, including [slack]. */
    val bottom: Int,
    /** The sub-pitch remainder (always fewer pixels than [rows]) given to the bottom inset. */
    val slack: Int,
    val gap: Int,
    val headingGap: Int,
    val cardGap: Int,
    val railStart: Int,
    val railEnd: Int,
    val focusRing: Int,
    val pitch: Int,
    val shelf: Int,
    val header: Int,
    val headerLine: Int,
    val caption: Int,
    val captionGap: Int,
    val captionLineGap: Int,
    val cardTitleLine: Int,
    val metadataLine: Int,
    val posterWidth: Int,
    val posterHeight: Int,
    val resumePitches: Int,
    val resumeSlot: Int,
    val resumeReading: Int,
    val readingPadding: Int,
    val readingGap: Int,
    val wideTitleLine: Int,
    val bodyLine: Int,
    val resumeWidth: Int,
    val resumeHeight: Int,
) {
    val scale: Float get() = density.scale

    /** Whole pitches a section of [height] pixels needs; it is then laid out [sectionHeight] tall. */
    fun sectionPitches(height: Int): Int = maxOf(1, (height + gap + pitch - 1) / pitch)

    fun sectionHeight(pitches: Int): Int = pitches * pitch - gap

    /**
     * The scrolling window: exactly [rows] pitches. [top] and [bottom] stay outside it, so a
     * scrolled window keeps the same margins as the first one.
     */
    val window: Int get() = rows * pitch

    /** Section edges inside [window]: every section with the gap after it spans whole pitches. */
    fun homeEdges(keys: List<String>, sizes: Map<String, Int>): List<Int>? = tvShelfEdges(keys, sizes, gap, 0, gap)

    fun textSp(role: TvCompactTextRole): Float = role.scaledSp(scale)

    fun lineSp(role: TvCompactTextRole): Float = role.scaledLineSp(scale)
}

private const val MinimumPosterDp = 48f

/** [capacity] is the measured Home viewport height in pixels; [pixelsPerDp] and [fontScale] are the display's. */
internal fun tvRowMetrics(capacity: Int, pixelsPerDp: Float, fontScale: Float, requestedRows: Int): TvRowMetrics {
    require(capacity > 0 && pixelsPerDp > 0f && fontScale > 0f)
    val density = TvRowDensity.of(requestedRows)
    val s = density.scale
    fun px(dp: Float): Int = (dp * pixelsPerDp).roundToInt()
    fun line(role: TvCompactTextRole): Int = ceil(role.scaledLineSp(s) * fontScale * pixelsPerDp).toInt()

    val top = px(12f)
    val baseBottom = px(16f)
    val gap = px(8f)
    val headingGap = px(4f)
    val headerLine = line(TvCompactTextRole.Section)
    val header = headerLine + px(2f)
    val captionGap = px(6f * s)
    val captionLineGap = px(3f * s)
    val cardTitleLine = line(TvCompactTextRole.CardTitle)
    val metadataLine = line(TvCompactTextRole.Metadata)
    val caption = when (density.caption) {
        TvRowCaption.TitleAndMetadata -> captionGap + cardTitleLine + captionLineGap + metadataLine
        TvRowCaption.Title -> captionGap + cardTitleLine
        TvRowCaption.None -> 0
    }

    val available = (capacity - top - baseBottom).coerceAtLeast(1)
    val fixed = header + headingGap + caption
    val minimumPoster = px(MinimumPosterDp)
    var rows = density.rows
    while (rows > 1 && (available + gap) / rows - gap - fixed < minimumPoster) rows--
    val pitch = (available + gap) / rows
    val shelf = pitch - gap
    val slack = available + gap - rows * pitch
    val posterHeight = (shelf - fixed).coerceAtLeast(1)

    val resumePitches = density.resumePitches.coerceAtMost(rows)
    val resumeSlot = resumePitches * pitch - gap
    val readingPadding = px(8f * s)
    val readingGap = px(4f * s)
    val wideTitleLine = line(TvCompactTextRole.WideTitle)
    val bodyLine = line(TvCompactTextRole.Body)
    val resumeReading = when (density.resumeReading) {
        TvResumeReading.Line -> readingPadding + wideTitleLine + readingPadding
        TvResumeReading.TitleAndSubtitle -> readingPadding + wideTitleLine + readingGap + metadataLine + readingPadding
        TvResumeReading.Full -> readingPadding + 2 * wideTitleLine + readingGap + metadataLine + readingGap +
            bodyLine + readingPadding
    }
    val resumeHeight = (resumeSlot - header - headingGap - resumeReading).coerceAtLeast(1)

    return TvRowMetrics(
        density = density,
        rows = rows,
        pixelsPerDp = pixelsPerDp,
        fontScale = fontScale,
        top = top,
        bottom = baseBottom + slack,
        slack = slack,
        gap = gap,
        headingGap = headingGap,
        cardGap = px(maxOf(12f * s, 8f)),
        railStart = px(24f * s),
        railEnd = px(16f * s),
        focusRing = px(2f),
        pitch = pitch,
        shelf = shelf,
        header = header,
        headerLine = headerLine,
        caption = caption,
        captionGap = captionGap,
        captionLineGap = captionLineGap,
        cardTitleLine = cardTitleLine,
        metadataLine = metadataLine,
        posterWidth = (posterHeight * 2f / 3f).roundToInt(),
        posterHeight = posterHeight,
        resumePitches = resumePitches,
        resumeSlot = resumeSlot,
        resumeReading = resumeReading,
        readingPadding = readingPadding,
        readingGap = readingGap,
        wideTitleLine = wideTitleLine,
        bodyLine = bodyLine,
        resumeWidth = (resumeHeight * 16f / 9f).roundToInt(),
        resumeHeight = resumeHeight,
    )
}
