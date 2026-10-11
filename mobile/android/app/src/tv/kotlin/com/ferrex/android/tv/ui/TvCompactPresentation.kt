package com.ferrex.android.tv.ui

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.RowScope
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.tv.ui.foundation.TvControlPresentation
import com.ferrex.android.ui.components.statusTone
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Approved 043/044 composition at the existing 960 × 540dp TV viewport; never a density override. */
internal object TvCompactGeometry {
    val horizontalMargin = 36.dp
    val verticalMargin = 24.dp
    val contentPadding = PaddingValues(horizontal = horizontalMargin, vertical = verticalMargin)
    val controlHeight = 32.dp
    val gridGap = 12.dp
    val focusGutter = 3.dp
    const val posterColumns = 10
    const val inspectionColumns = 3
    const val directoryPreviewColumns = 2
    val directoryWidth = 260.dp
    val directoryGap = 28.dp
    val wideBackdropHeight = 112.dp
    val continueWidth = 200.dp
}

internal enum class TvCompactTextRole(val size: Int, val lineHeight: Int, val weight: FontWeight) {
    Heading(18, 24, FontWeight.SemiBold),
    Section(16, 22, FontWeight.SemiBold),
    CardTitle(12, 16, FontWeight.SemiBold),
    WideTitle(14, 18, FontWeight.SemiBold),
    Body(11, 16, FontWeight.Normal),
    Metadata(10, 15, FontWeight.Normal),
    Control(12, 16, FontWeight.Medium),
}

@Composable
internal fun TvCompactText(
    text: String,
    role: TvCompactTextRole = TvCompactTextRole.Body,
    modifier: Modifier = Modifier,
    maxLines: Int = Int.MAX_VALUE,
    color: Color? = null,
) {
    Text(
        text = text,
        modifier = modifier,
        style = MaterialTheme.typography.bodySmall.copy(
            fontSize = role.size.sp,
            lineHeight = role.lineHeight.sp,
            fontWeight = role.weight,
        ),
        color = color ?: if (role == TvCompactTextRole.Metadata || role == TvCompactTextRole.Body) {
            ModernBrowseTheme.Muted
        } else ModernBrowseTheme.Text,
        maxLines = maxLines,
        overflow = TextOverflow.Ellipsis,
    )
}

/** Keeps the shared activation, accessibility and focus service; only this leaf's geometry differs. */
@Composable
internal fun TvCompactButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    role: TvActionRole = TvActionRole.Cache,
    focusRequester: FocusRequester? = null,
    contentDescription: String = label,
    testTag: String? = null,
    onFocused: () -> Unit = {},
    selected: Boolean = false,
    containerColor: Color? = null,
    contentColor: Color? = null,
    content: @Composable RowScope.() -> Unit = { TvCompactText(label, TvCompactTextRole.Control, maxLines = 1, color = LocalContentColor.current) },
) {
    TvFocusableSurface(
        onClick = onClick,
        semanticLabel = contentDescription,
        modifier = modifier,
        enabled = enabled,
        style = role.toFocusableStyle(),
        tone = role.sharedActionRole.statusTone(),
        focusRequester = focusRequester,
        minHeight = TvCompactGeometry.controlHeight,
        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 6.dp),
        testTag = testTag,
        onFocused = onFocused,
        presentation = TvControlPresentation.Compact,
        selected = selected,
        containerColor = containerColor,
        contentColor = contentColor,
        content = content,
    )
}
