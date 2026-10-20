package com.ferrex.android.ui.artwork

import android.graphics.BitmapFactory
import android.view.WindowManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import com.ferrex.android.core.artwork.*
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.mediaart.MediaArtDisplaySize
import kotlinx.coroutines.*
import java.io.File
import kotlin.math.roundToInt

@OptIn(ExperimentalLayoutApi::class, androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable internal fun ArtworkEditor(owner: ArtworkController, state: ArtworkState, draft: ArtworkDraft) {
    val context = LocalContext.current
    var selected by rememberSaveable(draft.entity) { mutableStateOf(ArtworkSlot.Poster.name) }
    var pickingExisting by rememberSaveable(draft.entity) { mutableStateOf(false) }
    var query by rememberSaveable(draft.entity, stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue()) }
    var queryFocused by rememberSaveable(draft.entity) { mutableStateOf(false) }
    val queryFocus = remember { FocusRequester() }
    var pendingPickerSlot by rememberSaveable(draft.entity) { mutableStateOf<String?>(null) }
    var confirmDiscard by rememberSaveable(draft.entity) { mutableStateOf(false) }
    // Exact chooser provenance for this editor command; never a catalog/category resolver.
    val previewSources = rememberSaveable(owner.authority, draft.command.command_id, saver = listSaver<SnapshotStateMap<ArtworkSlot, ImageRequestKey>, String>(
        save = { sources -> sources.entries.flatMap { (slot, key) -> listOf(slot.name, key.iid, key.category.name, key.backdropSize?.name.orEmpty()) } },
        restore = { saved -> mutableStateMapOf<ArtworkSlot, ImageRequestKey>().apply {
            if (saved.size % 4 == 0) saved.chunked(4).forEach { row ->
                runCatching { ArtworkSlot.valueOf(row[0]) to ImageRequestKey(row[1], BrowseImageCategory.valueOf(row[2]),
                    row[3].takeIf { it.isNotEmpty() }?.let(BackdropImageSize::valueOf)) }.getOrNull()?.let { (slot, key) -> put(slot, key) }
            }
        } }
    )) { mutableStateMapOf<ArtworkSlot, ImageRequestKey>() }
    val slot = ArtworkSlot.valueOf(selected)
    val enabled = state.supported && !state.busy && !draft.pending && !draft.conflict
    val value = draft.command.variant(slot)
    val stage = draft.stages.find { it.id == value?.source?.upload_id }
    val base = draft.base.variant(slot)
    val selectedIid = value?.source?.iid ?: stage?.uploaded?.iid
    val shown = if(value == null) base?.takeIf { it.origin == "automatic" }
        else base?.takeIf { it.iid == selectedIid }?.copy(crop = value.crop)
            ?: ArtworkVariant(selectedIid.orEmpty(), "selected", value.crop)
    fun closePicker() {
        pickingExisting = false
        queryFocused = false
        owner.clearCandidateSearch()
    }
    LaunchedEffect(pickingExisting, slot, draft.command.command_id, enabled) {
        if (pickingExisting && enabled) owner.searchCandidates(slot, query.text) else owner.clearCandidateSearch()
    }
    fun close() {
        if (pickingExisting) { closePicker(); return }
        val latest = owner.state.value
        val active = latest.currentDraftForClose(draft) ?: return
        when {
            latest.busy || active.pending -> owner.message("Wait for the current operation, or retry the unconfirmed save before leaving.")
            active.requiresDiscardConfirmation() -> confirmDiscard = true
            else -> owner.dismiss()
        }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        val target = pendingPickerSlot?.let(ArtworkSlot::valueOf) ?: slot
        pendingPickerSlot = null
        if(uri != null) {
            owner.importImage(target) {
                withContext(Dispatchers.IO) {
                    var file: File? = null
                    try {
                        val dir = File(context.filesDir, "artwork/images").also { it.mkdirs() }
                        file = File.createTempFile("picked-", ".image", dir)
                        context.contentResolver.openInputStream(uri)?.use { input -> file.outputStream().use { output ->
                            val buffer = ByteArray(16384); var size = 0
                            while(true) { val n = input.read(buffer); if(n < 0) break; size += n; require(size <= 8 * 1024 * 1024); output.write(buffer, 0, n) }
                            require(size > 0)
                        } } ?: error("Image unavailable")
                        val bounds = BitmapFactory.Options().also { it.inJustDecodeBounds = true }
                        BitmapFactory.decodeFile(file.path, bounds)
                        require(bounds.outWidth in 1..8192 && bounds.outHeight in 1..8192 && bounds.outWidth.toLong() * bounds.outHeight <= 20_000_000)
                        require(bounds.outMimeType in setOf("image/jpeg", "image/png", "image/webp"))
                        file.path to bounds.outMimeType
                    } catch (_: Exception) { file?.delete(); null }
                }
            }
        }
    }
    ArtworkEditorDialog(onDismissRequest = ::close, maxWidth = 880.dp) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("Artwork", style = MaterialTheme.typography.headlineSmall)
            Text(draft.title, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ArtworkSlot.entries.forEach { variant -> FilterChip(selected = slot == variant, onClick = { selected = variant.name; closePicker() }, label = { Text(variant.label) }) }
            }
            val previewHeight = if(slot == ArtworkSlot.Poster) 240.dp else 180.dp
            Box(Modifier.fillMaxWidth().heightIn(max = previewHeight), contentAlignment = Alignment.Center) {
                ArtworkImage(shown, slot, "${slot.label} preview",
                    Modifier.aspectRatio(MediaArtDisplaySize.forCategory(slot.category).aspectRatio, matchHeightConstraintsFirst = true),
                    stage?.path, sourceKey = previewSources[slot]?.takeIf { value?.source?.kind == "existing" && it.iid == shown?.iid })
            }
            Text(draft.slotCaption(slot), style = MaterialTheme.typography.labelLarge)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton({ if (pickingExisting) closePicker() else pickingExisting = true }, enabled = enabled) { Text("Choose existing") }
                OutlinedButton({ pendingPickerSlot = slot.name; picker.launch(arrayOf("image/jpeg", "image/png", "image/webp")) }, enabled = enabled && draft.stages.size < 8) { Text("Upload image") }
                TextButton({ owner.edit(slot, null) }, enabled = enabled) { Text("Automatic ${slot.label.lowercase()}") }
                if(value == null) draft.base.variant(slot)?.let { current ->
                    TextButton({ owner.edit(slot, ArtworkOverride(ArtworkSource("existing", iid = current.iid), current.crop)) }, enabled = enabled) { Text("Use current image") }
                }
            }
            if(pickingExisting) {
                val queryBringIntoView = remember { BringIntoViewRequester() }
                val imeBottom = WindowInsets.ime.getBottom(LocalDensity.current)
                val configuration = LocalConfiguration.current
                OutlinedTextField(query, { query = it; owner.searchCandidates(slot, it.text) }, Modifier.fillMaxWidth().bringIntoViewRequester(queryBringIntoView).focusRequester(queryFocus)
                    // Disposal can report a transient focus loss during recreation.
                    .onFocusChanged { if (it.isFocused) queryFocused = true }, label = { Text("Find artwork") }, singleLine = true)
                LaunchedEffect(queryFocused) { if (queryFocused) queryFocus.requestFocus() }
                LaunchedEffect(queryFocused, imeBottom, configuration.screenWidthDp, configuration.screenHeightDp) {
                    if (queryFocused) queryBringIntoView.bringIntoView()
                }
                val search = state.search
                val currentSearch = search.commandId == draft.command.command_id && search.slot == slot && search.query == query.text.trim()
                val choices = if (currentSearch) search.choices else emptyList()
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 280.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(choices, key = { it.key.iid }) { choice ->
                        Surface(onClick = { if (owner.selectCandidate(search.serial, choice)) { previewSources[slot] = choice.key; closePicker() } }, enabled = enabled && !search.loading,
                            color = MaterialTheme.colorScheme.surfaceVariant, shape = MaterialTheme.shapes.small) {
                            Row(Modifier.fillMaxWidth().padding(8.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                ArtworkImage(ArtworkVariant(choice.key.iid, "selected"), slot, choice.title, Modifier.size(60.dp, 72.dp), sourceKey = choice.key)
                                Text(choice.title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                    }
                    if(choices.isEmpty()) item { Text(when {
                        query.text.isBlank() -> "Search titles in your libraries."
                        !currentSearch || search.loading -> "Searching artwork…"
                        search.error != null -> search.error
                        else -> "No matching artwork found. Try another title."
                    }) }
                }
                if (currentSearch && search.error != null) TextButton({ owner.searchCandidates(slot, query.text, retry = true) }, enabled = enabled) { Text("Retry search") }
                if (currentSearch && search.more) Text("More titles match. Refine your search.")
            }
            if(value != null) {
                Text("Crop and position", style = MaterialTheme.typography.titleMedium)
                val crop = value.crop
                fun adjust(next: ArtworkCrop) = owner.edit(slot, value.copy(crop = next))
                Text("Zoom", style = MaterialTheme.typography.labelLarge)
                Slider(value = 10000f / crop.width, onValueChange = { zoom ->
                    val width = (10000 / zoom).roundToInt().coerceIn(2000,10000)
                    val centerX = crop.x + crop.width / 2; val centerY = crop.y + crop.height / 2
                    adjust(ArtworkCrop((centerX-width/2).coerceIn(0,10000-width), (centerY-width/2).coerceIn(0,10000-width), width, width))
                }, valueRange = 1f..5f, enabled = enabled, modifier = Modifier.semantics { contentDescription = "Artwork zoom" })
                Text("Horizontal position", style = MaterialTheme.typography.labelLarge)
                Slider(crop.x.toFloat(), { adjust(crop.copy(x = it.roundToInt().coerceIn(0,10000-crop.width))) }, valueRange = 0f..(10000-crop.width).coerceAtLeast(1).toFloat(), enabled = enabled && crop.width < 10000,
                    modifier = Modifier.semantics { contentDescription = "Artwork horizontal position" })
                Text("Vertical position", style = MaterialTheme.typography.labelLarge)
                Slider(crop.y.toFloat(), { adjust(crop.copy(y = it.roundToInt().coerceIn(0,10000-crop.height))) }, valueRange = 0f..(10000-crop.height).coerceAtLeast(1).toFloat(), enabled = enabled && crop.height < 10000,
                    modifier = Modifier.semantics { contentDescription = "Artwork vertical position" })
            }
            draft.stages.filter { it.uploaded == null }.forEach { stage ->
                Text("Unfinished ${stage.slot.label.lowercase()} upload")
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { TextButton({ owner.upload(stage.id) }, enabled = enabled) { Text("Retry upload") }; TextButton({ owner.discardStage(stage.id) }, enabled = enabled) { Text("Discard upload") } }
            }
            if(!state.supported) {
                Text("Artwork editing is unavailable. Check the connection and server version.")
                TextButton(owner::checkAvailability) { Text("Retry connection") }
            }
            state.message?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            if(state.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            TextButton(owner::reset, enabled = enabled) { Text("Reset all to automatic") }
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton(::close, enabled = !state.busy) { Text("Cancel") }
                if(draft.conflict) Button(owner::reload, enabled = !state.busy) { Text("Reload latest") }
                else Button(owner::save, enabled = state.supported && !state.busy && draft.canSave()) { Text(if(draft.pending) "Retry save" else "Save artwork") }
            }
        }
    }
    if(confirmDiscard) ArtworkEditorDialog(onDismissRequest = { confirmDiscard = false }, maxWidth = 560.dp) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(24.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text("Discard artwork changes?", style = MaterialTheme.typography.headlineSmall)
            Text("Your saved artwork will stay as it is.", style = MaterialTheme.typography.bodyMedium)
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton({ confirmDiscard = false }) { Text("Keep editing") }
                TextButton({ confirmDiscard = false; owner.dismiss() }) { Text("Discard") }
            }
        }
    }
}

/** Both editor and discard content use the real safe viewport, including a visible IME. */
@Composable
private fun ArtworkEditorDialog(onDismissRequest: () -> Unit, maxWidth: Dp, content: @Composable () -> Unit) {
    // Compose 1.7.6's false-width path replaces the incoming height with screenHeightDp.
    // Retain normal measurement and let the window supply its actual available height.
    Dialog(onDismissRequest = onDismissRequest,
        properties = DialogProperties(usePlatformDefaultWidth = true, decorFitsSystemWindows = false)) {
        val window = (LocalView.current.parent as? DialogWindowProvider)?.window
        SideEffect { window?.setLayout(WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT) }
        Box(Modifier.fillMaxSize()) {
            Box(Modifier.matchParentSize().clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onDismissRequest))
            Box(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(12.dp), contentAlignment = Alignment.Center) {
                Surface(Modifier.widthIn(max = maxWidth).fillMaxWidth(), shape = androidx.compose.foundation.shape.RoundedCornerShape(4.dp), content = content)
            }
        }
    }
}
