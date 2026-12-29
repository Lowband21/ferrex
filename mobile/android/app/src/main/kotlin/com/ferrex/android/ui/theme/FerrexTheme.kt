package com.ferrex.android.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

private fun ferrexAndroidColors() = darkColorScheme(
    primary = ModernBrowseTheme.Teal,
    onPrimary = ModernBrowseTheme.Canvas,
    primaryContainer = ModernBrowseTheme.DetailsAction,
    onPrimaryContainer = ModernBrowseTheme.Text,
    secondary = ModernBrowseTheme.Muted,
    onSecondary = ModernBrowseTheme.Canvas,
    secondaryContainer = ModernBrowseTheme.DetailsAction,
    onSecondaryContainer = ModernBrowseTheme.Text,
    tertiary = ModernBrowseTheme.Teal,
    onTertiary = ModernBrowseTheme.Canvas,
    tertiaryContainer = ModernBrowseTheme.DetailsAction,
    onTertiaryContainer = ModernBrowseTheme.Text,
    background = FerrexDesignPreviewTokens.color("color.background", ModernBrowseTheme.Canvas),
    onBackground = FerrexDesignPreviewTokens.color("color.text.primary", ModernBrowseTheme.Text),
    surface = FerrexDesignPreviewTokens.color("color.surface", ModernBrowseTheme.Drawer),
    onSurface = FerrexDesignPreviewTokens.color("color.text.primary", ModernBrowseTheme.Text),
    surfaceVariant = ModernBrowseTheme.DetailsAction,
    onSurfaceVariant = FerrexDesignPreviewTokens.color("color.text.secondary", ModernBrowseTheme.Muted),
    inverseSurface = ModernBrowseTheme.Text,
    inverseOnSurface = ModernBrowseTheme.Canvas,
    inversePrimary = ModernBrowseTheme.DetailsAction,
    // Material 3 dialogs, menus and sheets use these roles rather than surface.
    // Define the full elevation range so they share the approved teal canvas.
    surfaceDim = ModernBrowseTheme.Canvas,
    surfaceBright = ModernBrowseTheme.DetailsAction,
    surfaceContainerLowest = ModernBrowseTheme.Canvas,
    surfaceContainerLow = ModernBrowseTheme.Drawer,
    surfaceContainer = ModernBrowseTheme.Drawer,
    surfaceContainerHigh = ModernBrowseTheme.DetailsAction,
    surfaceContainerHighest = ModernBrowseTheme.DetailsAction,
    surfaceTint = ModernBrowseTheme.Teal,
    error = FerrexDesignTokens.Palette.Error,
    onError = FerrexDesignTokens.Palette.SlateBlack,
    errorContainer = FerrexDesignTokens.Palette.ErrorDim,
    onErrorContainer = FerrexDesignTokens.Palette.TextPrimary,
    outline = ModernBrowseTheme.Muted.copy(alpha = .5f),
    outlineVariant = ModernBrowseTheme.DetailsAction,
    scrim = ModernBrowseTheme.Canvas.copy(alpha = .8f),
)

private val FerrexTypography = Typography(
    displayLarge = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Bold,
        fontSize = 48.sp,
        lineHeight = 56.sp,
        letterSpacing = (-0.8).sp,
    ),
    displayMedium = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Bold,
        fontSize = 42.sp,
        lineHeight = 50.sp,
        letterSpacing = (-0.5).sp,
    ),
    displaySmall = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Bold,
        fontSize = 34.sp,
        lineHeight = 42.sp,
        letterSpacing = (-0.25).sp,
    ),
    headlineLarge = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Bold,
        fontSize = 30.sp,
        lineHeight = 38.sp,
    ),
    headlineMedium = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 26.sp,
        lineHeight = 34.sp,
    ),
    headlineSmall = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 22.sp,
        lineHeight = 30.sp,
    ),
    titleLarge = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 20.sp,
        lineHeight = 28.sp,
    ),
    titleMedium = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 16.sp,
        lineHeight = 24.sp,
    ),
    titleSmall = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 14.sp,
        lineHeight = 20.sp,
    ),
    bodyLarge = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Normal,
        fontSize = 16.sp,
        lineHeight = 24.sp,
    ),
    bodyMedium = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Normal,
        fontSize = 14.sp,
        lineHeight = 21.sp,
    ),
    bodySmall = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Normal,
        fontSize = 12.sp,
        lineHeight = 18.sp,
    ),
    labelLarge = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 14.sp,
        lineHeight = 20.sp,
    ),
    labelMedium = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 12.sp,
        lineHeight = 16.sp,
    ),
    labelSmall = TextStyle(
        fontFamily = ModernBrowseTheme.FontFamily,
        fontWeight = FontWeight.Medium,
        fontSize = 11.sp,
        lineHeight = 14.sp,
    ),
)

private val FerrexTvTypography = FerrexTypography.copy(
    displaySmall = FerrexTypography.displaySmall.copy(fontSize = 42.sp, lineHeight = 50.sp),
    headlineSmall = FerrexTypography.headlineSmall.copy(fontSize = 26.sp, lineHeight = 34.sp),
    titleLarge = FerrexTypography.titleLarge.copy(fontSize = 24.sp, lineHeight = 32.sp),
    titleMedium = FerrexTypography.titleMedium.copy(fontSize = 20.sp, lineHeight = 28.sp),
    bodyLarge = FerrexTypography.bodyLarge.copy(fontSize = 18.sp, lineHeight = 26.sp),
)

private fun ferrexShapes() = Shapes(
    extraSmall = FerrexDesignTokens.Shapes.Button,
    small = FerrexDesignTokens.Shapes.Button,
    medium = FerrexDesignTokens.Shapes.PosterCard,
    large = FerrexDesignTokens.Shapes.Card,
    extraLarge = FerrexDesignTokens.Shapes.DialogPicker,
)

@Composable
fun FerrexTheme(
    tv: Boolean = false,
    content: @Composable () -> Unit,
) {
    val baseTypography = if (tv) FerrexTvTypography else FerrexTypography
    val bodySize = FerrexDesignPreviewTokens.dimension("font.size.body", baseTypography.bodyLarge.fontSize.value)
    val titleSize = FerrexDesignPreviewTokens.dimension("font.size.title", baseTypography.titleLarge.fontSize.value)
    MaterialTheme(
        colorScheme = ferrexAndroidColors(),
        typography = baseTypography.copy(
            bodyLarge = baseTypography.bodyLarge.copy(
                fontSize = bodySize.sp,
                lineHeight = (baseTypography.bodyLarge.lineHeight.value * bodySize / baseTypography.bodyLarge.fontSize.value).sp,
            ),
            titleLarge = baseTypography.titleLarge.copy(
                fontSize = titleSize.sp,
                lineHeight = (baseTypography.titleLarge.lineHeight.value * titleSize / baseTypography.titleLarge.fontSize.value).sp,
            ),
        ),
        shapes = ferrexShapes(),
        content = { com.ferrex.android.ui.components.FerrexFeedbackHost(tv, content) },
    )
}
