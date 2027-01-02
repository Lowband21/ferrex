package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.library.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneChannelPicker(feature: ChannelFeatureAdapter, model: ChannelAuthoringReadModel?, fence: ChannelFeatureFence,
    libraries: List<LibraryInfo>, mode: String, pickerState: ChannelAuthoringPickerState,
    onPickerState: ((ChannelAuthoringPickerState) -> ChannelAuthoringPickerState) -> Unit,
    list: LazyListState, onBack: () -> Unit,
    onSource: (ChannelAuthoringSourceSelection) -> Unit, onLibrary: (String) -> Unit, artwork: PhoneChannelArtwork,
    cache: LibraryRepositoryState?, modifier: Modifier = Modifier) {
    val inset = channelListInset()
    val editor = model?.form
    if (editor == null && mode != "following") return
    val regular by feature.sourcePicker.collectAsState(); val manual by feature.manualMediaPicker.collectAsState()
    val latestSourceKey by rememberUpdatedState(regular.key)
    DisposableEffect(feature, fence.binding, editor?.key?.generation) {
        onDispose { if (mode != "manual") latestSourceKey?.let(feature::cancelSourceRead) }
    }
    val text = pickerState.text
    val catalog = pickerState.catalog
    val library = pickerState.library
    val seriesId = pickerState.seriesId
    val seriesName = pickerState.seriesName
    val offset = pickerState.offset
    var refresh by remember { mutableIntStateOf(0) }
    val manualDraft = (editor?.draft as? ChannelAuthoringDraft.Finite)?.request
    val candidates = libraries.filter { info -> if (mode == "manual") info.id == manualDraft?.library_id || info.id in manualDraft?.additional_library_ids.orEmpty() else info.kind == LibraryKind.Series }
    val chosen = candidates.find { it.id == library } ?: candidates.firstOrNull()
    val selected = (manualDraft?.source as? FiniteSource.Manual)?.media_ids.orEmpty()
    val scope = rememberCoroutineScope()
    fun change(update: (ChannelAuthoringPickerState) -> ChannelAuthoringPickerState) {
        refresh = 0
        onPickerState(update)
        scope.launch { list.scrollToItem(0) }
    }
    val collectionSupported = feature.controller.admittedState().capabilities?.collectionSupported == true
    val useCollections = mode == "collection" || (mode == "personal" && catalog == "collections" && collectionSupported)
    val sourceQuery = if (mode != "manual" && (useCollections || chosen != null))
        ChannelSourceQuery(if (useCollections) ChannelSourceCatalogKind.Collections else ChannelSourceCatalogKind.Series,
            if (useCollections) null else chosen?.id, text, offset) else null
    val manualQuery = if (mode == "manual" && chosen != null) ChannelManualMediaQuery(
        if (chosen.kind == LibraryKind.Movies) ChannelManualMediaKind.Movies else if (seriesId == null) ChannelManualMediaKind.Series else ChannelManualMediaKind.Episodes,
        chosen.id, seriesId, text, offset) else null
    val syncing = manualQuery != null && cache != null && cache.selectedLibraryId == manualQuery.libraryId && cache.freshness == LibraryFreshness.Syncing
    val cached = manualQuery?.let { query ->
        cache?.movieLibraries?.find { it.library.id == query.libraryId }?.accessor
            ?: cache?.seriesLibraries?.find { it.library.id == query.libraryId }?.accessor
            ?: cache?.takeIf { it.selectedLibraryId == query.libraryId }?.let { it.movieAccessor ?: it.seriesAccessor }
    }
    LaunchedEffect(manualQuery?.libraryId, refresh) {
        if (manualQuery != null && !syncing && (cached == null || refresh > 0)) onLibrary(manualQuery.libraryId)
    }
    LaunchedEffect(sourceQuery, manualQuery, refresh, cached, syncing, editor?.key?.generation) {
        delay(200)
        sourceQuery?.let { feature.loadSources(fence, it, refresh != 0) }
        manualQuery?.let { feature.loadManualMedia(fence, it, refresh != 0) }
    }
    val sourcePage = regular.page?.takeIf { it.binding == fence.binding && it.query == sourceQuery }
    val manualPage = manual.page?.takeIf { it.binding == fence.binding && it.query == manualQuery && manual.key?.formGeneration == editor?.key?.generation }
    val loading = if (mode == "manual") manual.loading || syncing else regular.loading
    val failed = if (mode == "manual") manual.failure != null else regular.failure != null
    if (loading) FerrexFeedback("Searching…", kind = FeedbackKind.Progress)
    else if (failed) FerrexFeedback("Sources unavailable.", kind = FeedbackKind.WarningToast,
        action = FerrexStatusAction("Refresh", rereads = true) { refresh++ })
    Box(modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.TopCenter) {
        Column(Modifier.widthIn(max = 760.dp).fillMaxSize()) {
            PhonePageColumn(Modifier.weight(1f).fillMaxWidth(), state = list, contentPadding = PaddingValues(horizontal = inset, vertical = 20.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                item("heading") {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        ChannelHeading(when (mode) { "manual" -> seriesName ?: "Add titles"; "collection" -> "Choose a collection"; "following" -> "Follow a series"; else -> "Add source" },
                            if (mode == "following") "Channels" else "Channel settings", onBack)
                        if (mode == "following") Text("Following keeps new episodes together and uses your regular watch progress. Choose a series to check its status.", color = ChannelPhoneColors.Muted)
                        if (mode == "personal" && collectionSupported) FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            ChannelFilterChip(catalog == "collections", { change { it.copy(catalog = "collections", offset = 0, text = "") } }, label = { Text("Collections") })
                            ChannelFilterChip(catalog == "series", { change { it.copy(catalog = "series", offset = 0, text = "") } }, label = { Text("Series") })
                        }
                        if (!useCollections) {
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                candidates.forEach { info ->
                                    ChannelFilterChip(info.id == chosen?.id, {
                                        change { it.copy(library = info.id, seriesId = null, seriesName = null, offset = 0, text = "") }
                                    }, label = { Text(info.name) })
                                }
                            }
                            if (chosen == null) Text("No compatible library is available.", color = ChannelPhoneColors.Muted)
                            if (seriesId != null) ChannelTextButton({ change { it.copy(seriesId = null, seriesName = null, text = "", offset = 0) } }) { Text("All series") }
                        }
                        ChannelInput(text, { value -> refresh = 0; onPickerState { it.copy(text = value, offset = 0) } },
                            Modifier.fillMaxWidth(), search = true,
                            label = when {
                                useCollections -> "Search collections"
                                mode == "following" -> "Find a series"
                                else -> "Search titles"
                            }, singleLine = true,
                            trailingIcon = if (text.isEmpty()) null else ({ ChannelTextButton({ change { it.copy(text = "", offset = 0) } }) { Text("Clear") } }))
                        val count = sourcePage?.matchingCount ?: manualPage?.matchingCount
                        if (!loading && count != null && count > 0) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                val noun = when {
                                    useCollections -> if (count == 1) "collection" else "collections"
                                    mode == "following" -> "series"
                                    count == 1 -> "title"
                                    else -> "titles"
                                }
                                Text(if (useCollections) "$count $noun" else "$count $noun in the local catalogue",
                                    style = MaterialTheme.typography.bodySmall, color = ChannelPhoneColors.Muted, modifier = Modifier.weight(1f))
                                ChannelTextButton({ refresh++ }) { Text("Refresh") }
                            }
                        }
                    }
                }
                items(sourcePage?.items.orEmpty(), key = { it.key }) { option ->
                    var focused by remember { mutableStateOf(false) }
                    val shape = RoundedCornerShape(8.dp)
                    val emphasis = if (focused) Modifier.background(ChannelPhoneColors.Raised, shape)
                        .border(2.dp, ChannelPhoneColors.Accent, shape) else Modifier
                    Row(Modifier.fillMaxWidth().heightIn(min = 64.dp).then(emphasis)
                        .onFocusChanged { focused = it.isFocused }.clickable(role = Role.Button) {
                        val key = regular.key ?: return@clickable
                        if (mode == "collection" && editor != null) { if (feature.addPickedSource(editor.key, key, option.key, ChannelSourceSettings(CollectionProcessing.AfterTurn, ProgressPolicy.Ordinary, null, CaughtUp.Wait))) onBack() }
                        else onSource(ChannelAuthoringSourceSelection(key, option))
                    }.padding(6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                        PhoneChannelSourceArtwork(option.reference, option.collectionArtwork, option.posterId, option.title, Modifier.width(48.dp).aspectRatio(2f / 3f), artwork)
                        Text(option.title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                        if ((model as? ChannelAuthoringReadModel.Personal)?.sources?.any { it.source.source == option.reference } == true)
                            Text("Add again", color = ChannelPhoneColors.Accent)
                        else Text("›", Modifier.clearAndSetSemantics {}, color = ChannelPhoneColors.Accent)
                    }
                    HorizontalDivider(color = ChannelPhoneColors.Raised)
                }
                if (editor != null) items(manualPage?.items.orEmpty(), key = { it.key }) { option ->
                    Column {
                        Row(Modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            artwork(option.imageKey, option.title, Modifier.width(48.dp).aspectRatio(if (option.mediaId.kind == "episode") 16f / 9f else 2f / 3f))
                            val episode = option.seasonNumber?.let { s ->
                                "S${s.toString().padStart(2, '0')} E${option.episodeNumber.toString().padStart(2, '0')}"
                            }
                            val title = listOfNotNull(episode, option.title).joinToString(" · ")
                            Column(Modifier.weight(1f)) {
                                option.seriesTitle?.let { Text(it, style = MaterialTheme.typography.titleMedium) }
                                Text(title)
                            }
                            val added = option.mediaId in selected
                            val action = if (added) "Remove" else "Add"
                            val item = listOfNotNull(option.seriesTitle, title).joinToString(", ")
                            ChannelFilterChip(selected = added, enabled = added || selected.size < 50,
                                modifier = Modifier.semantics { contentDescription = "$action $item" }, onClick = {
                                if (added) feature.edit(editor.key, ChannelFormEdit.ManualMedia(selected - option.mediaId))
                                else manual.key?.let { feature.addPickedManualMedia(editor.key, it, option.key) }
                            }, label = { Text(action) })
                        }
                        if (option.mediaId.kind == "series") ChannelTextButton({ change { it.copy(seriesId = option.mediaId.id, seriesName = option.title, text = "", offset = 0) } },
                            modifier = Modifier.semantics { contentDescription = "Choose episodes of ${option.title}" }) { Text("Episodes") }
                        HorizontalDivider(color = ChannelPhoneColors.Raised)
                    }
                }
                if (!loading && !failed && (sourcePage?.items?.isEmpty() == true || manualPage?.items?.isEmpty() == true)) item("empty") {
                    Column {
                        Text(when {
                            text.isNotEmpty() -> "No results. Try another search."
                            useCollections -> "No collections found."
                            else -> "No titles are loaded here yet. Refresh the library to check again."
                        }, color = ChannelPhoneColors.Muted)
                        ChannelTextButton({ refresh++ }) { Text("Refresh") }
                    }
                }
                val next = sourcePage?.nextOffset ?: manualPage?.nextOffset
                if (next != null || offset > 0) item("page") {
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (offset > 0) ChannelTextButton({ change { it.copy(offset = (it.offset - 100).coerceAtLeast(0)) } }) { Text("Previous") }
                        if (next != null) ChannelTextButton({ change { it.copy(offset = next) } }) { Text("More") }
                    }
                }
            }
            if (mode == "manual") {
                HorizontalDivider(color = ChannelPhoneColors.Raised)
                Row(Modifier.padding(horizontal = inset, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("${selected.size} of 50 selected", Modifier.weight(1f))
                    ChannelButton("Done", primary = true, onClick = onBack)
                }
            }
        }
    }
}
