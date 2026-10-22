package com.ferrex.android.ui.channels

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*

/** Keep list identity through menu dismissal and read-only directory refreshes. */
@OptIn(ExperimentalLayoutApi::class, ExperimentalMaterial3Api::class)
@Composable
internal fun PhoneChannelDirectory(directory: ChannelDirectoryReadModel?, list: LazyGridState,
    collectionSupported: Boolean, retained: ChannelAuthoringForm?, editable: Boolean,
    onNewPersonal: () -> Unit, onNewFinite: () -> Unit, onNewCollection: () -> Unit,
    onContinue: () -> Unit, onDiscard: () -> Unit, onOpen: (String) -> Unit,
    recovery: @Composable () -> Unit) {
    val fontScale = LocalDensity.current.fontScale.coerceAtLeast(1f)
    var actionsOpen by remember { mutableStateOf(false) }
    val canCreate = directory?.let { it.canCreatePersonal || it.canCreateFinite } == true
    Box(Modifier.fillMaxSize()) {
        LazyVerticalGrid(columns = GridCells.Adaptive((340 * fontScale).dp), modifier = Modifier.fillMaxSize(), state = list,
            contentPadding = PaddingValues(start = 20.dp, top = 20.dp, end = 20.dp, bottom = 100.dp), horizontalArrangement = Arrangement.spacedBy(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            item("heading", span = { GridItemSpan(maxLineSpan) }) { recovery() }
            retained?.let {
                item("retained", span = { GridItemSpan(maxLineSpan) }) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        TextButton(onContinue, enabled = editable) { Text("Continue editing") }
                        TextButton(onDiscard) { Text("Discard draft") }
                    }
                }
            }
            if (directory?.loading == true) item("loading", span = { GridItemSpan(maxLineSpan) }) { CircularProgressIndicator(Modifier.size(24.dp)) }
            items(directory?.items.orEmpty(), key = { it.id }) { item ->
                Surface(onClick = { onOpen(item.id) }, color = ChannelPhoneColors.Surface, shape = RoundedCornerShape(4.dp), modifier = Modifier.fillMaxWidth()) {
                    Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
                        com.ferrex.android.ui.artwork.EntityArtwork(com.ferrex.android.core.artwork.ArtworkEntity("channel", item.id), item.title, Modifier.size(112.dp, 76.dp))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(item.title, style = MaterialTheme.typography.titleMedium)
                            Text(if (item.kind == ChannelProgramKind.Personal) "Personal channel · ${item.sourceCount} ${if (item.sourceCount == 1) "source" else "sources"}" else "Saved lineup · ${item.savedItemCount} ${if (item.savedItemCount == 1) "item" else "items"}", color = ChannelPhoneColors.Muted)
                        }
                    }
                }
            }
            if (directory != null && !directory.loading && directory.items.isEmpty()) item("empty", span = { GridItemSpan(maxLineSpan) }) { Text("No channels yet. Start with a collection or series.", color = ChannelPhoneColors.Muted) }
        }
        if (canCreate) FloatingActionButton(onClick = { actionsOpen = true },
            modifier = Modifier.align(Alignment.BottomEnd)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal)).padding(20.dp),
            containerColor = ChannelPhoneColors.Accent, contentColor = ChannelPhoneColors.Canvas) {
            Icon(Icons.Default.Add, contentDescription = "New channel actions")
        }
    }
    if (actionsOpen) ModalBottomSheet(onDismissRequest = { actionsOpen = false },
        containerColor = ChannelPhoneColors.Surface) {
        com.ferrex.android.ui.components.FerrexDialogSystemBars()
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("New channel", style = MaterialTheme.typography.titleLarge)
            if (directory?.canCreatePersonal == true) ChannelButton("New channel", primary = true, modifier = Modifier.fillMaxWidth()) {
                actionsOpen = false; onNewPersonal()
            }
            if (directory?.canCreateFinite == true) {
                ChannelButton("New lineup", modifier = Modifier.fillMaxWidth()) { actionsOpen = false; onNewFinite() }
                if (collectionSupported) ChannelButton("From collection", modifier = Modifier.fillMaxWidth()) { actionsOpen = false; onNewCollection() }
            }
            TextButton(onClick = { actionsOpen = false }, modifier = Modifier.align(Alignment.End)) { Text("Cancel") }
        }
    }
}
