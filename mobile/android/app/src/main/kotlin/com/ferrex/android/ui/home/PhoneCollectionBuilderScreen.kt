package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.search.PhoneCollectionBuilderPanel
import com.ferrex.android.ui.search.PhoneSearchPresentation
import com.ferrex.android.ui.search.phoneDiscoveryNeedsCompactRefinement
import com.ferrex.android.ui.search.phoneSearchNeedsCompactEditing
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily

@Composable
internal fun PhoneBuilderEntry(builder: PhoneSearchPresentation, open: () -> Unit) {
    Surface(
        onClick = open, shape = RoundedCornerShape(16.dp), color = MaterialTheme.colorScheme.surfaceContainer,
        modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp).testTag("open-collection-builder"),
    ) {
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primary.copy(alpha = .12f)) {
                BrowseIcon("collections", Modifier.padding(12.dp), tint = MaterialTheme.colorScheme.primary)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(builder.builderLabel, style = MaterialTheme.typography.titleMedium)
                Text(builder.builderSummary, maxLines = 3, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Text("›", style = MaterialTheme.typography.headlineMedium, color = MaterialTheme.colorScheme.primary)
        }
    }
}

@Composable
internal fun PhoneCollectionBuilderScreen(padding: PaddingValues, builder: PhoneSearchPresentation,
    online: Boolean, leave: () -> Unit) {
    BoxWithConstraints(Modifier.fillMaxSize().padding(padding)) {
        val density = FerrexStageDensityFamily.forViewport(TheaterPlateViewport.fromLogicalSize(maxWidth.value, maxHeight.value))
        val review = builder.state.review
        val compact = phoneSearchNeedsCompactEditing(maxWidth, maxHeight) ||
            (review?.record?.draft != null && phoneDiscoveryNeedsCompactRefinement(maxWidth, maxHeight))
        Column(Modifier.widthIn(max = 760.dp).fillMaxSize().align(Alignment.TopCenter)) {
            if (!compact) Row(Modifier.fillMaxWidth().padding(end = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(leave, Modifier.semantics { contentDescription = "Back to collections" }) { BrowseIcon("back") }
                Text("Collection builder", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                if (review?.record?.current != null && builder.state.query.isNotBlank() && !review.pending &&
                    !review.consideredOpen && review.record.draft == null) {
                    TextButton(builder.actions.onClear, enabled = !review.busy && !builder.proposalSave.busy) { Text("New idea") }
                }
            }
            PhoneCollectionBuilderPanel(builder, Modifier.weight(1f), online, density, compact)
        }
    }
}
