package com.ferrex.android.tv.ui.channels

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.ChannelDirectoryReadModel
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.channels.GuideFilters
import com.ferrex.android.ui.channels.channelFieldNavigation

/** Open the TV keyboard only on request. Back preserves the previous search. */
@Composable
internal fun TvGuideSearch(filters: GuideFilters, directory: ChannelDirectoryReadModel, onClose: () -> Unit, onApply: (String) -> Unit) {
    var query by remember { mutableStateOf(filters.search) }
    val input = remember { FocusRequester() }
    val allowed = LocalTvFocusAllowed.current
    val count = filters.rows(directory, query).size
    fun submit() = onApply(query.trim())
    BackHandler(enabled = allowed, onBack = onClose)
    LaunchedEffect(allowed) { if (allowed) input.requestFocus() }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        OutlinedTextField(
            value = query, onValueChange = { query = it }, singleLine = true,
            label = { Text("Find a channel or programme") },
            modifier = Modifier.fillMaxWidth().focusRequester(input).channelFieldNavigation(),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { submit() }),
        )
        TvCompactText(if (count == 1) "1 match in ${filters.selected.label}" else "$count matches in ${filters.selected.label}")
        TvButtonRow(listOf(
            TvButtonAction("apply", "Show results", TvActionRole.Primary, onSelect = ::submit),
            TvButtonAction("cancel", "Cancel", TvActionRole.Back, onSelect = onClose),
        ), surfaceKey = "channel-search", compact = true)
    }
}
