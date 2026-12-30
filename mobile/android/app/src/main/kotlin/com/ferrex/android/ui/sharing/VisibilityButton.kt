package com.ferrex.android.ui.sharing

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.*
import kotlinx.coroutines.launch

internal val LocalSharingSession = staticCompositionLocalOf<SharingSession?> { null }

@Composable
internal fun VisibilityButton(
    target: SharingTarget, title: String, enabled: Boolean,
    visibility: String? = null, changed: () -> Unit = {},
) {
    val session = LocalSharingSession.current ?: return
    var opened by remember(session, target) { mutableStateOf(false) }
    TextButton(onClick = { if (session.current()) opened = true }, enabled = enabled) {
        Text(when (visibility) {
            "private" -> "Visibility · Private"
            "shared" -> "Visibility · Shared"
            "public" -> "Visibility · Public"
            else -> "Visibility"
        })
    }
    if (opened && session.current()) key(session, target) {
        VisibilityDialog(session, target, title, dismiss = { opened = false }) {
            opened = false
            if (target.kind == SharingKind.Collection) session.refreshCollection()
            changed()
        }
    }
}

private fun failure(result: ApiResult<*>) = when ((result as? ApiResult.HttpError)?.code) {
    403 -> "Permission changed. Reload to see your options."
    409 -> "This item changed. Reload before choosing visibility again."
    400 -> "The selection changed. Reload and choose active users."
    else -> "Couldn’t confirm visibility. Reload to check the saved settings."
}

@Composable
internal fun VisibilityDialog(session: SharingSession, target: SharingTarget, title: String,
                             dismiss: () -> Unit, saved: () -> Unit) {
    val scope = rememberCoroutineScope()
    var draft by remember { mutableStateOf<SharingDraft?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var reload by remember { mutableIntStateOf(0) }
    var saving by remember { mutableStateOf(false) }
    var search by remember { mutableStateOf("") }
    fun failed(result: ApiResult<*>) {
        draft = null
        search = ""
        error = failure(result)
    }
    LaunchedEffect(reload) {
        error = null
        when (val result = session.read(target)) {
            is ApiResult.Success -> when {
                !result.data.isOwner -> failed(ApiResult.HttpError(403, "Only the owner can edit"))
                target.kind == SharingKind.Playlist && (target.revision != result.data.revision || result.data.recordListens == null) ->
                    error = "This playlist changed. Reopen it before sharing."
                else -> draft = SharingDraft(result.data)
            }
            else -> failed(result)
        }
    }
    LaunchedEffect(draft?.needsPeople) {
        if (draft?.needsPeople == true) {
            when (val result = session.people()) {
                is ApiResult.Success -> draft = draft?.loaded(result.data)
                else -> failed(result)
            }
        }
    }
    val value = draft
    val command = value?.change()
    AlertDialog(
        onDismissRequest = { if (!saving) dismiss() },
        title = { Text("Visibility") },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(title, style = MaterialTheme.typography.titleMedium)
                when {
                    error != null -> {
                        Text(error.orEmpty(), color = MaterialTheme.colorScheme.error)
                        TextButton({ reload++ }) { Text("Reload") }
                    }
                    value == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    else -> {
                        Column(Modifier.selectableGroup()) {
                            ItemVisibility.entries.forEach { mode ->
                                val enabled = !saving && value.saved.isOwner && (mode != ItemVisibility.Shared || value.saved.canChoose)
                                Row(Modifier.fillMaxWidth().heightIn(min = 56.dp)
                                    .selectable(value.visibility == mode, enabled, Role.RadioButton) {
                                        search = ""
                                        draft = value.choose(mode)
                                    }.padding(vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                    RadioButton(value.visibility == mode, null, enabled = enabled)
                                    Column {
                                        Text(mode.label, style = MaterialTheme.typography.titleSmall)
                                        Text(mode.audience, style = MaterialTheme.typography.bodySmall)
                                    }
                                }
                            }
                        }
                        if (value.saved.isOwner && !value.saved.canChoose) {
                            Text("An administrator must allow sharing with specific users before you can choose people.")
                        }
                        if (target.kind != SharingKind.Collection && value.progress != null && value.visibility != ItemVisibility.Private) {
                            val playlist = target.kind == SharingKind.Playlist
                            Text(if (playlist) "Playlist progress" else "Channel progress", style = MaterialTheme.typography.titleSmall)
                            val editable = value.saved.isOwner && !saving
                            Column(Modifier.selectableGroup()) {
                                ChannelProgress.entries.forEach { mode ->
                                    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp)
                                        .selectable(value.progress == mode, editable, Role.RadioButton) {
                                            draft = value.copy(progress = mode)
                                        }.padding(vertical = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                        RadioButton(value.progress == mode, null, enabled = editable)
                                        Column {
                                            Text(mode.label, style = MaterialTheme.typography.titleSmall)
                                            Text(if (!playlist) mode.explanation else if (mode == ChannelProgress.Shared)
                                                "One saved place. Everyone listening can control playback."
                                                else "The first listener controls playback. Guests keep their own place and can listen separately.", style = MaterialTheme.typography.bodySmall)
                                        }
                                    }
                                }
                            }
                            if (!playlist) Text("Titles that use library history update each viewer’s own record. Independent titles leave it unchanged.", style = MaterialTheme.typography.bodySmall)
                            if (value.saved.visibility != ItemVisibility.Private &&
                                (value.saved.progress != value.progress || value.recordListens != value.saved.recordListens)
                            ) Text(if (playlist) "Changing progress or history ends the group. Saved places are kept." else
                                "Changing progress ends the current group. Saved places are kept.", style = MaterialTheme.typography.bodyMedium)
                        }
                        if (target.kind == SharingKind.Playlist) {
                            val editable = value.saved.isOwner && !saving
                            if (value.visibility == ItemVisibility.Public) value.musicAssistant?.let { included ->
                                Row(Modifier.fillMaxWidth().toggleable(included, enabled = editable, role = Role.Switch) {
                                    draft = value.copy(musicAssistant = it)
                                }, verticalAlignment = Alignment.CenterVertically) {
                                    Text("Include in Music Assistant", Modifier.weight(1f))
                                    Switch(included, null, enabled = editable)
                                }
                                Text("Anyone using a Music Assistant key for this library can see the name and current songs, including smart selections. They can keep copies after you turn this off.",
                                    style = MaterialTheme.typography.bodySmall)
                            }
                            value.recordListens?.let { record ->
                                    Row(Modifier.fillMaxWidth().toggleable(record, enabled = editable, role = Role.Switch) {
                                        draft = value.copy(recordListens = it)
                                    }, verticalAlignment = Alignment.CenterVertically) {
                                        Text(if (record) "Library history" else "Independent history", Modifier.weight(1f))
                                        Switch(record, null, enabled = editable)
                                    }
                                    Text("Independent keeps your place without adding plays to library history.",
                                        style = MaterialTheme.typography.bodySmall)
                            }
                        }
                        if (value.needsPeople) {
                            val people = value.people
                            when {
                                people == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
                                people.isEmpty() -> Text("No other active users on this server.")
                                else -> {
                                    Text("${value.selected.size} selected", style = MaterialTheme.typography.titleSmall)
                                    OutlinedTextField(search, { search = it }, label = { Text("Find a user") },
                                        enabled = !saving, singleLine = true, modifier = Modifier.fillMaxWidth())
                                    val rows = people.filter { it.displayName.contains(search.trim(), ignoreCase = true) ||
                                        it.username.contains(search.trim(), ignoreCase = true) }
                                    if (rows.isEmpty()) Text("No matching users")
                                    rows.forEach { person ->
                                        val checked = person.id in value.selected
                                        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                                            .toggleable(checked, enabled = !saving, role = Role.Checkbox) {
                                                draft = draft?.toggle(person.id)
                                            }, verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                            Checkbox(checked, null, enabled = !saving)
                                            Column {
                                                Text(person.displayName)
                                                Text("@${person.username}", style = MaterialTheme.typography.bodySmall)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Text(if (target.kind == SharingKind.Channel)
                            "Viewers need access to the libraries and live collections in this channel."
                            else if (target.kind == SharingKind.Playlist) "Everyone needs this Music library. Only you can edit the playlist."
                            else "Each viewer keeps their own library access and watch progress.",
                            style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        },
        dismissButton = { TextButton(dismiss, enabled = !saving) { Text("Close") } },
        confirmButton = {
            TextButton({
                if (command != null && !saving) {
                    saving = true
                    scope.launch {
                        when (val result = session.save(target, command)) {
                            is ApiResult.Success -> saved()
                            else -> failed(result)
                        }
                        saving = false
                    }
                }
            }, enabled = !saving && command != null) { Text(if (saving) "Saving…" else "Save visibility") }
        },
    )
}
