package com.ferrex.android.ui.channels

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.artwork.ArtworkEntity
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.artwork.EntityArtwork
import com.ferrex.android.ui.components.FerrexDialogSystemBars
import kotlinx.coroutines.launch

internal enum class GuideFilter(val label: String) { All("All"), Personal("Personal"), Finite("Lineups"), Archive("Archived") }

/** Keep the user's filters and scroll position together while visiting a channel. */
internal class GuideFilters {
    var selected by mutableStateOf(GuideFilter.All)
    var search by mutableStateOf("")

    fun rows(directory: ChannelDirectoryReadModel?, query: String = search): List<ChannelDirectoryItem> {
        val entries = if (selected == GuideFilter.Archive) directory?.archived else directory?.items
        val phrase = query.trim()
        return entries.orEmpty().filter { row ->
            (selected != GuideFilter.Personal || row.kind == ChannelProgramKind.Personal) &&
                (selected != GuideFilter.Finite || row.kind == ChannelProgramKind.Finite) &&
                (row.title.contains(phrase, ignoreCase = true) || row.place?.title?.contains(phrase, ignoreCase = true) == true)
        }
    }
}

@OptIn(ExperimentalLayoutApi::class, ExperimentalMaterial3Api::class)
@Composable
internal fun PhoneChannelDirectory(directory: ChannelDirectoryReadModel?, list: LazyGridState,
    collectionSupported: Boolean, retained: ChannelAuthoringForm?, editable: Boolean,
    onNewPersonal: () -> Unit, onNewFinite: () -> Unit, onNewCollection: () -> Unit,
    onContinue: () -> Unit, onDiscard: () -> Unit, onOpen: (String) -> Unit,
    filters: GuideFilters, onArchive: (ChannelDirectoryItem) -> Unit, recovery: @Composable () -> Unit,
    onNewReruns: (() -> Unit)? = null, following: (() -> Unit)? = null) {
    val fontScale = LocalDensity.current.fontScale.coerceAtLeast(1f)
    val scope = rememberCoroutineScope()
    var actionsOpen by remember { mutableStateOf(false) }
    var confirmation by remember { mutableStateOf<ChannelDirectoryItem?>(null) }
    var discard by remember { mutableStateOf(false) }
    val canCreate = directory?.let { it.canCreatePersonal || it.canCreateFinite } == true && retained == null
    val all = directory?.items.orEmpty()
    val archived = directory?.archived.orEmpty()
    val filter = filters.selected
    val empty = directory != null && !directory.loading && directory.failure == null && all.isEmpty() && archived.isEmpty()
    val matches = filters.rows(directory)
    fun select(next: GuideFilter) {
        filters.selected = next
        scope.launch { list.scrollToItem(0) }
    }
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        LazyVerticalGrid(columns = GridCells.Adaptive((360 * fontScale).dp), modifier = Modifier.widthIn(max = 1220.dp).fillMaxSize(), state = list,
            contentPadding = PaddingValues(start = 20.dp, top = 16.dp, end = 20.dp, bottom = 112.dp),
            horizontalArrangement = Arrangement.spacedBy(24.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            item("heading", span = { GridItemSpan(maxLineSpan) }) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    ChannelHeading(if (empty) "Make your first channel" else "Your channels")
                    recovery()
                    if (empty) Text("Choose what plays together. Your place is saved when you leave.", color = ChannelPhoneColors.Muted)
                    if (all.size + archived.size > 5 || filters.search.isNotEmpty()) {
                        OutlinedTextField(filters.search, { filters.search = it }, singleLine = true,
                            label = { Text("Find a channel or programme") }, modifier = Modifier.fillMaxWidth(),
                            trailingIcon = if (filters.search.isEmpty()) null else ({ TextButton({ filters.search = "" }) { Text("Clear") } }))
                    }
                    if (!empty && (all.size > 1 || archived.isNotEmpty() || filter != GuideFilter.All)) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            GuideFilter.entries.forEach { choice ->
                                if (choice == GuideFilter.All || choice == filter || when (choice) {
                                    GuideFilter.Archive -> archived.isNotEmpty()
                                    GuideFilter.Personal -> all.any { it.kind == ChannelProgramKind.Personal }
                                    GuideFilter.Finite -> all.any { it.kind == ChannelProgramKind.Finite }
                                    else -> false
                                }) FilterChip(choice == filter, { select(choice) }, label = { Text(choice.label) })
                            }
                        }
                    }
                }
            }
            retained?.let { form ->
                item("retained", span = { GridItemSpan(maxLineSpan) }) {
                    Column {
                        Text("Draft · ${form.draft.title().ifBlank { "Untitled channel" }}", color = ChannelPhoneColors.Accent)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            ChannelButton("Continue editing", enabled = editable, onClick = onContinue)
                            TextButton({ discard = true }, enabled = editable) { Text("Discard draft") }
                        }
                    }
                }
            }
            if (directory?.loading == true) item("loading", span = { GridItemSpan(maxLineSpan) }) {
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            if (empty && canCreate) item("create", span = { GridItemSpan(maxLineSpan) }) {
                ChannelCreationOptions(directory, collectionSupported, onNewPersonal, onNewFinite, onNewCollection, onNewReruns, following)
            }
            if (directory != null && !directory.loading && !empty && matches.isEmpty() && directory.failure == null)
                item("none", span = { GridItemSpan(maxLineSpan) }) {
                    Column {
                        Text(if (filter == GuideFilter.Archive && filters.search.isBlank()) "No archived channels." else "No matching channels.")
                        TextButton({ filters.search = ""; select(GuideFilter.All) }) { Text("Show all channels") }
                    }
                }
            items(matches, key = { it.id }) { item ->
                GuideRow(item, editable && retained?.editingChannelId != item.id, { onOpen(item.id) }, { confirmation = item })
            }
        }
        if (canCreate && !empty) ExtendedFloatingActionButton(onClick = { actionsOpen = true },
            modifier = Modifier.align(Alignment.BottomEnd)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal)).padding(20.dp),
            containerColor = ChannelPhoneColors.Accent, contentColor = ChannelPhoneColors.Canvas,
            icon = { Icon(Icons.Default.Add, contentDescription = null) }, text = { Text("New channel") })
    }
    if (actionsOpen && canCreate) ModalBottomSheet(onDismissRequest = { actionsOpen = false },
        containerColor = ChannelPhoneColors.Surface) {
        FerrexDialogSystemBars()
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)) {
            ChannelHeading("New channel")
            ChannelCreationOptions(directory, collectionSupported, { actionsOpen = false; onNewPersonal() },
                { actionsOpen = false; onNewFinite() }, { actionsOpen = false; onNewCollection() },
                onNewReruns?.let { reruns -> { actionsOpen = false; reruns() } },
                following?.let { follow -> { actionsOpen = false; follow() } })
            TextButton({ actionsOpen = false }, Modifier.align(Alignment.End)) { Text("Cancel") }
        }
    }
    confirmation?.let { item ->
        val verb = if (item.archived) "Restore" else "Archive"
        AlertDialog(onDismissRequest = { confirmation = null }, title = { Text("$verb ${item.title}?") },
            text = { Text(if (item.archived) "This channel will return to your guide." else "This hides the channel from your guide. You can restore it from Archived.") },
            confirmButton = { TextButton({ confirmation = null; onArchive(item) }, enabled = editable) { Text(verb) } },
            dismissButton = { TextButton({ confirmation = null }) { Text("Cancel") } })
    }
    if (discard && retained != null) AlertDialog(onDismissRequest = { discard = false }, title = { Text("Discard this draft?") },
        text = { Text("Your unsaved changes will be lost.") },
        confirmButton = { TextButton({ discard = false; onDiscard() }) { Text("Discard draft") } },
        dismissButton = { TextButton({ discard = false }) { Text("Keep editing") } })
}

@Composable
private fun GuideRow(item: ChannelDirectoryItem, editable: Boolean, open: () -> Unit, archive: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Column {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f).clickable(enabled = !item.unavailable && (!item.archived || editable), onClickLabel = if (item.archived) "Restore channel" else "Open guide",
                onClick = if (item.archived) archive else open).padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.CenterVertically) {
                EntityArtwork(ArtworkEntity("channel", item.id), item.title, Modifier.width(92.dp).aspectRatio(1.5f))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(item.kindLabel, style = MaterialTheme.typography.labelMedium, color = ChannelPhoneColors.Accent)
                    Text(item.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, maxLines = 3, overflow = TextOverflow.Ellipsis)
                    item.statusLabel?.let { Text(it, color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall) }
                    item.place?.title?.let { name ->
                        Text(name, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                    item.place?.takeIf { it.positionMs >= 1000 }?.let { place ->
                        ChannelProgress(place.positionMs, place.durationMs)
                    }
                }
            }
            if (item.archived) TextButton(archive, enabled = editable && !item.unavailable) { Text("Restore") }
            else Box {
                IconButton({ menu = true }) { Icon(Icons.Default.MoreVert, contentDescription = "Options for ${item.title}") }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem(text = { Text("Open channel") }, enabled = !item.unavailable, onClick = { menu = false; open() })
                    DropdownMenuItem(text = { Text(when {
                        item.activeMode -> "Exit the channel to archive"
                        !editable -> "Finish editing to archive"
                        else -> "Archive channel"
                    }) }, enabled = editable && !item.activeMode && !item.unavailable, onClick = { menu = false; archive() })
                }
            }
        }
        Spacer(Modifier.height(8.dp))
        HorizontalDivider(color = ChannelPhoneColors.Raised)
    }
}

@Composable
private fun ChannelCreationOptions(directory: ChannelDirectoryReadModel, collections: Boolean,
    personal: () -> Unit, finite: () -> Unit, collection: () -> Unit, reruns: (() -> Unit)?, following: (() -> Unit)?) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (directory.canCreatePersonal) CreationOption("Personal channel",
            if (collections) "Rotate through series and collections. New episodes join automatically."
            else "Rotate through series. New episodes join automatically.", personal)
        if (directory.canCreatePersonal && reruns != null) CreationOption("Favorite reruns",
            "Shuffle your favorites one title at a time and repeat. Keep progress just for this channel.", reruns)
        if (directory.canCreateFinite) {
            CreationOption("Build a lineup", "Pick titles or filter by genre, name and runtime. The lineup stops at the end.", finite)
            if (collections) CreationOption("Lineup from a collection", "Start with an existing collection and review the play order.", collection)
        }
        if (directory.canCreatePersonal && following != null) CreationOption("Follow a series",
            "Keep new episodes together in Following, using your regular watch progress.", following)
    }
}

@Composable
private fun CreationOption(title: String, subtitle: String, onClick: () -> Unit) {
    Surface(onClick = onClick, color = ChannelPhoneColors.Surface, shape = MaterialTheme.shapes.medium) {
        Row(Modifier.fillMaxWidth().padding(18.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(title, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium, color = ChannelPhoneColors.Accent)
                Text(subtitle, style = MaterialTheme.typography.bodyMedium)
            }
            Text("›", style = MaterialTheme.typography.headlineSmall, color = ChannelPhoneColors.Accent)
        }
    }
}
