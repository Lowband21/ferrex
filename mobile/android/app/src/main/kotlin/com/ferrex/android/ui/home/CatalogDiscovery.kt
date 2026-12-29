package com.ferrex.android.ui.home

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.connectivity.CatalogShelf
import com.ferrex.connectivity.CatalogTitle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay

internal class CatalogSuggestions(
    val libraries: PersonalLibraries,
    val rows: List<CatalogShelf>,
    val retry: (() -> Unit)?,
    val open: (CatalogTitle) -> Unit,
)

@Composable
internal fun rememberCatalogSuggestions(
    libraries: PersonalLibraries?, query: String?, open: (CatalogTitle) -> Unit,
): CatalogSuggestions? {
    if (libraries == null || !libraries.browser.network.current() ||
        libraries.screen.browseLibraries.none { !it.isPrivate }) return null
    val term = query?.trim()
    if (term != null && (term.isEmpty() || term.toByteArray().size > 256)) return null
    return key(libraries, term) {
        var rows by remember { mutableStateOf(emptyList<CatalogShelf>()) }
        var failed by remember { mutableStateOf(false) }
        var revision by remember { mutableIntStateOf(0) }
        LaunchedEffect(revision) {
            failed = false
            if (term != null) delay(300)
            try {
                rows = libraries.browser.discover(term)
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { rows = emptyList(); failed = true }
        }
        if (!failed && rows.isEmpty()) null else CatalogSuggestions(
            libraries, rows, if (failed) ({ revision++ }) else null, open,
        )
    }
}

@Composable
internal fun SuggestedMedia(suggestions: CatalogSuggestions, focused: (String) -> Unit = {}) {
    val browser = suggestions.libraries.browser
    if (!browser.network.current()) return
    val screen = suggestions.libraries.screen
    val rows = suggestions.rows
    suggestions.retry?.let {
        TextButton(onClick = it) { Text("Retry music and anime") }
        return
    }
    var active by remember(rows) { mutableIntStateOf(0) }
    val row = rows.getOrNull(active) ?: return
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (rows.size == 1) Text(row.label, style = MaterialTheme.typography.titleMedium)
        else Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            rows.forEachIndexed { index, shelf ->
                FilterChip(selected = active == index, label = { Text(shelf.label) }, onClick = { active = index },
                    modifier = Modifier.onFocusChanged { if (it.hasFocus) focused(shelf.key) })
            }
        }
        key(row.key) {
            LazyRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(row.titles, key = { it.target.library + "/" + it.target.item }) { title ->
                    val folder = screen.browseLibraries.firstOrNull { it.id == title.target.library && !it.isPrivate }
                    if (folder != null) {
                        ElevatedCard(onClick = { if (browser.network.current()) suggestions.open(title) },
                            modifier = Modifier.width(228.dp).onFocusChanged {
                                if (it.hasFocus) focused(row.key + "/" + title.target.library + "/" + title.target.item)
                            }) {
                            Row(Modifier.padding(8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                CatalogCover(browser, screen.visit, title, Modifier.size(52.dp))
                                Column(Modifier.weight(1f)) {
                                    Text(title.title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Text(folder.name + " · " + title.kindLabel(), style = MaterialTheme.typography.labelMedium,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
