package com.ferrex.android.ui.connections

import com.ferrex.android.core.search.ConnectionAction
import com.ferrex.android.core.search.ConnectionCard
import com.ferrex.android.core.search.ConnectionGroup
import com.ferrex.android.core.search.connectionOrigin
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Presentation only. Keep supplied requests and unfamiliar wording intact. */
internal const val RelatedTitleDetail = "Choose a connection to explore, or bring a second title."

private val roles = listOf(
    "Director" to "Also directed by", "Cast" to "Also in the cast",
    "Writer" to "Also written by", "Screenplay" to "Screenplay by",
    "Editor" to "Also edited by", "Director of Photography" to "Cinematography by",
)

internal fun ConnectionGroup.creditHeading(): Pair<String, String>? {
    if (kind == "similarity" && detail == "Shared subject") return "Same subject" to title
    if (kind != "credits" || detail != "Shared credit") return null
    for ((role, lead) in roles) {
        val suffix = " · $role"
        if (title.endsWith(suffix) && title.length > suffix.length) return lead to title.removeSuffix(suffix)
    }
    return null
}

internal fun ConnectionAction.startsFrom(card: ConnectionCard): Boolean {
    if (label != "Explore" || request["other"] != null || request["topic"] != null) return false
    val view = request["view"]
    if (view != null && view != JsonPrimitive("explore")) return false
    val source = connectionOrigin(card.open?.route(), null)?.get("source") ?: return false
    return request["source"] == source
}

internal fun ConnectionAction.caption(card: ConnectionCard? = null): String = when {
    card != null && startsFrom(card) -> if (card.title.isBlank()) "Start from this title" else "Start from ${card.title}"
    label == "Skip this reason" && (request["filters"] as? JsonObject)?.get("without") != null -> "Exclude this connection"
    label == "Restore skipped reason" -> "Restore excluded titles"
    else -> label
}
