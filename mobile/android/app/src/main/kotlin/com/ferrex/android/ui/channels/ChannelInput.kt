package com.ferrex.android.ui.channels

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.remoteFocusRing

/** Browse past a TV field with the remote. Only Select enters text editing.
 * A cancelled keyboard visit cannot mutate the retained draft or search.
 */
@Composable
internal fun ChannelInput(
    value: String, onValueChange: (String) -> Unit, modifier: Modifier,
    label: String, enabled: Boolean = true, placeholder: String? = null,
    singleLine: Boolean = false, maxLines: Int = if (singleLine) 1 else Int.MAX_VALUE,
    isError: Boolean = false, keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    search: Boolean = false, trailingIcon: (@Composable () -> Unit)? = null,
) {
    if (!LocalChannelBackInShell.current) {
        OutlinedTextField(value, onValueChange, modifier, enabled = enabled, label = { Text(label) },
            placeholder = if (placeholder == null) null else ({ Text(placeholder) }), maxLines = maxLines, singleLine = singleLine,
            isError = isError, keyboardOptions = keyboardOptions, trailingIcon = trailingIcon)
        return
    }
    var edit by remember(value, label, enabled) { mutableStateOf<String?>(null) }
    val tint = if (isError) MaterialTheme.colorScheme.error else ChannelPhoneColors.Accent
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        Surface(onClick = { edit = value }, enabled = enabled,
            modifier = Modifier.weight(1f).remoteFocusRing(true), shape = MaterialTheme.shapes.small,
            color = ChannelPhoneColors.Surface, border = BorderStroke(1.dp, if (isError) tint else ChannelPhoneColors.Raised)) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(label, style = MaterialTheme.typography.labelLarge, color = tint)
                if (!search || value.isNotEmpty()) Text(value.ifEmpty { placeholder?.let { "For example, $it" } ?: "Select to edit" },
                    maxLines = maxLines, overflow = TextOverflow.Ellipsis,
                    color = if (value.isEmpty()) ChannelPhoneColors.Muted else ChannelPhoneColors.Text)
            }
        }
        trailingIcon?.invoke()
    }
    val input = edit ?: return
    fun finish() {
        val result = edit ?: return
        edit = null
        onValueChange(result)
    }
    AlertDialog(
        onDismissRequest = { edit = null },
        title = { Text(label) },
        text = {
            val field = remember { FocusRequester() }
            RemoteDialogFocus(true, field)
            OutlinedTextField(input, { edit = it }, Modifier.fillMaxWidth().focusRequester(field)
                .channelFieldNavigation().semantics { contentDescription = label },
                placeholder = if (placeholder == null) null else ({ Text(placeholder) }),
                singleLine = singleLine, maxLines = maxLines,
                keyboardOptions = keyboardOptions.copy(imeAction = if (search) ImeAction.Search else ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { finish() }, onSearch = { finish() }))
        },
        dismissButton = {
            TextButton({ edit = null }, Modifier.remoteFocusRing(true)) { Text("Cancel") }
        },
        confirmButton = {
            TextButton(::finish, Modifier.remoteFocusRing(true)) { Text(if (search) "Search" else "Apply") }
        },
    )
}
