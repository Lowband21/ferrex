package com.ferrex.android.ui.search

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.components.*
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.tokens

@Composable
internal fun ResolvedSearchRow(entry: PhoneSearchRow, presentation: PhoneSearchPresentation, density: FerrexStageDensityFamily, actionLabel: String) {
    val row = entry.row as SearchResultRow.Resolved
    val artwork = rememberPhoneSearchRowArtwork(presentation.artwork, entry)
    val typographyDensity = density.toSearchTypographyDensity()
    val reviewed = presentation.state.mode == PhoneSearchMode.Discovery && presentation.state.review?.record?.current != null
    val discovery = presentation.state.mode == PhoneSearchMode.Discovery
    val candidateStatus = presentation.state.review?.consideredOpen == true
    val rationale = admittedRationale(entry, presentation)
    var detailsOpen by rememberSaveable(presentation.state.identityKey, presentation.state.generation,
        presentation.state.review?.visitId, presentation.state.review?.record?.current?.requestId, entry.key) { mutableStateOf(false) }
    val open = Modifier
        .clickable(role = Role.Button, onClickLabel = "$actionLabel ${row.title}") {
            presentation.actions.onOpenRow(entry.key)
        }.testTag(FerrexQaTags.Phone.searchResult(entry.key))
    PhoneSearchResultMaterial(artwork, Modifier.fillMaxWidth().then(if (reviewed) Modifier else open)) {
        Column {
        if (discovery) BoxWithConstraints(Modifier.fillMaxWidth()) {
            val fullWidthExplanation = maxWidth < 310.dp || LocalDensity.current.fontScale >= 1.3f
            val posterWidth = when {
                maxWidth < 360.dp -> 62.dp
                maxWidth >= 600.dp -> 96.dp
                else -> 76.dp
            }
            Column(Modifier.padding(FerrexDesignTokens.Space.Sm), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(Modifier.fillMaxWidth().then(if (reviewed) open else Modifier),
                    horizontalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
                    verticalAlignment = Alignment.Top,
                ) {
                    PhoneSearchResultArtwork(artwork, row.title, Modifier.width(posterWidth).aspectRatio(2f / 3f))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs)) {
                        TheaterPlateText(row.title, TheaterPlateTypographyRole.RailTitle,
                            densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        TheaterPlateText(row.builderSubtitle, TheaterPlateTypographyRole.RailSubtitle,
                            densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (!fullWidthExplanation) DiscoveryInterpretation(entry.interpretation, rationale, density, candidateStatus)
                    }
                    Text(if (actionLabel == "Add") "+" else "›", color = MaterialTheme.colorScheme.onSurfaceVariant,
                        style = MaterialTheme.typography.headlineSmall, modifier = Modifier.padding(horizontal = 4.dp))
                }
                if (fullWidthExplanation) DiscoveryInterpretation(entry.interpretation, rationale, density, candidateStatus)
            }
        } else {
        Row(Modifier.fillMaxWidth().padding(start = if (row.isEpisodeMatch) 24.dp else 0.dp)
            .padding(FerrexDesignTokens.Space.Sm),
            horizontalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PhoneSearchResultArtwork(artwork, row.title, Modifier.width(if (row.isEpisodeMatch) 86.dp else 64.dp)
                .aspectRatio(if (row.isEpisodeMatch) 16f / 9f else 2f / 3f))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs)) {
                TheaterPlateText(searchTitleHighlight(row, presentation.state.query, MaterialTheme.colorScheme.primary), TheaterPlateTypographyRole.RailTitle,
                    densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
                TheaterPlateText(row.subtitle, TheaterPlateTypographyRole.RailSubtitle,
                    densityRole = typographyDensity, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Text(if (actionLabel == "Add") "+" else "›", color = MaterialTheme.colorScheme.onSurfaceVariant,
                style = MaterialTheme.typography.headlineSmall, modifier = Modifier.padding(horizontal = 8.dp))
        }
        }
        rationale?.caveat?.takeIf { it.isNotBlank() }?.let {
            TheaterPlateText("Model caveat: $it", TheaterPlateTypographyRole.RailSubtitle,
                modifier = Modifier.padding(horizontal = FerrexDesignTokens.Space.Sm),
                densityRole = typographyDensity, maxLines = Int.MAX_VALUE)
        }
        if (reviewed) PhoneDiscoveryRowActions(entry, presentation)
        if (discovery) TextButton({ detailsOpen = true }, modifier = Modifier.padding(horizontal = 4.dp)
            .testTag("phone-discovery-explanation:${entry.key}")
            .semantics { contentDescription = if (candidateStatus) "Facts and candidate status for ${row.title}" else "Facts and model explanation for ${row.title}" }) {
            Text(if (candidateStatus) "About this title" else "Why this pick?")
        }
        }
    }
    if (detailsOpen) DiscoveryDisclosure(row.title, { detailsOpen = false }) {
        DiscoveryDetailText("Catalog facts", row.discoveryFacts.takeIf { it.isNotEmpty() }?.joinToString("\n")
            ?: "No catalog facts supplied.", density)
        DiscoveryDetailText(if (candidateStatus) "Candidate status" else "Model interpretation", rationale?.text ?: entry.interpretation
            ?: "No supported model explanation is available for this title.", density)
        DiscoveryDetailText("Explanation basis", rationale?.basis?.takeIf { it.isNotEmpty() }?.joinToString("\n") {
            when (it) {
                "model_knowledge" -> "Model knowledge"
                "catalog_evidence" -> "Catalog evidence"
                else -> it
            }
        } ?: "Separate source details are unavailable for this explanation.", density)
        rationale?.caveat?.takeIf { it.isNotBlank() }?.let { DiscoveryDetailText("Model caveat", it, density) }
    }
}

/** Never split an unsupported, stale or unstructured interpretation into apparent catalog facts. */
private fun admittedRationale(entry: PhoneSearchRow, presentation: PhoneSearchPresentation): DiscoverySelectionRationale? {
    val interpretation = entry.interpretation?.takeIf { it.isNotBlank() } ?: return null
    val row = entry.row as? SearchResultRow.Resolved ?: return null
    val outcome = presentation.state.outcome as? MediaSearchOutcome.Results ?: return null
    if (!outcome.discoveryCurrentExplanationSupported || outcome.interpretationFor(row) != interpretation) return null
    val proposal = presentation.state.review?.record?.current?.record?.proposal?.takeIf { it.supportsCurrentExplanation } ?: return null
    return proposal.choices.firstOrNull { it.mediaId == row.sourceId }?.selectionRationale
        ?.takeIf { it.displayText() == interpretation }
}

@Composable
private fun DiscoveryInterpretation(interpretation: String?, rationale: DiscoverySelectionRationale?, density: FerrexStageDensityFamily, candidateStatus: Boolean) {
    if (rationale != null) {
        TheaterPlateText("Model: ${rationale.text}", TheaterPlateTypographyRole.RailSubtitle,
            densityRole = density.toSearchTypographyDensity(), maxLines = 3, overflow = TextOverflow.Ellipsis)
        if ("model_knowledge" in rationale.basis) TheaterPlateText("Includes model knowledge", TheaterPlateTypographyRole.RailSubtitle,
            densityRole = density.toSearchTypographyDensity())
    } else interpretation?.let {
        // Legacy copy has no separately admitted caveat. Keep all of it visible.
        TheaterPlateText(if (candidateStatus || it.startsWith("Model interpretation:")) it else "Model interpretation: $it",
            TheaterPlateTypographyRole.RailSubtitle, densityRole = density.toSearchTypographyDensity(), maxLines = Int.MAX_VALUE)
    }
}

// Notice transport has no severity field. Fold only these exact diagnostic formats;
// unknown copy and warnings stay visible, including final-model failure and pick shortfall.
private val discoveryScanDiagnostic = Regex("""\d+ works scanned; \d+ passed hard filters; \d+ persisted candidates, \d+ classified and \d+ inspected by the final model\. Unresolved candidates remain available under Also considered""")
private val discoveryBacklogDiagnostic = Regex("""Partial coverage: \d+ eligible candidates await evaluation; \d+ identities await catalog membership\. This operation admits at most \d+ new candidates within the explicit evaluation allowance""")
private const val discoveryModelDiagnostic = "Recommendations and caveats are model-authored. Jev estimates are uncalibrated advice; stored alternatives remain available under Also considered"

internal fun String.isFoldableDiscoveryDiagnostic(): Boolean = discoveryScanDiagnostic.matches(this) ||
    discoveryBacklogDiagnostic.matches(this) || this == discoveryModelDiagnostic

@Composable
internal fun DiscoveryDisclosure(title: String, onDismiss: () -> Unit,
    content: @Composable ColumnScope.() -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(Modifier.heightIn(max = (LocalConfiguration.current.screenHeightDp * .55f).dp)
                .verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
        },
        confirmButton = { TextButton(onDismiss) { Text("Close") } },
    )
}

@Composable
internal fun DiscoveryDetailText(label: String, copy: String, density: FerrexStageDensityFamily) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        TheaterPlateText(label, TheaterPlateTypographyRole.RailTitle, densityRole = density.toSearchTypographyDensity())
        DiscoveryDetailCopy(copy, density)
    }
}

@Composable
internal fun DiscoveryDetailCopy(copy: String, density: FerrexStageDensityFamily) {
    TheaterPlateText(copy, TheaterPlateTypographyRole.RailSubtitle, densityRole = density.toSearchTypographyDensity(), maxLines = Int.MAX_VALUE)
}
