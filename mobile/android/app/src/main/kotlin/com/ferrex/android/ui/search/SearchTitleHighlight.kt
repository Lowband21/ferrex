package com.ferrex.android.ui.search

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontWeight
import com.ferrex.android.core.search.SearchResultRow
import com.ferrex.android.core.search.titleHighlightRanges

internal fun searchTitleHighlight(row: SearchResultRow.Resolved, query: String, color: Color): AnnotatedString =
    AnnotatedString.Builder(row.title).apply {
        if (row.highlightTitle) titleHighlightRanges(row.title, query).forEach { range ->
            addStyle(SpanStyle(color = color, fontWeight = FontWeight.Bold), range.first, range.last + 1)
        }
    }.toAnnotatedString()
