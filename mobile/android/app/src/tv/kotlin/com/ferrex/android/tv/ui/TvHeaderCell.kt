package com.ferrex.android.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.zIndex
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.TvControlPresentation
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme

internal val TvHeaderHeight = 48.dp
/** Browse's top bar: about two thirds of the former 52dp, still taller than a control's text line and focus ring. */
internal val TvBrowseControlsHeight = 34.dp

/** The rule spans the flexible non-clickable region as well as the cells. */
internal fun Modifier.tvHeaderRow(contextual: Boolean = false): Modifier =
    background(headerGround(contextual)).drawWithContent {
        drawContent()
        // Resolve alpha against the row, never against each selected/focused cell.
        val background = headerGround(contextual)
        val thickness = 1.dp.roundToPx().toFloat().coerceAtLeast(1f)
        drawRect(ModernBrowseTheme.Muted.copy(alpha = .24f).compositeOver(background),
            Offset(0f, size.height - thickness), Size(size.width, thickness))
    }

private fun headerGround(contextual: Boolean) = if (contextual) ModernBrowseTheme.HeaderContext else ModernBrowseTheme.HeaderCell

/** An entire rectangular header cell is the hit target; focus stays inside its dividers. */
@Composable
internal fun TvHeaderCell(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: String? = null,
    iconOnly: Boolean = false,
    selected: Boolean = false,
    selectionUnderline: Boolean = true,
    enabled: Boolean = true,
    focusRequester: FocusRequester? = null,
    onFocused: () -> Unit = {},
    testTag: String? = null,
    library: Boolean = false,
    layoutChoice: Boolean = false,
    trailingDivider: Boolean = true,
) {
    var focused by remember { mutableStateOf(false) }
    val allowed = enabled && LocalTvFocusAllowed.current
    val tint = if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .4f)
        else if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text
    BoxWithConstraints(modifier.zIndex(if (focused) 1f else 0f)) {
        TvFocusableSurface(
            onClick, if (library) "Choose library: $label" else label,
            Modifier.fillMaxSize().semantics { this.selected = selected }.drawWithContent {
                drawContent()
                val divider = ModernBrowseTheme.Muted.copy(alpha = .24f)
                if (trailingDivider) drawLine(divider, Offset(size.width - .5.dp.toPx(), 0f), Offset(size.width - .5.dp.toPx(), size.height), 1.dp.toPx())
                if (selected && selectionUnderline) drawLine(ModernBrowseTheme.Teal, Offset(0f, size.height - 1.5.dp.toPx()), Offset(size.width, size.height - 1.5.dp.toPx()), 3.dp.toPx())
                if (focused) {
                    val inset = 3.dp.toPx()
                    drawRect(ModernBrowseTheme.Teal, Offset(inset, inset), Size(size.width - inset * 2, size.height - inset * 2), style = Stroke(2.dp.toPx()))
                }
            },
            enabled = allowed,
            semanticRole = if (layoutChoice) Role.RadioButton else Role.Button,
            focusRequester = focusRequester,
            onFocused = onFocused,
            onFocusStateChanged = { focused = it },
            // Header cells own selected fill, semantics and the contextual underline.
            selected = false,
            presentation = TvControlPresentation.Compact.copy(minHeight = 0.dp, contentPadding = PaddingValues(horizontal = if (iconOnly) 0.dp else 14.dp)),
            containerShape = RectangleShape,
            containerColor = if (layoutChoice && selected) ModernBrowseTheme.HeaderChosen else if (focused || selected) ModernBrowseTheme.Teal.copy(alpha = .12f) else Color.Transparent,
            contentColor = tint,
            showFocusDecoration = false,
            testTag = testTag,
        ) {
            if (icon != null) BrowseIcon(icon, size = 20.dp, tint = tint)
            if (!iconOnly) {
                if (icon != null) Spacer(Modifier.width(8.dp))
                Text(label, style = tvCompactTextStyle(TvCompactTextRole.Control).let { if (library) it.copy(fontWeight = FontWeight.SemiBold) else it }, color = tint,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = if (library) Modifier.weight(1f, fill = false) else Modifier)
                if (layoutChoice) {
                    Spacer(Modifier.width(8.dp))
                    if (selected) BrowseIcon("check", size = 14.dp, tint = tint) else Spacer(Modifier.width(14.dp))
                }
                if (library) { Spacer(Modifier.width(8.dp)); BrowseIcon("down", size = 14.dp, tint = tint) }
            }
        }
        if (focused && iconOnly) {
            // Stay in the same composition/window as the remote focus owner.
            val hintAlignment = if (icon in setOf("menu", "home", "browse", "collections", "channels", "back", "close")) Alignment.TopStart else Alignment.TopEnd
            Text(label, Modifier.align(hintAlignment).offset(y = maxHeight + 6.dp)
                .wrapContentSize(align = hintAlignment, unbounded = true).widthIn(max = 240.dp).background(ModernBrowseTheme.Drawer)
                .padding(horizontal = 10.dp, vertical = 6.dp),
                style = tvCompactTextStyle(TvCompactTextRole.Control), color = ModernBrowseTheme.Text,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}
