package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.mediaart.MediaArtGrounding
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.core.mediaart.MediaArtTargetIdentity
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.PhoneMediaColors
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.tokens
import com.ferrex.android.ui.theme.FerrexDesignTokens

/**35dp heading plus the16dp lazy-row gap matches043's48dp heading/3dp art offset. */
@Composable
internal fun PhoneCatalogSectionHeading(title: String, metadata: String? = null) {
    Row(Modifier.fillMaxWidth().heightIn(min = 35.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, modifier = Modifier.weight(1f), style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold), color = PhoneMediaColors.Primary)
        metadata?.let { Text(it, modifier = Modifier.widthIn(max = 220.dp), style = MaterialTheme.typography.labelSmall, color = PhoneMediaColors.Secondary, maxLines = 1, overflow = TextOverflow.Ellipsis) }
    }
}

@Composable
internal fun PhoneSectionHeading(title: String, modifier: Modifier = Modifier) {
    Box(modifier.fillMaxWidth().heightIn(min = 48.dp), contentAlignment = Alignment.CenterStart) {
        Text(title, style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold), color = PhoneMediaColors.Primary)
    }
}

internal fun FerrexStatusTone.toActionRole(): FerrexActionRole = when (this) {
    FerrexStatusTone.Primary -> FerrexActionRole.Primary
    FerrexStatusTone.Retry -> FerrexActionRole.Retry
    FerrexStatusTone.Secondary -> FerrexActionRole.Secondary
    FerrexStatusTone.Cache -> FerrexActionRole.Cache
    FerrexStatusTone.StaleOffline -> FerrexActionRole.StaleOffline
    FerrexStatusTone.DestructiveReset -> FerrexActionRole.DestructiveReset
    FerrexStatusTone.Error -> FerrexActionRole.Error
}

internal fun mobilePosterArt(
    imageKey: ImageRequestKey?,
    fallbackPath: String?,
    fallbackLabel: String,
    surfaceKey: String,
    itemKey: String,
    semanticLabel: String,
    grounding: MediaArtGrounding = MediaArtGrounding.CardObject,
): MediaArtObject = MediaArtObject.forCategory(
    category = imageKey?.category ?: BrowseImageCategory.Poster,
    request = imageKey?.let { MediaArtRequest(it, fallbackPath) },
    fallbackLabel = fallbackLabel,
    targetIdentity = MediaArtTargetIdentity(
        surfaceKey = surfaceKey,
        itemKey = itemKey,
        semanticLabel = semanticLabel,
    ),
    grounding = grounding,
)

@Composable
internal fun StateCard(
    title: String,
    body: String,
    loading: Boolean = false,
    action: Pair<String, () -> Unit>? = null,
    tone: FerrexStatusTone = FerrexStatusTone.Secondary,
    actionRole: FerrexActionRole = FerrexActionRole.Retry,
    density: FerrexStageDensityFamily = FerrexStageDensityFamily.Standard,
    variant: FerrexStageSurfaceVariant = FerrexStageSurfaceVariant.StatusSlab,
) {
    FerrexStageSurface(
        variant = variant,
        density = density,
        tone = tone.toStageSurfaceTone(),
        modifier = Modifier.fillMaxWidth(),
        contentDescription = "$title. $body",
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
            ) {
                if (loading) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(FerrexDesignTokens.Space.Xxl),
                        strokeWidth = FerrexDesignTokens.Focus.TvRestingBorder,
                    )
                }
                TheaterPlateText(
                    text = title,
                    role = TheaterPlateTypographyRole.StatusTitle,
                    densityRole = density.toTheaterPlateDensityRole(),
                    color = MaterialTheme.colorScheme.primary,
                )
            }
            TheaterPlateText(
                text = body,
                role = TheaterPlateTypographyRole.StatusCopy,
                densityRole = density.toTheaterPlateDensityRole(),
                maxLines = 6,
            )
            action?.let { (label, callback) ->
                FerrexActionButton(
                    label = label,
                    role = actionRole,
                    onClick = callback,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

internal fun FerrexStageDensityFamily.toTheaterPlateDensityRole(): TheaterPlateDensityRole = when (this) {
    FerrexStageDensityFamily.Compact -> TheaterPlateDensityRole.PhonePortrait
    FerrexStageDensityFamily.Standard -> TheaterPlateDensityRole.PhoneLandscape
    FerrexStageDensityFamily.TenFoot -> TheaterPlateDensityRole.Tv1080p
}

internal fun FerrexStatusTone.toStageSurfaceTone(): FerrexStageSurfaceTone = when (this) {
    FerrexStatusTone.Primary,
    FerrexStatusTone.Retry -> FerrexStageSurfaceTone.Primary
    FerrexStatusTone.Secondary -> FerrexStageSurfaceTone.Neutral
    FerrexStatusTone.Cache -> FerrexStageSurfaceTone.Cache
    FerrexStatusTone.StaleOffline -> FerrexStageSurfaceTone.StaleOffline
    FerrexStatusTone.DestructiveReset,
    FerrexStatusTone.Error -> FerrexStageSurfaceTone.Error
}

internal fun TheaterPlateTypographyRole.defaultMaxLinesForHome(densityRole: TheaterPlateDensityRole): Int = when (this) {
    TheaterPlateTypographyRole.StatusCopy,
    TheaterPlateTypographyRole.RecoveryCopy -> if (densityRole == TheaterPlateDensityRole.PhonePortrait) 5 else 4
    TheaterPlateTypographyRole.HeroTitle -> if (densityRole == TheaterPlateDensityRole.PhonePortrait) 3 else 2
    else -> 2
}
