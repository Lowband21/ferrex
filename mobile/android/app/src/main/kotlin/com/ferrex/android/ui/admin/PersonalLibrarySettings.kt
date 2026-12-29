package com.ferrex.android.ui.admin

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.android.ui.home.LibraryPageButtons
import com.ferrex.android.ui.home.LibraryTypeChoice
import com.ferrex.android.ui.home.PersonalLibraries
import com.ferrex.presentation.core.CatalogRoute

/** The selected server paths are only meaningful in the current verified
 * session. Unlike ordinary drafts, they never enter SavedStateHandle. */
internal class PersonalLibraryDraft {
    var choice by mutableStateOf<LibraryTypeChoice?>(null)
    val selected get() = choice != null
    var name by mutableStateOf("")
    val folders = mutableStateListOf<String>()

    fun clear() {
        choice = null
        name = ""
        folders.clear()
    }
}

@Composable
internal fun LibraryTypeField(selected: LibraryTypeChoice, enabled: Boolean, options: List<LibraryTypeChoice>, choose: (LibraryTypeChoice) -> Unit) {
    Text("Library type", style = MaterialTheme.typography.titleMedium)
    Column(Modifier.fillMaxWidth().selectableGroup()) {
        options.forEach { type ->
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(
                    selected = selected == type, enabled = enabled, role = Role.RadioButton,
                    onClick = { if (selected != type) choose(type) },
                ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                RadioButton(selected == type, onClick = null, enabled = enabled)
                Text(type.label)
            }
        }
    }
}

@Composable
internal fun PersonalFolderFields(libraries: PersonalLibraries, draft: PersonalLibraryDraft) {
    val state = libraries.screen
    val folders = draft.folders
    val ready = !state.busy
    val send: (CatalogCommand) -> Unit = { libraries.send(state.visit, it) }
    Text(if (draft.choice == LibraryTypeChoice.PersonalVideos)
        "Only you can see this library until you grant access. Ferrex reads the original files in place."
        else "Uses the standard library access rules. Ferrex reads the original files in place.")
    if (!ready) LinearProgressIndicator(Modifier.fillMaxWidth())
    folders.toList().forEach { path ->
        TextButton(onClick = { folders.remove(path) }) { Text("Remove $path") }
    }
    Text("Server folders /" + state.parent, modifier = Modifier.padding(top = 20.dp),
        style = MaterialTheme.typography.titleMedium)
    if (state.parent.isNotEmpty()) TextButton(enabled = ready,
        onClick = { send(CatalogCommand.Folders(state.parent.substringBeforeLast('/', ""))) }) { Text("Up one folder") }
    if (ready && state.sources.isEmpty()) Text("No folders here. Go up to select this folder.")
    state.sources.forEach { folder ->
        val path = listOf(state.parent, folder.name).filter(String::isNotEmpty).joinToString("/")
        ListItem(headlineContent = { Text(folder.name) },
            supportingContent = { if (!folder.selectable) Text("Contains another library") },
            trailingContent = {
                if (folder.selectable) TextButton(enabled = ready, onClick = {
                    if (!folders.remove(path)) folders.add(path)
                }) { Text(if (path in folders) "Remove" else "Choose") }
            },
            modifier = Modifier.clickable(enabled = ready) { send(CatalogCommand.Folders(path)) })
    }

    LibraryPageButtons(libraries)
}

/** Reuse the account route's header, Back, Refresh and scrolling. The
 * selection and the search text belong only to this live settings visit. */
internal fun LazyListScope.personalLibrarySettings(libraries: PersonalLibraries, refreshing: Boolean) {
    val state = libraries.screen
    val folder = state.selected?.takeIf { it in state.managed } ?: return
    val ready = !state.busy && !refreshing
    val send: (CatalogCommand) -> Unit = { libraries.send(state.visit, it) }
    item {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(folder.name, style = MaterialTheme.typography.titleLarge)
            Text(LibraryTypeChoice.PersonalVideos.label)
        }
    }
    if (state.visit.route !is CatalogRoute.Sharing) {
        if (state.controls?.scan == true) item {
            Button(enabled = ready, onClick = { send(CatalogCommand.Scan) }) { Text("Scan folders") }
        }
        item {
            OutlinedButton(enabled = ready, onClick = { send(CatalogCommand.Go(CatalogRoute.Sharing(folder.id))) }) {
                Text("Manage access")
            }
        }
        return
    }
    item {
        var name by remember(libraries, folder.id) { mutableStateOf(state.query) }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Share with a server account. Other library restrictions still apply.")
            OutlinedTextField(name, { name = it }, label = { Text("Exact username") },
                singleLine = true, modifier = Modifier.fillMaxWidth())
            TextButton(enabled = ready, onClick = { send(CatalogCommand.Find(name.trim())) }) {
                Text(if (name.isBlank()) "List accounts" else "Find account")
            }
        }
    }
    if (ready && state.people.isEmpty()) item { Text("No accounts found.") }
    items(state.people) { account ->
        ListItem(headlineContent = { Text(account.username) },
            supportingContent = { Text(when {
                !account.eligible -> "Restricted by server policy"
                account.shared -> "Has access"
                else -> "No access"
            }) },
            trailingContent = {
                OutlinedButton(enabled = ready && (account.eligible || account.shared),
                    onClick = { send(CatalogCommand.Share(account)) }) {
                    Text(if (account.shared) "Revoke" else "Grant")
                }
            })
    }
    item { LibraryPageButtons(libraries) }
}
