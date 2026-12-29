package com.ferrex.android.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.float
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The Android theme's compiled values equal design/tokens/shipped.json, the bundle the generated
 * FerrexTokens constants come from. Run against the hand-written values before generation and
 * against the generated ones after, it proves the switch changed no value (D3 zero-diff step).
 */
class ShippedTokensTest {
    private val bundle = Json.parseToJsonElement(
        requireNotNull(javaClass.classLoader?.getResourceAsStream("shipped.json")).use { it.readBytes() }.decodeToString(),
    ).jsonObject

    /** Base tokens with one platform's overrides applied (shipped.json uses no aliases). */
    private fun resolve(platform: String): Map<String, JsonObject> {
        val tokens = bundle.getValue("tokens").jsonObject.mapValues { it.value.jsonObject }.toMutableMap()
        bundle["platform_overrides"]?.jsonObject?.get(platform)?.jsonObject?.forEach { (name, token) ->
            check(name in tokens) { "$platform overrides unknown $name" }
            tokens[name] = token.jsonObject
        }
        return tokens
    }

    private val mobile = resolve("android_mobile")
    private val tv = resolve("android_tv")

    private fun value(tokens: Map<String, JsonObject>, name: String) = requireNotNull(tokens[name]) { name }.getValue("\$value")

    private fun color(tokens: Map<String, JsonObject>, name: String): Color {
        val hex = value(tokens, name).jsonPrimitive.content
        val rgba = hex.removePrefix("#").toLong(16)
        return Color((rgba and 0xFF shl 24) or (rgba ushr 8))
    }

    private fun dp(tokens: Map<String, JsonObject>, name: String) = value(tokens, name).jsonObject.getValue("value").jsonPrimitive.float
    private fun number(tokens: Map<String, JsonObject>, name: String) = value(tokens, name).jsonPrimitive.float
    private fun millis(tokens: Map<String, JsonObject>, name: String) = value(tokens, name).jsonObject.getValue("value").jsonPrimitive.int

    private fun assertColor(name: String, actual: Color, tokens: Map<String, JsonObject> = mobile) = assertEquals(name, color(tokens, name), actual)
    private fun assertDp(name: String, actual: Dp, tokens: Map<String, JsonObject> = mobile) = assertEquals(name, dp(tokens, name), actual.value, 0f)
    private fun assertNumber(name: String, actual: Float) = assertEquals(name, number(mobile, name), actual, 0f)

    /** Every color token as the pages read it. */
    private fun colors(): List<Pair<String, Color>> {
        val p = FerrexDesignTokens.Palette
        val b = ModernBrowseTheme
        return listOf(
            "color.slate.black" to p.SlateBlack, "color.background" to p.SlateCanvas, "color.surface" to p.SlatePanel,
            "color.slate.surface" to p.SlateSurface, "color.slate.elevated" to p.SlateElevated, "color.slate.line" to p.SlateLine,
            "color.text.primary" to p.TextPrimary, "color.text.secondary" to p.TextSecondary, "color.text.muted" to p.TextMuted,
            "color.accent" to p.SignalCyan, "color.signal.cyan_dim" to p.SignalCyanDim, "color.signal.blue" to p.SignalBlue,
            "color.private.violet" to p.PrivateViolet, "color.private.violet_dim" to p.PrivateVioletDim,
            "color.status.success" to p.Success, "color.status.warning" to p.Warning, "color.status.error" to p.Error,
            "color.status.error_dim" to p.ErrorDim, "color.poster.scrim" to p.PosterScrim, "color.poster.fallback" to p.PosterFallback,
            "color.wash.focus" to p.FocusWash, "color.wash.violet" to p.VioletWash,
            "color.browse.canvas" to b.Canvas, "color.browse.drawer" to b.Drawer, "color.browse.text" to b.Text, "color.browse.muted" to b.Muted,
            "color.browse.play_action" to b.PlayAction, "color.browse.on_play_action" to b.OnPlayAction,
            "color.browse.details_action" to b.DetailsAction, "color.browse.progress" to b.Progress, "color.browse.track" to b.Track,
            "color.browse.card" to b.Card, "color.browse.card_line" to b.CardLine, "color.browse.badge_line" to b.BadgeLine,
            "color.browse.panel" to b.Panel, "color.browse.raised" to b.Raised, "color.browse.line" to b.Line, "color.browse.unseen" to b.Unseen,
            "color.browse.sign_in" to b.SignIn, "color.browse.header" to b.Header, "color.browse.header_cell" to b.HeaderCell,
            "color.browse.header_chosen" to b.HeaderChosen, "color.browse.header_context" to b.HeaderContext,
            "color.browse.header_rule" to b.HeaderRule,
        )
    }

    @Test
    fun everyColorMatchesTheShippedBundle() {
        val shown = colors()
        for (tokens in listOf(mobile, tv)) {
            val names = tokens.filterValues { it.getValue("\$type").jsonPrimitive.content == "color" }.keys
            assertEquals(names, shown.map { it.first }.toSet())
            for ((name, actual) in shown) assertColor(name, actual, tokens)
        }
        assertEquals(shown.toMap(), ColorToken.entries.associate { it.key to it.shipped })
    }

    @Test
    fun everyColorFollowsTheLook() {
        try {
            for (look in listOf(SampleLook.Violet, SampleLook.Warm)) {
                Look.colors = look.colors
                assertEquals("$look", ColorToken.entries.associate { it.key to look.colors[it] }, colors().toMap())
            }
        } finally {
            Look.colors = LookColors.Shipped
        }
    }

    @Test
    fun spacingRadiiMotionAndPosterMatchTheShippedBundle() {
        val s = FerrexDesignTokens.Space
        listOf(
            "space.none" to s.None, "space.xxs" to s.Xxs, "space.xs" to s.Xs, "space.sm" to s.Sm, "space.md" to s.Md,
            "space.lg" to s.Lg, "space.xl" to s.Xl, "space.xxl" to s.Xxl, "space.xxxl" to s.Xxxl,
            "space.screen.phone_horizontal" to s.ScreenPhoneHorizontal, "space.screen.phone_vertical" to s.ScreenPhoneVertical,
            "space.screen.tv_horizontal" to s.ScreenTvHorizontal, "space.screen.tv_vertical" to s.ScreenTvVertical,
            "radius.card" to FerrexDesignTokens.ShapeRadii.DecorativeContainer, "radius.control" to FerrexDesignTokens.ShapeRadii.Button,
            "radius.focus_surface" to FerrexDesignTokens.ShapeRadii.FocusSurface,
            "radius.dialog_picker" to FerrexDesignTokens.ShapeRadii.DialogPicker, "radius.pill" to FerrexDesignTokens.ShapeRadii.Pill,
            "poster.phone_compact_width" to FerrexDesignTokens.Poster.PhoneCompactWidth, "poster.width" to FerrexDesignTokens.Poster.PhoneWidth,
            "poster.phone_grid_min" to FerrexDesignTokens.Poster.PhoneGridMin, "poster.tv_grid_min" to FerrexDesignTokens.Poster.TvGridMin,
            "poster.tv_card_min_height" to FerrexDesignTokens.Poster.TvCardMinHeight,
        ).forEach { (name, actual) -> assertDp(name, actual) }
        assertDp("poster.width", FerrexDesignTokens.Poster.TvWidth, tv)
        assertNumber("poster.aspect_ratio", FerrexDesignTokens.Poster.AspectRatio)
        assertEquals(millis(mobile, "motion.focus"), FerrexDesignTokens.Motion.FocusMillis)
        assertEquals(millis(mobile, "motion.surface"), FerrexDesignTokens.Motion.SurfaceMillis)
        assertEquals(millis(mobile, "motion.poster_reveal"), FerrexDesignTokens.Motion.PosterRevealMillis)
    }

    @Test
    fun gridTvStatusAndFocusMatchTheShippedBundle() {
        val phone = FerrexDesignTokens.DenseLibraryGrid.phone
        val grid = FerrexDesignTokens.DenseLibraryGrid.tv
        listOf(
            "grid.dense.phone.min_cell_width" to phone.minCellWidth, "grid.dense.phone.horizontal_spacing" to phone.horizontalSpacing,
            "grid.dense.phone.card_min_height" to phone.cardMinHeight, "grid.dense.phone.min_interactive_size" to phone.minInteractiveSize,
            "grid.dense.phone.compact_max_height" to FerrexDesignTokens.DenseLibraryGrid.phoneCompactMaxHeight,
            "grid.dense.phone.expanded_max_height" to FerrexDesignTokens.DenseLibraryGrid.phoneExpandedMaxHeight,
            "grid.dense.tv.min_cell_width" to grid.minCellWidth, "grid.dense.tv.card_min_height" to grid.cardMinHeight,
            "grid.dense.tv.control_panel_max_width" to FerrexDesignTokens.DenseLibraryGrid.tvControlPanelMaxWidth,
        ).forEach { (name, actual) -> assertDp(name, actual) }
        val t = FerrexDesignTokens.Tv
        listOf(
            "tv.home_max_width" to t.HomeMaxWidth, "tv.detail_max_width" to t.DetailMaxWidth, "tv.diagnostics_max_width" to t.DiagnosticsMaxWidth,
            "tv.form_action_max_width" to t.FormActionMaxWidth, "tv.action_panel_max_width" to t.ActionPanelMaxWidth,
            "tv.recovery_action_max_width" to t.RecoveryActionMaxWidth, "tv.diagnostics_action_max_width" to t.DiagnosticsActionMaxWidth,
            "tv.player_panel_max_width" to t.PlayerPanelMaxWidth, "tv.player_picker_max_width" to t.PlayerPickerMaxWidth,
            "tv.player_action_max_width" to t.PlayerActionMaxWidth, "tv.player_progress_width" to t.PlayerProgressWidth,
            "tv.player_safe_button_width" to t.PlayerSafeButtonWidth, "tv.search_thumbnail_width" to t.SearchThumbnailWidth,
            "tv.detail_artwork_min_height" to t.DetailArtworkMinHeight, "tv.detail_artwork_max_height" to t.DetailArtworkMaxHeight,
            "tv.track_list_max_height" to t.TrackListMaxHeight, "tv.action_min_width" to t.ActionMinWidth, "tv.action_max_width" to t.ActionMaxWidth,
            "tv.search_result_min_height" to t.SearchResultMinHeight, "tv.full_screen_vertical_padding" to t.FullScreenVerticalPadding,
            "tv.detail_vertical_padding" to t.DetailVerticalPadding, "tv.player_chrome_top_padding" to t.PlayerChromeTopPadding,
            "tv.player_chrome_bottom_padding" to t.PlayerChromeBottomPadding, "tv.player_chrome_horizontal_padding" to t.PlayerChromeHorizontalPadding,
        ).forEach { (name, actual) -> assertDp(name, actual) }
        val a = FerrexDesignTokens.StatusAlpha
        assertNumber("alpha.status.primary_container", a.PrimaryContainer)
        assertNumber("alpha.status.secondary_container", a.SecondaryContainer)
        assertNumber("alpha.status.disabled_container", a.DisabledContainer)
        assertNumber("alpha.status.disabled_content", a.DisabledContent)
        val f = FerrexDesignTokens.Focus
        assertNumber("focus.tv.focused_scale", f.TvFocusedScale)
        assertNumber("focus.tv.resting_scale", f.TvRestingScale)
        assertDp("focus.tv.focused_border", f.TvFocusedBorder)
        assertDp("focus.tv.resting_border", f.TvRestingBorder)
        assertDp("focus.tv.resting_focus_border", f.TvRestingFocusBorder)
        assertDp("focus.tv.focused_elevation", f.TvFocusedElevation)
        assertDp("focus.tv.button_min_height", f.TvButtonMinHeight)
        val art = f.tvTreatment(TvFocusTreatmentRole.MediaArt)
        assertNumber("focus.tv.media_art.focused_scale", art.focusedScale)
        assertDp("focus.tv.media_art.focused_border", art.focusedBorder)
        assertDp("focus.tv.media_art.focused_elevation", art.focusedElevation)
        assertNumber("focus.tv.recovery.focused_scale", f.tvTreatment(TvFocusTreatmentRole.Recovery).focusedScale)
        assertNumber("focus.tv.destructive.focused_scale", f.tvTreatment(TvFocusTreatmentRole.Destructive).focusedScale)
        val helper = f.tvTreatment(TvFocusTreatmentRole.Helper)
        assertNumber("focus.tv.helper.focused_scale", helper.focusedScale)
        assertDp("focus.tv.helper.focused_border", helper.focusedBorder)
        assertDp("focus.tv.helper.focused_elevation", helper.focusedElevation)
    }
}
