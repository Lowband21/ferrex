package com.ferrex.android.tv.ui

/** A bounded paragraph per D-pad step. Prefer whole words and allow
 * additional space for scripts with wide characters and no spaces.
 */
internal fun tvSynopsisPages(text: String): List<String> = buildList {
    var remaining = text.trim()
    while (remaining.isNotEmpty()) {
        var end = 0
        var width = 0
        while (end < remaining.length) {
            val cp = Character.codePointAt(remaining, end)
            width += if (cp >= 0x2E80) 2 else 1
            if (width > 280) break
            end += Character.charCount(cp)
        }
        if (end < remaining.length) {
            val space = remaining.lastIndexOf(' ', startIndex = end)
            if (space > end / 2) end = space
        }
        add(remaining.substring(0, end).trimEnd())
        remaining = remaining.substring(end).trimStart()
    }
}
