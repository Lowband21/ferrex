package com.ferrex.android.ui.channels

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.library.*
import kotlinx.coroutines.delay

@Composable
internal fun PhoneChannelPicker(feature: ChannelFeatureAdapter, model: ChannelAuthoringReadModel, fence: ChannelFeatureFence,
    libraries: List<LibraryInfo>, mode: String, pickerState: ChannelAuthoringPickerState,
    onPickerState: ((ChannelAuthoringPickerState) -> ChannelAuthoringPickerState) -> Unit,
    list: LazyListState, onBack: () -> Unit,
    onSource: (ChannelAuthoringSourceSelection) -> Unit, onLibrary: (String) -> Unit, artwork: PhoneChannelArtwork,
    modifier: Modifier = Modifier) {
    val regular by feature.sourcePicker.collectAsState(); val manual by feature.manualMediaPicker.collectAsState()
    val latestSourceKey by rememberUpdatedState(regular.key)
    DisposableEffect(feature, fence.binding, model.form.key.generation) {
        onDispose { if (mode != "manual") latestSourceKey?.let(feature::cancelSourceRead) }
    }
    val text = pickerState.text
    val catalog = pickerState.catalog
    val library = pickerState.library
    val seriesId = pickerState.seriesId
    val seriesName = pickerState.seriesName
    val offset = pickerState.offset
    var refresh by remember { mutableIntStateOf(0) }
    val manualDraft = (model.form.draft as? ChannelAuthoringDraft.Finite)?.request
    val candidates = libraries.filter { info -> if (mode == "manual") info.id == manualDraft?.library_id || info.id in manualDraft?.additional_library_ids.orEmpty() else info.kind == LibraryKind.Series }
    val chosen = candidates.find { it.id == library }
    val collectionSupported = feature.controller.admittedState().capabilities?.collectionSupported == true
    val useCollections = mode == "collection" || (mode == "personal" && catalog == "collections" && collectionSupported)
    val sourceQuery = if (mode != "manual" && (useCollections || chosen != null))
        ChannelSourceQuery(if (useCollections) ChannelSourceCatalogKind.Collections else ChannelSourceCatalogKind.Series,
            if (useCollections) null else chosen?.id, text, offset) else null
    val manualQuery = if (mode == "manual" && chosen != null) ChannelManualMediaQuery(
        if (chosen.kind == LibraryKind.Movies) ChannelManualMediaKind.Movies else if (seriesId == null) ChannelManualMediaKind.Series else ChannelManualMediaKind.Episodes,
        chosen.id, seriesId, text, offset) else null
    LaunchedEffect(sourceQuery, manualQuery, refresh, model.form.key.generation) {
        delay(200)
        sourceQuery?.let { feature.loadSources(fence, it, refresh != 0) }
        manualQuery?.let { feature.loadManualMedia(fence, it, refresh != 0) }
    }
    val sourcePage = regular.page?.takeIf { it.binding == fence.binding && it.query == sourceQuery }
    val manualPage = manual.page?.takeIf { it.binding == fence.binding && it.query == manualQuery && manual.key?.formGeneration == model.form.key.generation }
    val loading = if (mode == "manual") manual.loading else regular.loading
    val failed = if (mode == "manual") manual.failure != null else regular.failure != null
    Box(modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
    LazyColumn(Modifier.widthIn(max = 760.dp).fillMaxSize(), state = list, contentPadding = PaddingValues(20.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        item("heading") {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                ChannelHeading(if (mode == "manual") seriesName ?: "Add titles" else "Add source", "Sources and forecast", onBack)
                if (mode == "personal" && collectionSupported) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(catalog == "collections", { onPickerState { it.copy(catalog = "collections", offset = 0, text = "") } }, label = { Text("Collections") })
                    FilterChip(catalog == "series", { onPickerState { it.copy(catalog = "series", offset = 0, text = "") } }, label = { Text("Series") })
                }
                if (!useCollections) {
                    candidates.forEach { info ->
                        FilterChip(info.id == library, { onPickerState { it.copy(library = info.id, seriesId = null, seriesName = null, offset = 0, text = "") }; if (mode == "manual") onLibrary(info.id) }, label = { Text(info.name) })
                    }
                    if (chosen == null) Text("Choose a library.", color = ChannelPhoneColors.Muted)
                    if (seriesId != null) TextButton({ onPickerState { it.copy(seriesId = null, seriesName = null, text = "", offset = 0) } }) { Text("All series") }
                }
                OutlinedTextField(text, { value -> onPickerState { it.copy(text = value, offset = 0) } }, Modifier.fillMaxWidth(), label = { Text("Search") }, singleLine = true)
                if (!useCollections) Text("Cached titles", color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
            }
        }
        if (loading) item("loading") { CircularProgressIndicator(Modifier.size(24.dp)) }
        if (failed) item("failure") {
            Row(verticalAlignment = Alignment.CenterVertically) { Text("Sources unavailable.", Modifier.weight(1f)); TextButton({ refresh++ }) { Text("Refresh") } }
        }
        items(sourcePage?.items.orEmpty(), key = { it.key }) { option ->
            Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).clickable {
                val key = regular.key ?: return@clickable
                if (mode == "collection") { if (feature.addPickedSource(model.form.key, key, option.key, ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Ordinary, null, CaughtUp.Wait))) onBack() }
                else onSource(ChannelAuthoringSourceSelection(key, option))
            }, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                artwork(option.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }, option.title, Modifier.width(48.dp).aspectRatio(2f / 3f))
                Text(option.title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                Text("›", color = ChannelPhoneColors.Accent)
            }
            HorizontalDivider(color = ChannelPhoneColors.Raised)
        }
        items(manualPage?.items.orEmpty(), key = { it.key }) { option ->
            Column {
                Row(Modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    artwork(option.imageKey, option.title, Modifier.width(48.dp).aspectRatio(if (option.mediaId.kind == "episode") 16f / 9f else 2f / 3f))
                    Column(Modifier.weight(1f)) {
                        option.seriesTitle?.let { Text(it, style = MaterialTheme.typography.titleMedium) }
                        Text(listOfNotNull(option.seasonNumber?.let { s -> "S${s.toString().padStart(2, '0')} E${option.episodeNumber.toString().padStart(2, '0')}" }, option.title).joinToString(" · "))
                    }
                    TextButton({ manual.key?.let { feature.addPickedManualMedia(model.form.key, it, option.key) } }) { Text("Add") }
                }
                if (option.mediaId.kind == "series") TextButton({ onPickerState { it.copy(seriesId = option.mediaId.id, seriesName = option.title, text = "", offset = 0) } }) { Text("Episodes") }
                HorizontalDivider(color = ChannelPhoneColors.Raised)
            }
        }
        if (!loading && !failed && (sourcePage?.items?.isEmpty() == true || manualPage?.items?.isEmpty() == true)) item("empty") { Text(if (useCollections) "No collections found." else "No cached titles found.", color = ChannelPhoneColors.Muted) }
        val next = sourcePage?.nextOffset ?: manualPage?.nextOffset
        if (next != null || offset > 0) item("page") {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (offset > 0) TextButton({ onPickerState { it.copy(offset = (it.offset - 100).coerceAtLeast(0)) } }) { Text("Previous") }
                if (next != null) TextButton({ onPickerState { it.copy(offset = next) } }) { Text("More") }
            }
        }
        item("done") { ChannelButton("Done", modifier = Modifier.fillMaxWidth(), onClick = onBack) }
    }
    }
}
