package com.ferrex.android.ui.channels

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*

/** Edits stay with the review, never in a navigation argument or a new playback queue. */
internal class PhoneEpisodeActions(
    val navigate: ((EditingEpisodes?) -> EditingEpisodes?) -> Unit,
    val preview: (QualifiedEpisodes?, IncludedEpisodes?) -> Unit,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneEpisodeEditor(editor: EditingEpisodes, series: QualifiedEpisodes?, actions: PhoneEpisodeActions) {
    val list = rememberLazyListState()
    val back = { actions.navigate { null } }
    BackHandler(onBack = back)
    val next = editor.proposal()
    ChannelActionList(list, actions = {
        Column(Modifier.padding(vertical = 10.dp)) {
            if (series != null) ChannelAuthoringActions("Preview choices", !editor.pending,
                back, { actions.preview(series, editor.choice) }, cancelLabel = "Cancel")
            else ChannelButton("Back to preview", onClick = back)
        }
    }) {
        item("episode-title") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Included episodes", color = ChannelPhoneColors.Accent, style = MaterialTheme.typography.labelLarge)
                ChannelHeading(series?.title ?: "Preview changed")
                Text(if (series == null) "Refresh the preview to check this series."
                    else "This applies wherever this series uses separate channel progress, including in collections.",
                    color = ChannelPhoneColors.Muted)
            }
        }
        if (series == null) return@ChannelActionList
        item("select") {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Enter a season for all its episodes. Add First for just one episode, or First and Last for a range.")
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    NumberField("Season", editor.season) { value -> actions.navigate { it?.copy(season = value) } }
                    NumberField("First", editor.first) { value -> actions.navigate { it?.copy(first = value) } }
                    NumberField("Last", editor.last) { value -> actions.navigate { it?.copy(last = value) } }
                }
                if (editor.pending && next == null) {
                    Text(if (editor.range == null) "Enter numbers from 0 to 65535. Last must be at least First."
                        else "Already included, or the list has reached its limit.", color = MaterialTheme.colorScheme.error)
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    ChannelButton(if (editor.choice == IncludedEpisodes.All) "Use this selection" else "Add to selection", next != null) {
                        actions.navigate { current -> current?.proposal()?.let { current.apply(it) } ?: current }
                    }
                    if (editor.pending) ChannelTextButton({ actions.navigate { it?.apply(it.choice) } }) { Text("Clear fields") }
                }
                HorizontalDivider()
                Text(when {
                    editor.choice == IncludedEpisodes.All -> "All episodes included"
                    editor.windows.isEmpty() -> "No episodes selected. This series will be skipped."
                    else -> "Your selection"
                }, style = MaterialTheme.typography.titleMedium)
                if (editor.choice != IncludedEpisodes.All) ChannelTextButton({ actions.navigate { it?.apply(IncludedEpisodes.All) } }) {
                    Text("Include all episodes")
                }
            }
        }
        itemsIndexed(editor.windows) { index, window ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(window.label(), Modifier.weight(1f))
                ChannelTextButton({
                    actions.navigate { current ->
                        if (current?.windows?.getOrNull(index) == window)
                            current.copy(choice = IncludedEpisodes.Only(current.windows.filterIndexed { i, _ -> i != index }))
                        else current
                    }
                }) { Text("Remove") }
            }
        }
    }
}

@Composable
private fun NumberField(label: String, input: String, change: (String) -> Unit) {
    ChannelInput(input, change, Modifier.width(110.dp), label = label, singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
}
