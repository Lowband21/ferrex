package com.ferrex.android.ui.library

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.mapSaver
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.browse.BrowseDraftInputIntent
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseFilterField
import com.ferrex.android.core.browse.BrowseInputField
import com.ferrex.android.core.browse.BrowseSortDirection
import com.ferrex.android.core.browse.BrowseWatchChoice
import com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.FerrexDesignTokens

private val EditorLine = Color(0xFF294049)
private val EditorField = Color(0xC6102129)
private fun editorScopeKey(state: LibraryBrowseControlsState) = state.collection?.let {
    "collection:${it.collectionId}:${it.mediaType?.routeValue ?: "catalog"}"
} ?: state.library?.id
private enum class FilterGroup(val title: String, val field: BrowseFilterField) {
    ContentRatings("Parental rating", BrowseFilterField.ContentRatings),
    Genres("Genres", BrowseFilterField.Genres), Year("Year", BrowseFilterField.Year),
    Rating("Rating", BrowseFilterField.Rating), Resolution("Resolution", BrowseFilterField.Resolution),
    Watch("Watch status", BrowseFilterField.WatchStatus), Search("Title or overview", BrowseFilterField.Search),
}

private fun BrowseInputField.group() = when (this) {
    BrowseInputField.YearMin, BrowseInputField.YearMax -> FilterGroup.Year
    BrowseInputField.RatingMin, BrowseInputField.RatingMax -> FilterGroup.Rating
    BrowseInputField.ResolutionMin, BrowseInputField.ResolutionMax -> FilterGroup.Resolution
    BrowseInputField.RecentDays -> FilterGroup.Watch
    BrowseInputField.Search -> FilterGroup.Search
}

private class EditorInputFocus(
    val restore: BrowseInputField?,
    val values: SnapshotStateMap<BrowseInputField, TextFieldValue>,
    val onFocused: (BrowseInputField) -> Unit,
    val clear: () -> Unit,
)

private val EditorInputValuesSaver = mapSaver<SnapshotStateMap<BrowseInputField, TextFieldValue>>(
    save = { values -> values.entries.associate { (field, value) ->
        field.name to with(TextFieldValue.Saver) { save(value) }
    } },
    restore = { saved -> mutableStateMapOf<BrowseInputField, TextFieldValue>().apply {
        saved.forEach { (name, value) ->
            val field = BrowseInputField.entries.firstOrNull { it.name == name }
            if (field != null && value != null) TextFieldValue.Saver.restore(value)?.let { put(field, it) }
        }
    } },
)

/** Controlled content only. The root owns modal/Back, B background, validation and request lifetime. */
@Composable
internal fun PhoneBrowseQueryEditor(
    state: LibraryBrowseControlsState,
    callbacks: LibraryBrowseControlsCallbacks,
    modifier: Modifier = Modifier,
) {
    val focusManager = LocalFocusManager.current
    val library = state.library
    val collection = state.collection
    var expanded by rememberSaveable(editorScopeKey(state)) { mutableStateOf<FilterGroup?>(null) }
    var activeInput by rememberSaveable(editorScopeKey(state)) { mutableStateOf<BrowseInputField?>(null) }
    var restoreInput by remember(editorScopeKey(state)) { mutableStateOf(activeInput) }
    // Lazy fields may leave composition while a changed viewport restores their group.
    // Keep the full value/selection with this editor, alongside its logical focus target.
    val inputValues = rememberSaveable(editorScopeKey(state), saver = EditorInputValuesSaver) {
        mutableStateMapOf<BrowseInputField, TextFieldValue>()
    }
    val listState = rememberLazyListState()
    val inputFocus = EditorInputFocus(restoreInput, inputValues, { field ->
        activeInput = field
        restoreInput = null
    }, {
        activeInput = null
        restoreInput = null
        focusManager.clearFocus()
    })
    // Restore the logical input before asking its lazily composed node for focus.
    LaunchedEffect(restoreInput) {
        restoreInput?.let { field -> listState.scrollToItem(1 + FilterGroup.entries.indexOf(field.group())) }
    }
    BoxWithConstraints(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing.union(WindowInsets.ime))) {
        val shortWindow = maxHeight < 300.dp
        // Match Account/Home management's bounded form width without reducing safe height.
        Column(Modifier.align(Alignment.TopCenter).widthIn(max = 800.dp)
            .fillMaxSize().testTag("phone-browse-query-editor")) {
            Row(Modifier.fillMaxWidth().background(ModernBrowseTheme.Canvas.copy(alpha = .93f)), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(48.dp).clickable(role = Role.Button, onClick = callbacks.onCancel)
                    .semantics { contentDescription = "Cancel sort and filter" }, contentAlignment = Alignment.Center) {
                    BrowseIcon("back", tint = ModernBrowseTheme.Text)
                }
                Text("Sort & filter", modifier = Modifier.weight(1f), color = ModernBrowseTheme.Text, fontSize = 20.sp,
                    lineHeight = 28.sp, fontWeight = FontWeight.SemiBold)
                if (shortWindow) EditorButton(if (state.loading) "Applying…" else "Apply", callbacks.onApply,
                    Modifier.padding(end = 12.dp).testTag("phone-browse-query-apply"), enabled = state.canApply, primary = true)
            }
            if (shortWindow) EditorErrors(state, Modifier.fillMaxWidth()
                .background(ModernBrowseTheme.Canvas.copy(alpha = .93f)).padding(horizontal = 16.dp))
            PhonePageColumn(Modifier.weight(1f).fillMaxWidth(), state = listState,
                contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 16.dp, vertical = 16.dp)) {
                item("library") {
                    val scopeLabel = if (collection != null) listOf(collection.title, when (collection.mediaType) {
                        BrowseMediaType.Movie -> "Movies"
                        BrowseMediaType.Series -> "Series"
                        null -> "Movies & series"
                        else -> "Unsupported collection view"
                    }).joinToString(" · ") else listOfNotNull(library?.name, library?.kind?.name?.takeUnless {
                        library.name.trim().equals(it, ignoreCase = true)
                    }).joinToString(" · ")
                    Text(scopeLabel, color = ModernBrowseTheme.Muted, fontSize = 13.sp, lineHeight = 18.sp)
                    Spacer(Modifier.height(16.dp))
                    SortControls(state, callbacks, inputFocus.clear)
                    Spacer(Modifier.height(10.dp))
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text("Filters", Modifier.weight(1f), color = ModernBrowseTheme.Text, fontSize = 15.sp,
                            lineHeight = 21.sp, fontWeight = FontWeight.SemiBold)
                        Box(Modifier.heightIn(min = 48.dp).clickable(role = Role.Button, onClick = { inputFocus.clear(); callbacks.onClearFilters() })
                            .padding(horizontal = 8.dp), contentAlignment = Alignment.Center) {
                            Text("Clear filters", color = ModernBrowseTheme.Teal, fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight(550))
                        }
                    }
                }
                FilterGroup.entries.forEach { group ->
                    item(group.name) {
                        val reason = state.unsupportedFilterReasons[group.field]
                        Column {
                            HorizontalDivider(color = EditorLine)
                            Row(Modifier.fillMaxWidth().heightIn(min = 56.dp)
                                .clickable(role = Role.Button) { inputFocus.clear(); expanded = if (expanded == group) null else group }
                                .semantics { contentDescription = "${group.title}, ${reason ?: group.summary(state)}, ${if (expanded == group) "expanded" else "collapsed"}" }
                                .padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(group.title, color = ModernBrowseTheme.Text, fontSize = 15.sp, lineHeight = 21.sp, fontWeight = FontWeight(550))
                                    Text(reason ?: group.summary(state), color = ModernBrowseTheme.Muted, fontSize = 12.sp, lineHeight = 18.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                }
                                BrowseIcon("down", Modifier.padding(start = 12.dp).graphicsLayer { rotationZ = if (expanded == group) 180f else -90f }, size = 18.dp, tint = ModernBrowseTheme.Muted)
                            }
                            if (expanded == group) {
                                Spacer(Modifier.height(8.dp))
                                FilterContent(group, state, callbacks, enabled = reason == null, inputFocus = inputFocus)
                                Spacer(Modifier.height(16.dp))
                            }
                        }
                    }
                }
            }
            if (!shortWindow) {
                HorizontalDivider(color = EditorLine)
                Column(Modifier.fillMaxWidth().background(ModernBrowseTheme.Drawer).padding(horizontal = 16.dp)) {
                    EditorErrors(state)
                    Row(Modifier.fillMaxWidth().padding(top = 12.dp, bottom = 16.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        EditorButton("Cancel", callbacks.onCancel, Modifier.widthIn(min = 105.dp).testTag("phone-browse-query-cancel"))
                        Spacer(Modifier.weight(1f))
                        EditorButton(if (state.loading) "Applying…" else "Apply", callbacks.onApply,
                            Modifier.widthIn(min = 140.dp).testTag("phone-browse-query-apply"), enabled = state.canApply, primary = true)
                    }
                }
            }
        }
    }
}

@Composable
private fun EditorErrors(state: LibraryBrowseControlsState, modifier: Modifier = Modifier) {
    val errors = listOfNotNull(state.error, state.draftError?.takeIf { it !in state.inputErrors.values }).distinct()
    if (errors.isNotEmpty()) Column(modifier) {
        errors.forEach { Text(it, Modifier.padding(vertical = 8.dp), color = FerrexDesignTokens.Palette.Error, fontSize = 12.sp, lineHeight = 18.sp) }
    }
}

@Composable
private fun SortControls(state: LibraryBrowseControlsState, callbacks: LibraryBrowseControlsCallbacks, clearInputFocus: () -> Unit) {
    var open by rememberSaveable(editorScopeKey(state)) { mutableStateOf(false) }
    Box {
        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).background(EditorField, RoundedCornerShape(4.dp))
            .border(1.dp, EditorLine, RoundedCornerShape(4.dp)).clickable(role = Role.Button) { clearInputFocus(); open = true }
            .padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Sort by", color = ModernBrowseTheme.Muted, fontSize = 12.sp, lineHeight = 18.sp)
                Text(state.draft.sort.phoneLabel(), color = ModernBrowseTheme.Text, fontSize = 15.sp, lineHeight = 21.sp, fontWeight = FontWeight(550))
            }
            Text("⌄", color = ModernBrowseTheme.Muted, fontSize = 18.sp)
        }
        DropdownMenu(open, onDismissRequest = { open = false }, modifier = Modifier.heightIn(max = 360.dp).background(ModernBrowseTheme.Drawer)) {
            PhoneBrowseSortFields.filter { state.collection?.sortVisible(it) ?: (state.library?.kind?.let(it::visibleFor) == true) }.forEach { field ->
                val reason = state.unsupportedSortReasons[field]
                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .clickable(enabled = reason == null, role = Role.RadioButton) {
                        callbacks.onDraftChange(state.draft.withSelectedSort(field)); open = false
                    }.semantics { selected = state.draft.sort == field }.padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(field.phoneLabel(), color = if (reason == null) ModernBrowseTheme.Text else ModernBrowseTheme.Muted, fontSize = 14.sp, lineHeight = 20.sp)
                        if (reason != null) Text(reason, color = ModernBrowseTheme.Muted, fontSize = 12.sp, lineHeight = 18.sp)
                    }
                    if (state.draft.sort == field) Text("✓", Modifier.padding(start = 12.dp), color = ModernBrowseTheme.Teal)
                }
            }
        }
    }
    Column(Modifier.fillMaxWidth().padding(top = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        BrowseSortDirection.entries.sortedBy { it != state.draft.sort.defaultDirection }.forEach { direction ->
            EditorButton(state.draft.sort.directionSummary(direction),
                { clearInputFocus(); callbacks.onDraftChange(state.draft.copy(direction = direction)) }, Modifier.fillMaxWidth(),
                enabled = state.draft.sort in state.allowedSortFields, selected = state.draft.direction == direction)
        }
    }
    state.unsupportedSortReasons[state.draft.sort]?.let { Text(it, color = ModernBrowseTheme.Muted, fontSize = 12.sp, lineHeight = 18.sp) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FilterContent(group: FilterGroup, state: LibraryBrowseControlsState, callbacks: LibraryBrowseControlsCallbacks,
    enabled: Boolean, inputFocus: EditorInputFocus) {
    when (group) {
        FilterGroup.ContentRatings -> FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            state.ratingChoices.forEach { label ->
                EditorButton(label, { callbacks.onDraftChange(state.draft.toggleContentRating(label)) },
                    enabled = enabled, selected = label in state.draft.contentRatings)
            }
        }
        FilterGroup.Genres -> FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            state.genreChoices.forEach { genre ->
                val selected = genre.queryName in state.draft.genres
                EditorButton(genre.apiName, { callbacks.onDraftChange(state.draft.copy(genres =
                    if (selected) state.draft.genres - genre.queryName else state.draft.genres + genre.queryName)) },
                    enabled = enabled, selected = selected)
            }
            state.draft.genres.filter { name -> state.genreChoices.none { it.queryName == name } }.forEach { name ->
                EditorButton("$name ×", { callbacks.onDraftChange(state.draft.copy(genres = state.draft.genres - name)) }, enabled = enabled, selected = true)
            }
        }
        FilterGroup.Year -> RangeFields(state, callbacks, BrowseInputField.YearMin, BrowseInputField.YearMax, enabled, inputFocus)
        FilterGroup.Rating -> {
            RangeFields(state, callbacks, BrowseInputField.RatingMin, BrowseInputField.RatingMax, enabled, inputFocus, KeyboardType.Decimal)
            Helper("Rating from 0.0 to 10.0")
        }
        FilterGroup.Resolution -> {
            RangeFields(state, callbacks, BrowseInputField.ResolutionMin, BrowseInputField.ResolutionMax, enabled, inputFocus)
            Helper(when {
                state.collection?.mediaType == BrowseMediaType.Series || (state.collection == null && state.library?.kind == LibraryKind.Series) -> "Maximum episode-file height, in pixels"
                state.collection != null && state.collection.mediaType == null -> "Movie video height or maximum episode-file height, in pixels"
                else -> "Video height, in pixels"
            })
        }
        FilterGroup.Watch -> {
            Column {
                BrowseWatchChoice.entries.forEach { choice ->
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(enabled = enabled, role = Role.RadioButton) {
                        inputFocus.clear()
                        callbacks.onInput(BrowseDraftInputIntent.Watch(choice))
                    }.semantics { selected = state.inputs.watch == choice }, verticalAlignment = Alignment.CenterVertically) {
                        Text(if (state.inputs.watch == choice) "●" else "○", Modifier.padding(end = 12.dp), color = ModernBrowseTheme.Teal, fontSize = 18.sp)
                        Text(choice.label(), color = ModernBrowseTheme.Text, fontSize = 14.sp, lineHeight = 20.sp)
                    }
                }
                if (state.inputs.watch == BrowseWatchChoice.RecentlyWatched) {
                    InputField(state, callbacks, BrowseInputField.RecentDays, "Days", enabled = enabled, keyboardType = KeyboardType.Number, inputFocus = inputFocus)
                    InputErrors(state, listOf(BrowseInputField.RecentDays))
                }
            }
        }
        FilterGroup.Search -> {
            InputField(state, callbacks, BrowseInputField.Search, "Title or overview", enabled = enabled, keyboardType = KeyboardType.Text, inputFocus = inputFocus)
            InputErrors(state, listOf(BrowseInputField.Search))
        }
    }
}

@Composable
private fun RangeFields(state: LibraryBrowseControlsState, callbacks: LibraryBrowseControlsCallbacks,
    from: BrowseInputField, to: BrowseInputField, enabled: Boolean, inputFocus: EditorInputFocus, keyboardType: KeyboardType = KeyboardType.Number) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        InputField(state, callbacks, from, "From", Modifier.weight(1f), enabled, keyboardType, inputFocus)
        InputField(state, callbacks, to, "To", Modifier.weight(1f), enabled, keyboardType, inputFocus)
    }
    InputErrors(state, listOf(from, to))
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun InputField(state: LibraryBrowseControlsState, callbacks: LibraryBrowseControlsCallbacks,
    field: BrowseInputField, label: String, modifier: Modifier = Modifier, enabled: Boolean, keyboardType: KeyboardType,
    inputFocus: EditorInputFocus) {
    val bringIntoView = remember { BringIntoViewRequester() }
    val requester = remember { FocusRequester() }
    var focused by remember { mutableStateOf(false) }
    // Feed the IME synchronously. The owner's StateFlow may publish after another key event;
    // echoing its previous String would reset the selection and reorder rapid input.
    val input = inputFocus.values[field] ?: TextFieldValue(state.inputs.value(field))
    val external = state.inputs.value(field)
    LaunchedEffect(external, focused) {
        if (!focused && external != input.text) inputFocus.values[field] = TextFieldValue(external, TextRange(external.length))
    }
    val imeBottom = WindowInsets.ime.getBottom(LocalDensity.current)
    val orientation = LocalConfiguration.current.orientation
    LaunchedEffect(focused, imeBottom, orientation) {
        if (focused) bringIntoView.bringIntoView()
    }
    LaunchedEffect(inputFocus.restore, enabled) {
        if (enabled && inputFocus.restore == field) requester.requestFocus()
    }
    OutlinedTextField(value = input, onValueChange = { value ->
        inputFocus.values[field] = value
        callbacks.onInput(BrowseDraftInputIntent.Text(field, value.text))
    },
        modifier = modifier.fillMaxWidth().heightIn(min = 56.dp).bringIntoViewRequester(bringIntoView).focusRequester(requester)
            .onFocusChanged { focused = it.isFocused; if (it.isFocused) inputFocus.onFocused(field) }
            .testTag("phone-browse-field-${field.name}"),
        label = { Text(label, fontSize = 12.sp) }, singleLine = true, enabled = enabled,
        isError = field in state.inputErrors, keyboardOptions = KeyboardOptions(keyboardType = keyboardType),
        textStyle = MaterialTheme.typography.bodyMedium.copy(fontSize = 15.sp, lineHeight = 21.sp),
        colors = OutlinedTextFieldDefaults.colors(focusedTextColor = ModernBrowseTheme.Text, unfocusedTextColor = ModernBrowseTheme.Text,
            disabledTextColor = ModernBrowseTheme.Muted, focusedBorderColor = ModernBrowseTheme.Teal, unfocusedBorderColor = EditorLine,
            focusedContainerColor = EditorField, unfocusedContainerColor = EditorField, disabledContainerColor = EditorField,
            focusedLabelColor = ModernBrowseTheme.Teal, unfocusedLabelColor = ModernBrowseTheme.Muted))
}

@Composable
private fun InputErrors(state: LibraryBrowseControlsState, fields: List<BrowseInputField>) {
    fields.mapNotNull(state.inputErrors::get).distinct().forEach {
        Text(it, Modifier.padding(top = 8.dp), color = FerrexDesignTokens.Palette.Error, fontSize = 12.sp, lineHeight = 18.sp)
    }
}

@Composable
private fun Helper(text: String) { Text(text, Modifier.padding(top = 4.dp), color = ModernBrowseTheme.Muted, fontSize = 12.sp, lineHeight = 18.sp) }

/** At least 48dp input target, compact 40dp visible surface; text can grow naturally. */
@Composable
private fun EditorButton(label: String, onClick: () -> Unit, modifier: Modifier = Modifier,
    enabled: Boolean = true, selected: Boolean? = null, primary: Boolean = false) {
    val isSelected = selected
    val fill = if (enabled && (primary || isSelected == true)) ModernBrowseTheme.Teal else EditorField
    Box(modifier.heightIn(min = 48.dp).clickable(enabled = enabled, role = Role.Button, onClick = onClick)
        .semantics { if (isSelected != null) this.selected = isSelected }.padding(vertical = 4.dp), contentAlignment = Alignment.Center, propagateMinConstraints = true) {
        Box(Modifier.heightIn(min = 40.dp).background(fill, RoundedCornerShape(4.dp))
            .border(1.dp, if (isSelected == true) ModernBrowseTheme.Teal else EditorLine, RoundedCornerShape(4.dp))
            .padding(horizontal = 12.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
            Text(label, color = if (!enabled) ModernBrowseTheme.Muted.copy(alpha = .6f) else if (primary || isSelected == true) ModernBrowseTheme.Canvas else ModernBrowseTheme.Teal,
                fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight(550))
        }
    }
}

private fun BrowseWatchChoice.label() = when (this) {
    BrowseWatchChoice.Any -> "Any"
    BrowseWatchChoice.Unwatched -> "Unwatched"
    BrowseWatchChoice.InProgress -> "In progress"
    BrowseWatchChoice.Completed -> "Completed"
    BrowseWatchChoice.RecentlyWatched -> "Recently watched"
}

private fun FilterGroup.summary(state: LibraryBrowseControlsState): String {
    val input = state.inputs
    fun range(from: BrowseInputField, to: BrowseInputField): String = when {
        from in state.inputErrors || to in state.inputErrors -> "Finish range"
        input.value(from).isBlank() && input.value(to).isBlank() -> "Any"
        else -> "${input.value(from)}–${input.value(to)}"
    }
    return when (this) {
        FilterGroup.ContentRatings -> state.draft.contentRatings.joinToString(" · ").ifBlank { "Any" }
        FilterGroup.Genres -> if (state.draft.genres.isEmpty()) "Any" else "${state.draft.genres.size} selected"
        FilterGroup.Year -> range(BrowseInputField.YearMin, BrowseInputField.YearMax)
        FilterGroup.Rating -> range(BrowseInputField.RatingMin, BrowseInputField.RatingMax)
        FilterGroup.Resolution -> range(BrowseInputField.ResolutionMin, BrowseInputField.ResolutionMax).let { if (it == "Any") "Any vertical resolution" else it }
        FilterGroup.Watch -> if (input.watch == BrowseWatchChoice.RecentlyWatched)
            if (BrowseInputField.RecentDays in state.inputErrors) "Enter recent days" else "Within ${input.recentDays} days"
            else input.watch.label()
        FilterGroup.Search -> if (BrowseInputField.Search in state.inputErrors) "Check search text" else input.search.ifBlank { "Any text" }
    }
}
