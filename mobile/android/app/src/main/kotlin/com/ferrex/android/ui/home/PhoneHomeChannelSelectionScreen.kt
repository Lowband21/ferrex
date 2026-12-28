package com.ferrex.android.ui.home

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Approved HP: controlled full-height Home B selection; the existing Home owner holds its draft. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneHomeChannelSelectionScreen(
    binding: PhoneHomeChannelSelectionBinding,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    listState: LazyListState = rememberLazyListState(),
    modifier: Modifier = Modifier,
) {
    val choices = binding.choices.associateBy { it.channelId }
    val selected = binding.selectedChannelIds.toSet()
    // Preserve the COMPLETE selected order, including IDs absent from the authorized directory.
    // Directory/display/summary membership never replaces or prunes the saved configuration.
    val rows = binding.selectedChannelIds + binding.choices.map { it.channelId }.filterNot(selected::contains)
    ModernBrowseTypography {
        Column(modifier.fillMaxSize().padding(contentPadding).background(ModernBrowseTheme.Canvas)
            .windowInsetsPadding(WindowInsets.navigationBars).testTag("phone-home-channel-selection")) {
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = binding.onBack, modifier = Modifier.heightIn(min = 48.dp)) { Text("Back") }
                Text("Choose channels", Modifier.weight(1f), fontSize = 20.sp, color = ModernBrowseTheme.Text)
            }
            PhonePageColumn(Modifier.weight(1f).fillMaxWidth(), state = listState,
                contentPadding = PaddingValues(16.dp)) {
                item("instruction") {
                    Text("Choose the channels you want on Home.", fontSize = 13.sp, color = ModernBrowseTheme.Muted)
                }
                items(rows, key = { it }) { id ->
                    val choice = choices[id]
                    val checked = id in selected
                    val available = choice?.available == true
                    val canSelect = binding.canEdit && (available || checked)
                    val position = binding.selectedChannelIds.indexOf(id)
                    Row(Modifier.fillMaxWidth().heightIn(min = 64.dp)
                        .toggleable(value = checked, enabled = canSelect, role = Role.Checkbox,
                            onValueChange = { binding.onSelected(id, it) }), verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = checked, enabled = canSelect,
                            onCheckedChange = null,
                            modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp))
                        Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                            // Even a stale supplied label must not disclose an unavailable channel.
                            Text(if (available) choice?.title ?: "Channel" else "Unavailable channel",
                                fontSize = 15.sp, color = ModernBrowseTheme.Text)
                            if (available) choice?.subtitle?.takeIf(String::isNotBlank)?.let {
                                Text(it, fontSize = 12.sp, color = ModernBrowseTheme.Muted)
                            }
                            if (checked) FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                TextButton(enabled = binding.canEdit && position > 0,
                                    onClick = { binding.onMove(id, -1) }, modifier = Modifier.heightIn(min = 48.dp)) { Text("Earlier") }
                                TextButton(enabled = binding.canEdit && position < binding.selectedChannelIds.lastIndex,
                                    onClick = { binding.onMove(id, 1) }, modifier = Modifier.heightIn(min = 48.dp)) { Text("Later") }
                            }
                        }
                    }
                    HorizontalDivider(color = ModernBrowseTheme.Muted.copy(alpha = .15f))
                }
                binding.message?.let { message -> item("message") {
                    Text(message, Modifier.padding(vertical = 12.dp), color = MaterialTheme.colorScheme.error, fontSize = 13.sp)
                } }
            }
            Row(Modifier.fillMaxWidth().background(ModernBrowseTheme.Drawer).padding(horizontal = 16.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Text("${binding.selectedChannelIds.size} channels selected", Modifier.weight(1f),
                    fontSize = 12.sp, color = ModernBrowseTheme.Muted)
                Button(enabled = binding.canEdit && binding.canUseSelection, onClick = binding.onUseSelection,
                    modifier = Modifier.heightIn(min = 48.dp).testTag("phone-home-channel-use-selection")) { Text("Use selection") }
            }
        }
    }
}
