package com.ferrex.android.ui.theme

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.generated.FerrexTokens as Tokens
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
    /** Approved dark slate / cyan / violet palette for active Android chrome and Compose surfaces, in the colors of the [Look]. */
    object Palette {
        val SlateBlack get() = Look.colors[ColorToken.SlateBlack]
        val SlateCanvas get() = FerrexDesignPreviewTokens.color(Tokens.Keys.ColorBackground, Look.colors[ColorToken.Background])
        val SlatePanel get() = FerrexDesignPreviewTokens.color(Tokens.Keys.ColorSurface, Look.colors[ColorToken.Surface])
        val SlateSurface get() = Look.colors[ColorToken.SlateSurface]
        val SlateElevated get() = Look.colors[ColorToken.SlateElevated]
        val SlateLine get() = Look.colors[ColorToken.SlateLine]
        val TextPrimary get() = FerrexDesignPreviewTokens.color(Tokens.Keys.ColorTextPrimary, Look.colors[ColorToken.TextPrimary])
        val TextSecondary get() = FerrexDesignPreviewTokens.color(Tokens.Keys.ColorTextSecondary, Look.colors[ColorToken.TextSecondary])
        val TextMuted get() = Look.colors[ColorToken.TextMuted]

        val SignalCyan get() = FerrexDesignPreviewTokens.color(Tokens.Keys.ColorAccent, Look.colors[ColorToken.Accent])
        val SignalCyanDim get() = Look.colors[ColorToken.SignalCyanDim]
        val SignalBlue get() = Look.colors[ColorToken.SignalBlue]
        val PrivateViolet get() = Look.colors[ColorToken.PrivateViolet]
        val PrivateVioletDim get() = Look.colors[ColorToken.PrivateVioletDim]

        val Success get() = Look.colors[ColorToken.StatusSuccess]
        val Warning get() = Look.colors[ColorToken.StatusWarning]
        val Error get() = Look.colors[ColorToken.StatusError]
        val ErrorDim get() = Look.colors[ColorToken.StatusErrorDim]
        val Cache get() = PrivateViolet
        val Offline get() = TextMuted

        val PosterScrim get() = Look.colors[ColorToken.PosterScrim]
        val PosterFallback get() = Look.colors[ColorToken.PosterFallback]
        val FocusWash get() = Look.colors[ColorToken.WashFocus]
        val VioletWash get() = Look.colors[ColorToken.WashViolet]
    }

    /** Spacing scale used by primary phone surfaces and TV focus components. */
    object Space {
        val None = Tokens.SpaceNone.dp
        val Xxs = Tokens.SpaceXxs.dp
        val Xs = Tokens.SpaceXs.dp
        val Sm get() = FerrexDesignPreviewTokens.dimension(Tokens.Keys.SpaceSm, Tokens.SpaceSm).dp
        val Md get() = FerrexDesignPreviewTokens.dimension(Tokens.Keys.SpaceMd, Tokens.SpaceMd).dp
        val Lg get() = FerrexDesignPreviewTokens.dimension(Tokens.Keys.SpaceLg, Tokens.SpaceLg).dp
        val Xl = Tokens.SpaceXl.dp
        val Xxl = Tokens.SpaceXxl.dp
        val Xxxl = Tokens.SpaceXxxl.dp
        val ScreenPhoneHorizontal = Tokens.SpaceScreenPhoneHorizontal.dp
        val ScreenPhoneVertical = Tokens.SpaceScreenPhoneVertical.dp
        val ScreenTvHorizontal = Tokens.SpaceScreenTvHorizontal.dp
        val ScreenTvVertical = Tokens.SpaceScreenTvVertical.dp
    }

    /** Radii document which chrome may stay rounded and which decorative containers must be flat. */
    object ShapeRadii {
        val DecorativeContainer get() = FerrexDesignPreviewTokens.dimension(Tokens.Keys.RadiusCard, Tokens.RadiusCard).dp
        val Button get() = FerrexDesignPreviewTokens.dimension(Tokens.Keys.RadiusControl, Tokens.RadiusControl).dp
        val FocusSurface = Tokens.RadiusFocusSurface.dp
        val DialogPicker = Tokens.RadiusDialogPicker.dp
        val Pill = Tokens.RadiusPill.dp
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
        val FocusMillis get() = FerrexDesignPreviewTokens.duration(Tokens.Keys.MotionFocus, Tokens.MotionFocus)
        val SurfaceMillis get() = FerrexDesignPreviewTokens.duration(Tokens.Keys.MotionSurface, Tokens.MotionSurface)
        const val PosterRevealMillis = Tokens.MotionPosterReveal
    }

    /** Poster and card treatment tokens shared by phone and TV media rows/grids. */
    object Poster {
        const val AspectRatio = Tokens.PosterAspectRatio
        val PhoneCompactWidth = Tokens.PosterPhoneCompactWidth.dp
        val PhoneWidth get() = FerrexDesignPreviewTokens.dimension(Tokens.Keys.PosterWidth, Tokens.AndroidMobile.PosterWidth).dp
        val PhoneGridMin = Tokens.PosterPhoneGridMin.dp
        val TvWidth get() = FerrexDesignPreviewTokens.dimension(Tokens.Keys.PosterWidth, Tokens.AndroidTv.PosterWidth).dp
        val TvGridMin = Tokens.PosterTvGridMin.dp
        val TvCardMinHeight = Tokens.PosterTvCardMinHeight.dp
    }

    /** Dense full-library grid primitives used only by Android library grid routes. */
    object DenseLibraryGrid {
        val phone get() = DenseLibraryGridSpec(
            minCellWidth = Tokens.GridDensePhoneMinCellWidth.dp,
            horizontalSpacing = Tokens.GridDensePhoneHorizontalSpacing.dp,
            verticalSpacing = Space.Sm,
            contentPaddingHorizontal = Space.None,
            contentPaddingVertical = Space.Xs,
            cardMinHeight = Tokens.GridDensePhoneCardMinHeight.dp,
            minInteractiveSize = Tokens.GridDensePhoneMinInteractiveSize.dp,
        )
        val tv get() = DenseLibraryGridSpec(
            minCellWidth = Tokens.GridDenseTvMinCellWidth.dp,
            horizontalSpacing = Space.Md,
            verticalSpacing = Space.Lg,
            contentPaddingHorizontal = Space.None,
            contentPaddingVertical = Space.Sm,
            cardMinHeight = Tokens.GridDenseTvCardMinHeight.dp,
            minInteractiveSize = Focus.TvButtonMinHeight,
        )
        val phoneCompactMaxHeight = Tokens.GridDensePhoneCompactMaxHeight.dp
        val phoneExpandedMaxHeight = Tokens.GridDensePhoneExpandedMaxHeight.dp
        val tvControlPanelMaxWidth = Tokens.GridDenseTvControlPanelMaxWidth.dp
        val tvTopControlGridGap = Space.Lg
        val tvCardHorizontalPadding = Space.Sm
        val tvCardVerticalPadding = Space.Sm
        val tvCopyGap = Space.Xxs
    }

    /** 10-foot layout and player-chrome dimensions that preserve TV ergonomics. */
    object Tv {
        val HomeMaxWidth = Tokens.TvHomeMaxWidth.dp
        val DetailMaxWidth = Tokens.TvDetailMaxWidth.dp
        val DiagnosticsMaxWidth = Tokens.TvDiagnosticsMaxWidth.dp
        val FormActionMaxWidth = Tokens.TvFormActionMaxWidth.dp
        val ActionPanelMaxWidth = Tokens.TvActionPanelMaxWidth.dp
        val RecoveryActionMaxWidth = Tokens.TvRecoveryActionMaxWidth.dp
        val DiagnosticsActionMaxWidth = Tokens.TvDiagnosticsActionMaxWidth.dp
        val PlayerPanelMaxWidth = Tokens.TvPlayerPanelMaxWidth.dp
        val PlayerPickerMaxWidth = Tokens.TvPlayerPickerMaxWidth.dp
        val PlayerActionMaxWidth = Tokens.TvPlayerActionMaxWidth.dp
        val PlayerProgressWidth = Tokens.TvPlayerProgressWidth.dp
        val PlayerSafeButtonWidth = Tokens.TvPlayerSafeButtonWidth.dp
        val SearchThumbnailWidth = Tokens.TvSearchThumbnailWidth.dp
        val DetailArtworkMinHeight = Tokens.TvDetailArtworkMinHeight.dp
        val DetailArtworkMaxHeight = Tokens.TvDetailArtworkMaxHeight.dp
        val TrackListMaxHeight = Tokens.TvTrackListMaxHeight.dp
        val ActionMinWidth = Tokens.TvActionMinWidth.dp
        val ActionMaxWidth = Tokens.TvActionMaxWidth.dp
        val SearchResultMinHeight = Tokens.TvSearchResultMinHeight.dp
        val FullScreenVerticalPadding = Tokens.TvFullScreenVerticalPadding.dp
        val DetailVerticalPadding = Tokens.TvDetailVerticalPadding.dp
        val PlayerChromeTopPadding = Tokens.TvPlayerChromeTopPadding.dp
        val PlayerChromeBottomPadding = Tokens.TvPlayerChromeBottomPadding.dp
        val PlayerChromeHorizontalPadding = Tokens.TvPlayerChromeHorizontalPadding.dp
    }

    /** Status and recovery semantics used by shared action/status components. */
    object StatusAlpha {
        const val PrimaryContainer = Tokens.AlphaStatusPrimaryContainer
        const val SecondaryContainer = Tokens.AlphaStatusSecondaryContainer
        const val DisabledContainer = Tokens.AlphaStatusDisabledContainer
        const val DisabledContent = Tokens.AlphaStatusDisabledContent
    }

    /** Focus styling adapters for Android TV D-pad surfaces. */
    object Focus {
        const val TvFocusedScale = Tokens.FocusTvFocusedScale
        const val TvRestingScale = Tokens.FocusTvRestingScale
        val TvFocusedBorder = Tokens.FocusTvFocusedBorder.dp
        val TvRestingBorder = Tokens.FocusTvRestingBorder.dp
        val TvRestingFocusBorder = Tokens.FocusTvRestingFocusBorder.dp
        val TvFocusedElevation = Tokens.FocusTvFocusedElevation.dp
        val TvButtonMinHeight = Tokens.FocusTvButtonMinHeight.dp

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
                focusedScale = Tokens.FocusTvMediaArtFocusedScale,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = Tokens.FocusTvMediaArtFocusedBorder.dp,
                focusedElevation = Tokens.FocusTvMediaArtFocusedElevation.dp,
                mediaGroundingClearance = Space.Sm,
            )
            TvFocusTreatmentRole.Recovery -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = Tokens.FocusTvRecoveryFocusedScale,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = TvFocusedBorder,
                focusedElevation = TvFocusedElevation,
                mediaGroundingClearance = Space.None,
            )
            TvFocusTreatmentRole.Destructive -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = Tokens.FocusTvDestructiveFocusedScale,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = TvFocusedBorder,
                focusedElevation = TvFocusedElevation,
                mediaGroundingClearance = Space.None,
            )
            TvFocusTreatmentRole.Helper -> TvFocusTreatmentTokens(
                role = role,
                restingScale = TvRestingScale,
                focusedScale = Tokens.FocusTvHelperFocusedScale,
                restingBorder = TvRestingFocusBorder,
                focusedBorder = Tokens.FocusTvHelperFocusedBorder.dp,
                focusedElevation = Tokens.FocusTvHelperFocusedElevation.dp,
                mediaGroundingClearance = Space.None,
            )
        }
    }


}
