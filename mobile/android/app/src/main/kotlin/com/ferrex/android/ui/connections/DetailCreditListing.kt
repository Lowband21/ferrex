package com.ferrex.android.ui.connections

import androidx.compose.runtime.*
import com.ferrex.android.core.search.ConnectionGroup
import com.ferrex.android.core.search.connectionOrigin
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.serialization.json.*

internal data class CreditBatch(val films: List<DetailFilm>, val next: Int?)

internal fun ConnectionGroup.films(origin: JsonObject, person: Long?, personName: String): List<DetailFilm> =
    items.mapNotNull { card ->
        val link = card.open ?: return@mapNotNull null
        val route = link.route() ?: return@mapNotNull null
        if (card.title.isBlank() || connectionOrigin(route, null)?.get("source") == origin["source"]) return@mapNotNull null
        // Only an unscoped role belongs to this person on this film.
        val role = if (person == null) null else if (card.evidence.isEmpty() && shared.isEmpty()) {
            card.reasons.firstOrNull(String::isNotBlank)
        } else {
            card.evidence.asSequence().filter { it.scope.isEmpty() }.flatMap { it.facts.asSequence() }
                .firstOrNull { it.value == personName && it.label.isNotBlank() }?.label
        }
        DetailFilm(link.id, route, link.art(), card.title, card.subtitle.removePrefix("Film · "), role)
    }.distinctBy { it.id }

private fun creditSource(person: Long) = buildJsonObject { put("person", person) }

// Only a page action on this person's unfiltered group expands the drawer.
// Rebuild a minimal request and let the reader attach the current grant.
private fun JsonObject.continues(person: Long, number: Int): Boolean {
    if (this["source"] != creditSource(person) || this["page"] != JsonPrimitive(number) ||
        "other" in this || "topic" in this || ("view" in this && this["view"] != JsonPrimitive("explore")) ||
        ("omit" in this && this["omit"] != JsonArray(emptyList())) ||
        ("text" in this && this["text"] != JsonPrimitive(""))) return false
    if ("filters" !in this) return true
    val filters = this["filters"] as? JsonObject ?: return false
    return filters.all { (key, value) ->
        when (key) {
            "first_role", "second_role", "max_minutes", "without" -> value == JsonNull
            "hide_watched", "outside_genres", "other_directors", "other_franchises" -> value == JsonPrimitive(false)
            else -> false
        }
    }
}

internal fun ConnectionGroup.batch(films: List<DetailFilm>, person: Long, page: Int) =
    CreditBatch(films, (page + 1).takeIf { number ->
        number <= 65535 && actions.any { it.request.continues(person, number) }
    })

/** Owned by the current Details visit. Only the selected id and its page
 * survive navigation, so Back must re-admit the films under current access. */
@Stable
internal class DetailCreditListing(
    private val owner: DetailCredits,
    private val origin: JsonObject,
    private val person: Long,
    val title: String,
    first: CreditBatch,
    private val target: DetailChoice?,
) {
    private val pages = first.films.associate { it.id to 0 }.toMutableMap()
    var films by mutableStateOf(first.films)
        private set
    var next by mutableStateOf(first.next)
        private set
    var failed by mutableStateOf(false)
        private set
    var reading by mutableStateOf(false)
        private set

    fun current() = owner.listing === this && owner.person == person && !owner.retiring &&
        !owner.entry.visible && owner.current()

    fun pageOf(film: DetailFilm) = pages[film.id]?.takeIf { film in films }

    suspend fun restore(): Int? {
        val id = target?.returnTo ?: return 0
        val through = target.gridPage ?: return 0
        while (current() && id !in pages) {
            val number = next ?: break
            if (number > through) break
            if (!more()) return null
        }
        return films.indexOfFirst { it.id == id }.coerceAtLeast(0)
    }

    suspend fun more(): Boolean {
        val number = next ?: return false
        if (reading || !current()) return false
        reading = true
        failed = false
        try {
            val page = owner.entry.reader.page(owner.entry.scope, buildJsonObject {
                put("source", creditSource(person))
                put("page", number)
            })
            currentCoroutineContext().ensureActive()
            if (!current()) return false
            if (page == null) {
                failed = true
                return false
            }
            val group = page.groups.firstOrNull { it.kind == "credits" }
            val batch = group?.batch(group.films(origin, person, page.title), person, number)
            val fresh = batch?.films.orEmpty().filter { it.id !in pages }
            fresh.forEach { pages[it.id] = number }
            films = films + fresh
            next = batch?.next
            return true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            if (current()) failed = true
            return false
        } finally {
            reading = false
        }
    }
}
