package com.ferrex.android.ui.theme

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlin.math.floor

/** TV focus treatment families used by Theater Plate action, recovery, helper, and media-art surfaces. */
enum class TvFocusTreatmentRole {
    Action,
    MediaArt,
    Recovery,
    Destructive,
    Helper,
}

/** Deterministic D-pad focus geometry that keeps media-art grounding separate from focus chrome. */
data class TvFocusTreatmentTokens(
    val role: TvFocusTreatmentRole,
    val restingScale: Float,
    val focusedScale: Float,
    val restingBorder: Dp,
    val focusedBorder: Dp,
    val focusedElevation: Dp,
    val mediaGroundingClearance: Dp,
)

/**
 * Android chrome categories used by shared primitives to separate functional affordances from
 * decorative cards. Resting containers/borders are disallowed for normal layout sections; only
 * explicit status, action, focus, dialog, or progress categories may keep visible chrome.
 */
enum class FerrexChromeCategory(
    val allowsRestingContainer: Boolean,
    val allowsRestingBorder: Boolean,
    val allowsPersistentRoundedShape: Boolean,
    val allowsFocusedOutline: Boolean,
) {
    LayoutOnly(
        allowsRestingContainer = false,
        allowsRestingBorder = false,
        allowsPersistentRoundedShape = false,
        allowsFocusedOutline = false,
    ),
    DividerOnly(
        allowsRestingContainer = false,
        allowsRestingBorder = false,
        allowsPersistentRoundedShape = false,
        allowsFocusedOutline = false,
    ),
    StatusBand(
        allowsRestingContainer = true,
        allowsRestingBorder = false,
        allowsPersistentRoundedShape = false,
        allowsFocusedOutline = false,
    ),
    FunctionalButton(
        allowsRestingContainer = true,
        allowsRestingBorder = true,
        allowsPersistentRoundedShape = true,
        allowsFocusedOutline = true,
    ),
    FocusOnly(
        allowsRestingContainer = false,
        allowsRestingBorder = false,
        allowsPersistentRoundedShape = false,
        allowsFocusedOutline = true,
    ),
    DialogPicker(
        allowsRestingContainer = true,
        allowsRestingBorder = true,
        allowsPersistentRoundedShape = true,
        allowsFocusedOutline = false,
    ),
    ProgressStatus(
        allowsRestingContainer = true,
        allowsRestingBorder = false,
        allowsPersistentRoundedShape = true,
        allowsFocusedOutline = false,
    ),
}

/** Pure sizing contract for full-library dense grids without coupling home rails or detail cards. */
data class DenseLibraryGridSpec(
    val minCellWidth: Dp,
    val horizontalSpacing: Dp,
    val verticalSpacing: Dp,
    val contentPaddingHorizontal: Dp,
    val contentPaddingVertical: Dp,
    val cardMinHeight: Dp,
    val minInteractiveSize: Dp,
) {
    init {
        require(minCellWidth.value.isFinite() && minCellWidth.value > 0f) { "Dense grid minimum cell width must be positive" }
        require(horizontalSpacing.value.isFinite() && horizontalSpacing.value >= 0f) { "Dense grid horizontal spacing must be non-negative" }
        require(verticalSpacing.value.isFinite() && verticalSpacing.value >= 0f) { "Dense grid vertical spacing must be non-negative" }
        require(contentPaddingHorizontal.value.isFinite() && contentPaddingHorizontal.value >= 0f) { "Dense grid horizontal padding must be non-negative" }
        require(contentPaddingVertical.value.isFinite() && contentPaddingVertical.value >= 0f) { "Dense grid vertical padding must be non-negative" }
        require(cardMinHeight.value.isFinite() && cardMinHeight.value > 0f) { "Dense grid card minimum height must be positive" }
        require(minInteractiveSize.value.isFinite() && minInteractiveSize.value >= 48f) { "Dense grid touch target must be at least 48dp" }
    }

    fun columnsFor(availableWidth: Dp): Int {
        val contentWidth = (availableWidth.finiteDpValue() - (contentPaddingHorizontal.value * 2f)).coerceAtLeast(minCellWidth.value)
        val denominator = minCellWidth.value + horizontalSpacing.value
        return floor((contentWidth + horizontalSpacing.value) / denominator).toInt().coerceAtLeast(1)
    }

    fun visibleRowsFor(availableHeight: Dp): Int {
        val contentHeight = (availableHeight.finiteDpValue() - (contentPaddingVertical.value * 2f)).coerceAtLeast(0f)
        val denominator = cardMinHeight.value + verticalSpacing.value
        return floor((contentHeight + verticalSpacing.value) / denominator).toInt().coerceAtLeast(0)
    }

    fun heightForRows(rowCount: Int): Dp {
        val safeRows = rowCount.coerceAtLeast(0)
        if (safeRows == 0) return (contentPaddingVertical.value * 2f).dp
        return (
            contentPaddingVertical.value * 2f +
                cardMinHeight.value * safeRows +
                verticalSpacing.value * (safeRows - 1)
            ).dp
    }
}

private fun Dp.finiteDpValue(): Float = value.takeIf { it.isFinite() && it > 0f } ?: 0f

/**
 * Shared Android design tokens for the Ferrex Signal / private-cinema identity.
 *
 * The palette intentionally avoids Material You dynamic color by default. Phone and TV share the
 * same dark slate base, signal-cyan primary, private-violet secondary, and calm status colors so
 * recovery, cache, stale/offline, and error states do not drift between device classes.
 */
object FerrexDesignTokens {
    /** Approved dark slate / cyan / violet palette for active Android chrome and Compose surfaces. */
    object Palette {
        val SlateBlack = Color(0xFF020617)
        val SlateCanvas get() = FerrexDesignPreviewTokens.color("color.background", Color(0xFF050A12))
        val SlatePanel get() = FerrexDesignPreviewTokens.color("color.surface", Color(0xFF0B1220))
        val SlateSurface = Color(0xFF111827)
        val SlateElevated = Color(0xFF172033)
        val SlateLine = Color(0xFF334155)
        val TextPrimary get() = FerrexDesignPreviewTokens.color("color.text.primary", Color(0xFFF8FAFC))
        val TextSecondary get() = FerrexDesignPreviewTokens.color("color.text.secondary", Color(0xFFCBD5E1))
        val TextMuted = Color(0xFF94A3B8)

        val SignalCyan get() = FerrexDesignPreviewTokens.color("color.accent", Color(0xFF85C6C8))
        val SignalCyanDim = Color(0xFF164E63)
        val SignalBlue = Color(0xFF38BDF8)
        val PrivateViolet = Color(0xFFA78BFA)
        val PrivateVioletDim = Color(0xFF312E81)

        val Success = Color(0xFF34D399)
        val Warning = Color(0xFFFBBF24)
        val Error = Color(0xFFFB7185)
        val ErrorDim = Color(0xFF7F1D1D)
        val Cache get() = PrivateViolet
        val Offline get() = TextMuted

        val PosterScrim = Color(0xCC020617)
        val PosterFallback = Color(0xFF1E293B)
        val FocusWash = Color(0x3338BDF8)
        val VioletWash = Color(0x2EA78BFA)
    }

    /** Spacing scale used by primary phone surfaces and TV focus components. */
    object Space {
        val None = 0.dp
        val Xxs = 4.dp
        val Xs = 6.dp
        val Sm get() = FerrexDesignPreviewTokens.dimension("space.sm", 8f).dp
        val Md get() = FerrexDesignPreviewTokens.dimension("space.md", 12f).dp
        val Lg get() = FerrexDesignPreviewTokens.dimension("space.lg", 16f).dp
        val Xl = 20.dp
        val Xxl = 24.dp
        val Xxxl = 28.dp
        val ScreenPhoneHorizontal = 24.dp
        val ScreenPhoneVertical = 32.dp
        val ScreenTvHorizontal = 56.dp
        val ScreenTvVertical = 40.dp
    }

    /** Radii document which chrome may stay rounded and which decorative containers must be flat. */
    object ShapeRadii {
        val DecorativeContainer get() = FerrexDesignPreviewTokens.dimension("radius.card", 0f).dp
        val Button get() = FerrexDesignPreviewTokens.dimension("radius.control", 14f).dp
        val FocusSurface = 16.dp
        val DialogPicker = 22.dp
        val Pill = 999.dp
    }

    /** Shape tokens for action buttons, layout-only containers, dialogs/pickers, and focus rings. */
    object Shapes {
        val Button get() = RoundedCornerShape(ShapeRadii.Button)
        val Card get() = RoundedCornerShape(ShapeRadii.DecorativeContainer)
        val PosterCard get() = RoundedCornerShape(ShapeRadii.DecorativeContainer)
        val PosterImage get() = RoundedCornerShape(ShapeRadii.DecorativeContainer)
        val RecoveryCard get() = RoundedCornerShape(ShapeRadii.DecorativeContainer)
        val FocusSurface get() = RoundedCornerShape(ShapeRadii.FocusSurface)
        val DialogPicker get() = RoundedCornerShape(ShapeRadii.DialogPicker)
        val Pill get() = RoundedCornerShape(ShapeRadii.Pill)
    }

    /** Motion durations in milliseconds; keep short enough for D-pad repeat and recovery flows. */
    object Motion {
        val FocusMillis get() = FerrexDesignPreviewTokens.duration("motion.focus", 120)
        val SurfaceMillis get() = FerrexDesignPreviewTokens.duration("motion.surface", 160)
        const val PosterRevealMillis = 180
    }

    /** Poster and card treatment tokens shared by phone and TV media rows/grids. */
    object Poster {
        const val AspectRatio = 2f / 3f
        val PhoneCompactWidth = 150.dp
        val PhoneWidth get() = FerrexDesignPreviewTokens.dimension("poster.width", 180f).dp
        val PhoneGridMin = 148.dp
        val TvWidth get() = FerrexDesignPreviewTokens.dimension("poster.width", 190f).dp
        val TvGridMin = 190.dp
        val TvCardMinHeight = 338.dp
    }

    /** Dense full-library grid primitives used only by Android library grid routes. */
    object DenseLibraryGrid {
        val phone get() = DenseLibraryGridSpec(
            minCellWidth = 96.dp,
            horizontalSpacing = 6.dp,
            verticalSpacing = Space.Sm,
            contentPaddingHorizontal = Space.None,
            contentPaddingVertical = Space.Xs,
            cardMinHeight = 48.dp,
            minInteractiveSize = 48.dp,
        )
        val tv get() = DenseLibraryGridSpec(
            minCellWidth = 128.dp,
            horizontalSpacing = Space.Md,
            verticalSpacing = Space.Lg,
            contentPaddingHorizontal = Space.None,
            contentPaddingVertical = Space.Sm,
            cardMinHeight = 252.dp,
            minInteractiveSize = Focus.TvButtonMinHeight,
        )
        val phoneCompactMaxHeight = 620.dp
        val phoneExpandedMaxHeight = 760.dp
        val tvControlPanelMaxWidth = 560.dp
        val tvTopControlGridGap = Space.Lg
        val tvCardHorizontalPadding = Space.Sm
        val tvCardVerticalPadding = Space.Sm
        val tvCopyGap = Space.Xxs
    }

    /** 10-foot layout and player-chrome dimensions that preserve TV ergonomics. */
    object Tv {
        val HomeMaxWidth = 1560.dp
        val DetailMaxWidth = 1320.dp
        val DiagnosticsMaxWidth = 1180.dp
        val FormActionMaxWidth = 920.dp
        val ActionPanelMaxWidth = 420.dp
        val RecoveryActionMaxWidth = 560.dp
        val DiagnosticsActionMaxWidth = 620.dp
        val PlayerPanelMaxWidth = 720.dp
        val PlayerPickerMaxWidth = 780.dp
        val PlayerActionMaxWidth = 520.dp
        val PlayerProgressWidth = 560.dp
        val PlayerSafeButtonWidth = 112.dp
        val SearchThumbnailWidth = 84.dp
        val DetailArtworkMinHeight = 220.dp
        val DetailArtworkMaxHeight = 340.dp
        val TrackListMaxHeight = 380.dp
        val ActionMinWidth = 180.dp
        val ActionMaxWidth = 360.dp
        val SearchResultMinHeight = 132.dp
        val FullScreenVerticalPadding = 36.dp
        val DetailVerticalPadding = 46.dp
        val PlayerChromeTopPadding = 32.dp
        val PlayerChromeBottomPadding = 48.dp
        val PlayerChromeHorizontalPadding = 48.dp
    }

    /** Status and recovery semantics used by shared action/status components. */
    object StatusAlpha {
        const val PrimaryContainer = 0.20f
        const val SecondaryContainer = 0.72f
        const val DisabledContainer = 0.05f
        const val DisabledContent = 0.42f
    }

    /** Focus styling adapters for Android TV D-pad surfaces. */
    object Focus {
        const val TvFocusedScale = 1.045f
        const val TvRestingScale = 1f
        val TvFocusedBorder = 3.dp
        val TvRestingBorder = 1.dp
        val TvRestingFocusBorder = 0.dp
        val TvFocusedElevation = 6.dp
        val TvButtonMinHeight = 58.dp

        fun tvTreatment(role: TvFocusTreatmentRole): TvFocusTreatmentTokens = when (role) {
            TvFocusTreatmentRole.Action -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = TvFocusedScale,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = TvFocusedBorder,
                focusedElevation = TvFocusedElevation,
                mediaGroundingClearance = Space.None,
            )
            TvFocusTreatmentRole.MediaArt -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = 1.025f,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = 2.dp,
                focusedElevation = 4.dp,
                mediaGroundingClearance = Space.Sm,
            )
            TvFocusTreatmentRole.Recovery -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = 1.04f,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = TvFocusedBorder,
                focusedElevation = TvFocusedElevation,
                mediaGroundingClearance = Space.None,
            )
            TvFocusTreatmentRole.Destructive -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = 1.035f,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = TvFocusedBorder,
                focusedElevation = TvFocusedElevation,
                mediaGroundingClearance = Space.None,
            )
            TvFocusTreatmentRole.Helper -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = 1.02f,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = 2.dp,
                focusedElevation = 2.dp,
                mediaGroundingClearance = Space.None,
            )
        }
    }

    fun privateCinemaGradient(): Brush = Brush.horizontalGradient(
        listOf(
            Palette.PrivateVioletDim,
            Palette.SlateCanvas,
            Palette.SlateBlack,
        ),
    )
}
