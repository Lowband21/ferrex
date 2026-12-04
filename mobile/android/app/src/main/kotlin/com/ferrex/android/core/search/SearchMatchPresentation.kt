package com.ferrex.android.core.search

import java.util.Locale

/** Mirrors the server relevance bands without changing returned order. */
enum class SearchResultSection(val label: String) {
    Titles("Title matches"), People("Cast & crew matches"),
    SimilarTitles("Similar titles"), SimilarPeople("Similar cast & crew names"), Other("Other matches");

    companion object {
        fun forMatch(match: GlobalSearchMatch): SearchResultSection = when {
            match.field == "title" -> if (match.tier == "strong_fuzzy") SimilarTitles else Titles
            match.field == "cast" || match.field == "crew" -> if (match.tier == "strong_fuzzy") SimilarPeople else People
            else -> Other
        }
    }
}

internal fun GlobalSearchGroup.resultSection(): SearchResultSection =
    (listOfNotNull(primaryMatch) + episodes.map { it.matched })
        .map(SearchResultSection::forMatch).minByOrNull { it.ordinal } ?: SearchResultSection.Other

private val titleWord = Regex("[\\p{L}\\p{N}]+")

/** Original UTF-16 offsets, with whole numeric tokens and only a final word prefix. */
internal fun titleHighlightRanges(title: String, query: String): List<IntRange> {
    val raw = titleWord.findAll(query).map { it.value.lowercase(Locale.ROOT) }.toList()
    val words = if (raw.size > 1 && raw.first() in setOf("the", "a", "an")) raw.drop(1) else raw
    val spans = titleWord.findAll(title).toList()
    fun matches(word: String, query: String, last: Boolean) = word == query ||
        (last && !query.all(Char::isDigit) && word.startsWith(query))
    if (!words.withIndex().all { (index, word) -> spans.any { matches(it.value.lowercase(Locale.ROOT), word, index == words.lastIndex) } }) return emptyList()
    return spans.mapNotNull { span ->
        val word = span.value.lowercase(Locale.ROOT)
        val queryWord = words.withIndex().firstOrNull { (index, queryWord) -> matches(word, queryWord, index == words.lastIndex) }?.value ?: return@mapNotNull null
        var offset = 0
        var folded = 0
        while (offset < span.value.length && folded < queryWord.length) {
            val codepoint = span.value.codePointAt(offset)
            folded += String(Character.toChars(codepoint)).lowercase(Locale.ROOT).length
            offset += Character.charCount(codepoint)
        }
        span.range.first until span.range.first + offset
    }
}
