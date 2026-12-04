package com.ferrex.android.core.search

import java.util.Locale
import java.text.Normalizer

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

private val titleWord = Regex("[\\p{L}\\p{N}][\\p{L}\\p{N}\\p{M}]*")

private fun combiningMark(codepoint: Int): Boolean = Character.getType(codepoint) in setOf(
    Character.NON_SPACING_MARK.toInt(), Character.COMBINING_SPACING_MARK.toInt(), Character.ENCLOSING_MARK.toInt(),
)

/** Keep non-Latin marks: e.g. カ and ガ are different titles. */
private fun foldedTitleWord(word: String): String {
    var latin = false
    val decomposed = Normalizer.normalize(word.lowercase(Locale.ROOT), Normalizer.Form.NFD)
    val folded = buildString {
        var offset = 0
        while (offset < decomposed.length) {
            val codepoint = decomposed.codePointAt(offset)
            if (!combiningMark(codepoint)) {
                latin = codepoint in 'a'.code..'z'.code || codepoint in 0x00c0..0x024f || codepoint in 0x1e00..0x1eff
                appendCodePoint(codepoint)
            } else if (!latin) appendCodePoint(codepoint)
            offset += Character.charCount(codepoint)
        }
    }
    return Normalizer.normalize(folded, Normalizer.Form.NFC)
}

/** Original UTF-16 offsets, with whole numeric tokens and only a final word prefix. */
internal fun titleHighlightRanges(title: String, query: String): List<IntRange> {
    val raw = titleWord.findAll(query).map { foldedTitleWord(it.value) }.toList()
    val words = if (raw.size > 1 && raw.first() in setOf("the", "a", "an")) raw.drop(1) else raw
    val spans = titleWord.findAll(title).toList()
    fun matches(word: String, query: String, last: Boolean) = word == query ||
        (last && !query.any(Char::isDigit) && word.startsWith(query))
    if (!words.withIndex().all { (index, word) -> spans.any { matches(foldedTitleWord(it.value), word, index == words.lastIndex) } }) return emptyList()
    return spans.mapNotNull { span ->
        val word = foldedTitleWord(span.value)
        val queryWord = words.withIndex().firstOrNull { (index, queryWord) -> matches(word, queryWord, index == words.lastIndex) }?.value ?: return@mapNotNull null
        var offset = 0
        while (offset < span.value.length && foldedTitleWord(span.value.substring(0, offset)).length < queryWord.length) {
            val codepoint = span.value.codePointAt(offset)
            offset += Character.charCount(codepoint)
        }
        while (offset < span.value.length && combiningMark(span.value.codePointAt(offset))) {
            offset += Character.charCount(span.value.codePointAt(offset))
        }
        span.range.first until span.range.first + offset
    }
}
