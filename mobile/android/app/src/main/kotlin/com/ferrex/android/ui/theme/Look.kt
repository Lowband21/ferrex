package com.ferrex.android.ui.theme

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import com.ferrex.android.ui.theme.generated.FerrexTokens as Tokens

/** Every color token of the shipped bundle, with the value it has until somebody chooses another look. */
internal enum class ColorToken(val key: String, argb: Long) {
    Accent(Tokens.Keys.ColorAccent, Tokens.ColorAccent),
    Background(Tokens.Keys.ColorBackground, Tokens.ColorBackground),
    BrowseBadgeLine(Tokens.Keys.ColorBrowseBadgeLine, Tokens.ColorBrowseBadgeLine),
    BrowseCanvas(Tokens.Keys.ColorBrowseCanvas, Tokens.ColorBrowseCanvas),
    BrowseCard(Tokens.Keys.ColorBrowseCard, Tokens.ColorBrowseCard),
    BrowseCardLine(Tokens.Keys.ColorBrowseCardLine, Tokens.ColorBrowseCardLine),
    BrowseDetailsAction(Tokens.Keys.ColorBrowseDetailsAction, Tokens.ColorBrowseDetailsAction),
    BrowseDrawer(Tokens.Keys.ColorBrowseDrawer, Tokens.ColorBrowseDrawer),
    BrowseHeader(Tokens.Keys.ColorBrowseHeader, Tokens.ColorBrowseHeader),
    BrowseHeaderCell(Tokens.Keys.ColorBrowseHeaderCell, Tokens.ColorBrowseHeaderCell),
    BrowseHeaderChosen(Tokens.Keys.ColorBrowseHeaderChosen, Tokens.ColorBrowseHeaderChosen),
    BrowseHeaderContext(Tokens.Keys.ColorBrowseHeaderContext, Tokens.ColorBrowseHeaderContext),
    BrowseHeaderRule(Tokens.Keys.ColorBrowseHeaderRule, Tokens.ColorBrowseHeaderRule),
    BrowseLine(Tokens.Keys.ColorBrowseLine, Tokens.ColorBrowseLine),
    BrowseMuted(Tokens.Keys.ColorBrowseMuted, Tokens.ColorBrowseMuted),
    BrowseOnPlayAction(Tokens.Keys.ColorBrowseOnPlayAction, Tokens.ColorBrowseOnPlayAction),
    BrowsePanel(Tokens.Keys.ColorBrowsePanel, Tokens.ColorBrowsePanel),
    BrowsePlayAction(Tokens.Keys.ColorBrowsePlayAction, Tokens.ColorBrowsePlayAction),
    BrowseProgress(Tokens.Keys.ColorBrowseProgress, Tokens.ColorBrowseProgress),
    BrowseRaised(Tokens.Keys.ColorBrowseRaised, Tokens.ColorBrowseRaised),
    BrowseSignIn(Tokens.Keys.ColorBrowseSignIn, Tokens.ColorBrowseSignIn),
    BrowseText(Tokens.Keys.ColorBrowseText, Tokens.ColorBrowseText),
    BrowseTrack(Tokens.Keys.ColorBrowseTrack, Tokens.ColorBrowseTrack),
    BrowseUnseen(Tokens.Keys.ColorBrowseUnseen, Tokens.ColorBrowseUnseen),
    PosterFallback(Tokens.Keys.ColorPosterFallback, Tokens.ColorPosterFallback),
    PosterScrim(Tokens.Keys.ColorPosterScrim, Tokens.ColorPosterScrim),
    PrivateViolet(Tokens.Keys.ColorPrivateViolet, Tokens.ColorPrivateViolet),
    PrivateVioletDim(Tokens.Keys.ColorPrivateVioletDim, Tokens.ColorPrivateVioletDim),
    SignalBlue(Tokens.Keys.ColorSignalBlue, Tokens.ColorSignalBlue),
    SignalCyanDim(Tokens.Keys.ColorSignalCyanDim, Tokens.ColorSignalCyanDim),
    SlateBlack(Tokens.Keys.ColorSlateBlack, Tokens.ColorSlateBlack),
    SlateElevated(Tokens.Keys.ColorSlateElevated, Tokens.ColorSlateElevated),
    SlateLine(Tokens.Keys.ColorSlateLine, Tokens.ColorSlateLine),
    SlateSurface(Tokens.Keys.ColorSlateSurface, Tokens.ColorSlateSurface),
    StatusError(Tokens.Keys.ColorStatusError, Tokens.ColorStatusError),
    StatusErrorDim(Tokens.Keys.ColorStatusErrorDim, Tokens.ColorStatusErrorDim),
    StatusSuccess(Tokens.Keys.ColorStatusSuccess, Tokens.ColorStatusSuccess),
    StatusWarning(Tokens.Keys.ColorStatusWarning, Tokens.ColorStatusWarning),
    Surface(Tokens.Keys.ColorSurface, Tokens.ColorSurface),
    TextMuted(Tokens.Keys.ColorTextMuted, Tokens.ColorTextMuted),
    TextPrimary(Tokens.Keys.ColorTextPrimary, Tokens.ColorTextPrimary),
    TextSecondary(Tokens.Keys.ColorTextSecondary, Tokens.ColorTextSecondary),
    WashFocus(Tokens.Keys.ColorWashFocus, Tokens.ColorWashFocus),
    WashViolet(Tokens.Keys.ColorWashViolet, Tokens.ColorWashViolet),
    ;

    val shipped = Color(argb)
}

/** One set of values for all color tokens. */
internal class LookColors private constructor(private val values: List<Color>) {
    operator fun get(token: ColorToken): Color = values[token.ordinal]

    override fun equals(other: Any?) = other is LookColors && other.values == values

    override fun hashCode() = values.hashCode()

    companion object {
        val Shipped = LookColors(ColorToken.entries.map { it.shipped })

        /** The server's colors, written `#RRGGBBAA` under their names. What is missing or unreadable stays as shipped. */
        fun of(named: Map<String, String>) =
            LookColors(ColorToken.entries.map { token -> named[token.key]?.let(::parsed) ?: token.shipped })

        private val Written = Regex("#[0-9A-Fa-f]{8}")

        private fun parsed(written: String): Color? {
            if (!Written.matches(written)) return null
            val rgba = written.drop(1).toLong(16)
            return Color((rgba and 0xFF shl 24) or (rgba ushr 8))
        }
    }
}

/**
 * What the app shows now of the look that somebody chose for their account in the desktop app.
 * The tokens read [colors] on every use, so whatever is composed or drawn follows a change at once.
 */
internal object Look {
    var colors by mutableStateOf(LookColors.Shipped)

    /** The finished picture behind the pages; null shows the canvas. */
    var picture by mutableStateOf<ImageBitmap?>(null)
}
