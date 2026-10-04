package com.ferrex.android.ui.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole

/** Explicit phone-only presentation. No membership/playback authority is stored here. */
class PhoneDetailComposition(
    val callerLabel: String?,
    val genres: List<String>,
    val onBack: () -> Unit,
    val onSave: (() -> Unit)?,
    val saveEnabled: Boolean,
    val recovery: List<PhoneDetailRecovery>,
    val technicalDetails: @Composable () -> Unit,
)
class PhoneDetailRecovery(val label: String, val actionLabel: String? = null, val enabled: Boolean = true, val onAction: (() -> Unit)? = null)

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneCompactDetail(
    page: DetailPageModel,
    composition: PhoneDetailComposition,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    serverUrl: String,
    callbacks: DetailPrimitiveCallbacks,
    modifier: Modifier = Modifier,
) {
    val mode = DetailSurfaceInteractionMode.PhoneTouch
    val presentation = remember(page) { DetailPrimitivePresenter.stage(page, mode) }
    val playback = page.actions.firstOrNull { it.kind == DetailPageActionKind.Resume }
        ?: page.actions.firstOrNull { it.kind == DetailPageActionKind.Play }
    val secondary = page.actions.filter { it.kind !in setOf(DetailPageActionKind.Play, DetailPageActionKind.Resume, DetailPageActionKind.RetryWatch, DetailPageActionKind.Back) }
    var expanded by rememberSaveable(page.stableKey) { mutableStateOf(false) }
    LazyColumn(
        modifier = modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing).testTag("phone-compact-detail"),
        contentPadding = PaddingValues(bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item(key = "caller") {
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp).heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                TextButton(onClick = composition.onBack, modifier = Modifier.heightIn(min = 48.dp).testTag("phone-detail-back")) { Text("Back") }
                composition.callerLabel?.let { Text(it, modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium) }
            }
        }
        item(key = "identity") {
            Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = .28f)).padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
                    val art = page.hero.foreground ?: page.hero.background
                    val media = if (page.hero.foreground != null) presentation.heroMedia.getOrNull(1) ?: presentation.heroMedia.first() else presentation.heroMedia.first()
                    FerrexDetailMediaObject(
                        art = art, presentation = media.copy(sizing = DetailMediaSizing(112.dp, 168.dp, 168.dp, 2f / 3f), badges = emptyList(), contentDescription = "${page.title} poster", fallbackLabel = "No poster"),
                        imageResolutions = imageResolutions, imageLoader = imageLoader, serverUrl = serverUrl,
                        modifier = Modifier.width(112.dp),
                    )
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(page.title, style = MaterialTheme.typography.headlineSmall.copy(fontSize = 24.sp), modifier = Modifier.testTag("phone-detail-title"))
                        val metadata = page.metadata.filter { it.kind != DetailMetadataKind.Recovery && it.kind != DetailMetadataKind.WatchState }.map { it.label }.distinct()
                        if (metadata.isNotEmpty()) Text(metadata.joinToString(" · "), style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp), modifier = Modifier.testTag("phone-detail-metadata"))
                        if (composition.genres.isNotEmpty()) Text(composition.genres.joinToString(" · "), style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp), modifier = Modifier.testTag("phone-detail-genres"))
                    }
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    playback?.let { action ->
                        FerrexActionButton(label = action.label, role = FerrexActionRole.Primary, enabled = action.enabled && action.playbackContract != null,
                            onClick = { callbacks.onAction(action) }, testTag = "phone-detail-playback", modifier = Modifier.heightIn(min = 48.dp).widthIn(min = 112.dp))
                    }
                    composition.onSave?.let { save ->
                        FerrexActionButton(label = "Save", role = if (playback?.enabled == true && playback.playbackContract != null) FerrexActionRole.Secondary else FerrexActionRole.Primary, enabled = composition.saveEnabled,
                            onClick = save, testTag = "detail-save", modifier = Modifier.heightIn(min = 48.dp).widthIn(min = 112.dp))
                    }
                }
                if (playback != null && playback.playbackContract == null) Text("Playback unavailable", style = MaterialTheme.typography.bodySmall)
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = .45f))
        }
        page.overview?.takeIf { it.isNotBlank() }?.let { synopsis ->
            item(key = "synopsis") { Text(synopsis, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.padding(horizontal = 16.dp).testTag("phone-detail-synopsis")) }
        }
        // Seasons, episodes and other media rails are user content, not diagnostics.
        page.rails.filter { it.items.isNotEmpty() }.forEach { rail ->
            item(key = "content-${rail.stableKey}") {
                FerrexDetailRail(rail, presentation.rails.first { it.stableKey == rail.stableKey }, imageResolutions, imageLoader, serverUrl, mode, callbacks,
                    modifier = Modifier.padding(horizontal = 16.dp), concise = true)
            }
        }
        item(key = "recovery") {
            Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                composition.recovery.forEach { notice -> CompactRecovery(notice) }
                page.actions.firstOrNull { it.kind == DetailPageActionKind.RetryWatch }?.let { action ->
                    CompactRecovery(PhoneDetailRecovery("Progress unavailable", "Retry", action.enabled) { callbacks.onAction(action) })
                }
                page.recovery.freshness?.takeIf { it.kind != DetailFreshnessKind.Fresh }?.let { freshness ->
                    val retry = page.recovery.actions.firstOrNull { it.kind == DetailPageActionKind.RetryCache }
                    CompactRecovery(PhoneDetailRecovery(when (freshness.kind) {
                        DetailFreshnessKind.Syncing -> "Updating details…"
                        DetailFreshnessKind.Empty -> "Details unavailable"
                        DetailFreshnessKind.StaleOffline -> "Offline details"
                        else -> "Couldn't update details"
                    }, retry?.let { "Retry" }, retry?.enabled ?: false, retry?.let { { callbacks.onAction(it) } }))
                }
                if (secondary.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    secondary.forEach { action ->
                        val item = DetailPrimitivePresenter.action(page.stableKey, action, mode)
                        FerrexActionButton(label = action.label, role = if (action.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched)) FerrexActionRole.Secondary else item.role, enabled = action.enabled, onClick = { callbacks.onAction(action) }, testTag = item.testTag, modifier = Modifier.heightIn(min = 48.dp))
                    }
                }
                TextButton(onClick = { expanded = !expanded }, modifier = Modifier.heightIn(min = 48.dp).testTag("phone-detail-details")) { Text(if (expanded) "Hide details" else "Details") }
                if (expanded) {
                    // Original diagnostic and recovery contracts remain reachable without dominating the page.
                    composition.technicalDetails()
                    page.facts.forEach { Text("${it.label}: ${it.value}", style = MaterialTheme.typography.bodySmall) }
                    presentation.slabs.forEach { slab -> FerrexDetailStatusSlab(slab, page.recovery.actions, mode, callbacks) }
                    page.recovery.actions.filter { it.kind != DetailPageActionKind.Back }.forEach { action ->
                        TextButton(enabled = action.enabled, onClick = { callbacks.onAction(action) }) { Text(action.label) }
                    }
                    page.rails.filter { it.items.isEmpty() }.forEach { rail ->
                        FerrexDetailRail(rail, presentation.rails.first { it.stableKey == rail.stableKey }, imageResolutions, imageLoader, serverUrl, mode, callbacks)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CompactRecovery(notice: PhoneDetailRecovery) {
    FlowRow(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(notice.label, modifier = Modifier.align(Alignment.CenterVertically), style = MaterialTheme.typography.bodyMedium)
        if (notice.actionLabel != null && notice.onAction != null) TextButton(onClick = notice.onAction, enabled = notice.enabled, modifier = Modifier.heightIn(min = 48.dp)) { Text(notice.actionLabel) }
    }
}
