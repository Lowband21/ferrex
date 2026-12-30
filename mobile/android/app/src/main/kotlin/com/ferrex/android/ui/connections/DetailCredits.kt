package com.ferrex.android.ui.connections

import androidx.compose.runtime.*
import androidx.compose.ui.unit.IntSize
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.detail.DetailPageKind
import com.ferrex.android.core.detail.DetailPageModel
import com.ferrex.android.core.detail.DetailRailCardKind
import com.ferrex.android.core.detail.DetailRailItem
import com.ferrex.android.core.detail.DetailRail
import com.ferrex.android.core.search.ConnectionAction
import com.ferrex.android.core.search.ConnectionEvidence
import com.ferrex.android.core.search.ConnectionProfile
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.search.ConnectionPage
import com.ferrex.android.core.search.SearchMediaId
import com.ferrex.android.core.search.connectionOrigin
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/** Per navigation frame, scoped to a signed-in library. Never retain results or people’s names. */
internal data class DetailChoice(
    val origin: JsonObject,
    val person: Long?,
    val returnTo: SearchMediaId? = null,
    val position: DetailPosition? = null,
    val portrait: DetailPortrait? = null,
    val related: Boolean = false,
    val gridPage: Int? = null,
)

/** Only identifies the occurrence on this title. A provider ID identifies the person. */
internal data class DetailPortrait(val rail: String, val index: Int, val person: Long)

/** Save just enough to return to the same part of a long swipe. If the
 * window or ordering changed, reveal the film by id instead. */
internal data class DetailPosition(
    val window: IntSize,
    val top: Int,
    val first: SearchMediaId,
    val distance: Int,
    val offset: Int,
)

internal class DetailCreditHost(
    val entry: ConnectionEntry,
    val open: (MediaRouteArgs) -> Boolean,
    val save: ((MediaRouteArgs, String) -> Unit)? = null,
)

internal val LocalDetailCreditHost = compositionLocalOf<DetailCreditHost?> { null }

internal class DetailFilm(
    val id: SearchMediaId,
    val route: MediaRouteArgs,
    val art: ImageRequestKey?,
    val title: String,
    val timing: String,
    val credit: String?,
    val reason: ConnectionAction? = null,
) {
    val key get() = id.type.jsonVariant + ":" + id.id
    val label get() = listOfNotNull(title, timing.takeIf(String::isNotBlank), credit).joinToString(". ")
}

internal data class DetailMatches(
    val lead: String,
    val title: String,
    val films: List<DetailFilm>,
    val team: ConnectionEvidence? = null,
    val all: CreditBatch? = null,
)

/** Keep the evidence with the group it describes. In a person's results each
 * film can have a different job, so the job goes under the cover instead. */
internal fun ConnectionPage.forDetails(origin: JsonObject, person: Long?): DetailMatches? {
    val credits = groups.filter { it.kind == "credits" }
    val ranked = if (person != null) credits else
        credits.sortedBy { it.detail != "Shared credit" } + groups.filter { it.kind == "similarity" }
    for (group in ranked) {
        val (lead, name) = if (person != null) "More credits for" to title else
            group.creditHeading() ?: (when {
                group.detail == "Shared credit" -> "Shared credit"
                group.kind == "credits" -> "Shared credits"
                group.detail == "A theme suggested by keywords or the synopsis" -> "Possible theme"
                else -> "In common"
            } to group.title)
        if (name.isBlank()) continue
        val unique = group.films(origin, person, title)
        val films = unique.take(8)
        if (films.isEmpty()) continue
        val all = person?.let { group.batch(unique, it, 0) }?.takeIf { unique.size > films.size || it.next != null }
        if (person != null && films.all { it.credit == "Cast" }) {
            return DetailMatches("Also featuring", name, films.map { with(it) { DetailFilm(id, route, art, title, timing, null) } }, all = all)
        }
        val team = group.shared.firstOrNull()?.takeIf { person == null && it.facts.size > 1 }
        return DetailMatches(lead, name, films, team, all)
    }
    return null
}

private fun ConnectionAction.isTopic(origin: JsonObject): Boolean {
    val topic = request["topic"] as? JsonPrimitive ?: return false
    return label.isNotBlank() && topic.isString && topic.content.isNotBlank() &&
        request["source"] == origin["source"] && "other" !in request &&
        ("view" !in request || request["view"] == JsonPrimitive("explore"))
}

internal fun ConnectionPage.relatedFilms(origin: JsonObject, featured: DetailMatches?): List<DetailFilm> {
    val seen = featured?.films.orEmpty().mapTo(mutableSetOf()) { it.id }
    return related.mapNotNull { card ->
        val link = card.open
        val route = link.route() ?: return@mapNotNull null
        if (card.title.isBlank() || connectionOrigin(route, null)?.get("source") == origin["source"] ||
            card.reason?.isTopic(origin) == false || !seen.add(link.id)) return@mapNotNull null
        DetailFilm(link.id, route, link.art(), card.title, card.subtitle.removePrefix("Film · "), null, card.reason)
    }
}

internal enum class DetailRead { Loading, Ready, Empty, Failed }

/** This visit owns its read and its image demand. Back creates a fresh visit
 * and revalidates the remembered credit before revealing its poster. */
@Stable
internal class DetailCredits(
    val entry: ConnectionEntry,
    private val origin: JsonObject,
    private val host: () -> DetailCreditHost,
    private val rails: () -> List<DetailRail>,
    val work: String,
) {
    private val restored = entry.detailChoice
    private var active = true
    private fun find(id: Long, preferred: DetailPortrait?): DetailPortrait? {
        if (id <= 0) return null
        if (preferred != null && preferred.person == id && item(preferred) != null) return preferred
        return rails().firstNotNullOfOrNull { rail ->
            val index = rail.items.indexOfFirst { it.personTmdbId == id }
            if (index >= 0) DetailPortrait(rail.stableKey, index, id) else null
        }
    }

    private fun item(at: DetailPortrait): DetailRailItem? = rails().firstOrNull { it.stableKey == at.rail }
        ?.items?.getOrNull(at.index)?.takeIf { it.personTmdbId == at.person }

    var portrait by mutableStateOf(restored?.person?.let { find(it, restored.portrait) })
        private set
    // Choice drives the highlight and the request immediately. Only the
    // panel stays attached to the old portrait until its last visible frame.
    var choice by mutableStateOf(portrait)
        private set
    val retiring get() = choice != portrait
    val drawer = CreditDrawer()
    val person get() = portrait?.person
    val selected get() = portrait?.let(::item)
    val name get() = selected?.title
    val role get() = selected?.let { it.subtitle?.takeIf(String::isNotBlank) ?: it.badge }
    val credit get() = role?.let { "$it in $work" }
    var profile by mutableStateOf<ConnectionProfile?>(null)
        private set

    fun insertAfter(rows: List<DetailRail>, opening: Int): Int {
        val key = portrait?.rail ?: return opening
        return rows.indexOfFirst { it.stableKey == key }.takeIf { it >= 0 }?.plus(1) ?: opening
    }
    var read by mutableStateOf(DetailRead.Loading)
        private set
    var matches by mutableStateOf<DetailMatches?>(null)
        private set
    var request by mutableIntStateOf(0)
        private set
    var listing by mutableStateOf<DetailCreditListing?>(null)
        private set
    private var gridImages = emptySet<ImageRequestKey>()
    private var featured: DetailMatches? = null
    private var titleRead = DetailRead.Loading
    var related by mutableStateOf(emptyList<DetailFilm>())
        private set
    private var relatedImages = emptySet<ImageRequestKey>()
    var returnRelated by mutableStateOf(restored?.related == true && restored.returnTo != null)
        private set
    var reveal by mutableStateOf(!returnRelated && restored?.returnTo != null && restored.person == person)
        private set
    private var returnFocus = reveal || returnRelated

    fun focusOnce(film: DetailFilm): Boolean {
        if (!returnFocus || request != 0 || restored?.returnTo != film.id ||
            restored.related != (film in related) || !current()) return false
        returnFocus = false
        return true
    }

    fun position(window: IntSize, forRelated: Boolean = false): DetailPosition? {
        val saved = restored?.position ?: return null
        if (request != 0 || saved.window != window || restored.person != person || restored.related != forRelated) return null
        val films = if (forRelated) related else matches?.films ?: return null
        val target = if (forRelated) relatedIndex else startIndex
        if (films.getOrNull(target)?.id != restored.returnTo ||
            films.getOrNull(target - saved.distance)?.id != saved.first) return null
        return saved
    }

    val startIndex get() = when {
        request != 0 || restored?.related == true -> 0
        restored?.gridPage != null && matches?.all != null -> matches?.films.orEmpty().size
        else -> matches?.films?.indexOfFirst { it.id == restored?.returnTo }?.coerceAtLeast(0) ?: 0
    }
    val relatedIndex get() = if (request != 0 || restored?.related != true) 0 else
        related.indexOfFirst { it.id == restored.returnTo }.coerceAtLeast(0)

    val visible get() = current() && (person != null || matches != null)
    val lead get() = matches?.lead ?: "More credits for"
    val title get() = matches?.title ?: name.orEmpty()
    val canSave get() = host().save != null

    fun current() = active && entry.current() && host().entry === entry &&
        (person == null || name != null)

    fun toggle(at: DetailPortrait) {
        if (at.person > 0 && item(at) != null) choose(at.takeUnless { it == choice })
    }

    fun clear() {
        if (!retiring) choose(null)
    }

    fun retry() {
        if (!retiring && read == DetailRead.Failed) choose(portrait)
    }

    private fun choose(next: DetailPortrait?) {
        if (!current() || entry.visible || listing != null) return
        entry.rememberChoice(DetailChoice(origin, next?.person, portrait = next))
        choice = next
        returnRelated = false
        reveal = true
        request++
    }

    fun moved() {
        returnFocus = false
        if (reveal || returnRelated) revealed()
    }

    fun revealed() {
        if (!current()) return
        reveal = false
        returnRelated = false
        entry.rememberChoice(DetailChoice(origin, choice?.person, portrait = choice))
    }

    private suspend fun readPage(query: JsonObject, related: Boolean = false): ConnectionPage? = try {
        entry.reader.page(entry.scope, query, related)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    }

    private fun status(page: ConnectionPage?, result: DetailMatches?) = when {
        page == null -> DetailRead.Failed
        result == null -> DetailRead.Empty
        else -> DetailRead.Ready
    }

    // One title read belongs to the visit. Selecting a person can neither
    // cancel this read nor overwrite the suggestions which came with it.
    suspend fun loadTitle() {
        if (!reveal && !returnRelated) delay(180)
        if (!current()) return
        val page = readPage(origin, related = true)
        if (!current()) return
        featured = page?.forDetails(origin, null)
        titleRead = status(page, featured)
        related = page?.relatedFilms(origin, featured).orEmpty()
        if (person == null && !retiring) showFeatured()
    }

    private fun showFeatured() {
        matches = featured
        read = titleRead
        refreshImages()
    }

    suspend fun load(useTitle: Boolean) = coroutineScope {
        val ticket = request
        val next = choice
        val id = next?.person
        if (ticket == 0 && restored != null && restored.person != id && current()) {
            entry.rememberChoice(DetailChoice(origin, id))
        }
        if (!current()) return@coroutineScope
        // A second tap before the seam closes restores the very same
        // admitted result, including its scroll position and cover images.
        if (ticket != 0 && portrait == next && read == DetailRead.Ready) {
            drawer.extend(id == null)
            return@coroutineScope
        }
        val cached = id == null && useTitle
        // Start the lookup with the tap, even while the previous band is
        // retracting. This effect is cancelled on another tap or navigation.
        val reading = if (cached) null else async {
            if (id == null && !reveal) delay(180)
            if (!current() || request != ticket) return@async null
            readPage(if (id == null) origin else buildJsonObject {
                put("source", buildJsonObject { put("person", id) })
            })
        }
        if (ticket != 0) {
            if (portrait?.rail != next?.rail) drawer.retract(visible, portrait == null)
            if (!current() || request != ticket) return@coroutineScope
            portrait = next
            profile = null
            matches = null
            read = DetailRead.Loading
            refreshImages()
            launch { drawer.extend(id == null) }
        }
        if (cached) {
            showFeatured()
            return@coroutineScope
        }
        val page = reading?.await()
        if (!current() || request != ticket) return@coroutineScope
        val result = page?.forDetails(origin, id)
        profile = page?.profile?.takeIf { it.id == id }
        matches = result
        read = status(page, result)
        refreshImages()
        if (ticket == 0 && restored?.gridPage != null && restored.person == id) showAll(restored)
    }

    fun showImages(covers: List<DetailFilm>) {
        if (!current()) return
        relatedImages = covers.mapNotNullTo(mutableSetOf()) { it.art }
        refreshImages()
    }

    private fun refreshImages() {
        entry.detailImages = gridImages + relatedImages + matches?.films.orEmpty().mapNotNull { it.art }
    }

    fun seeAll(expected: CreditBatch) {
        if (matches?.all === expected) showAll(null)
    }

    private fun showAll(target: DetailChoice?) {
        val batch = matches?.all ?: return
        val id = person ?: return
        if (current() && !entry.visible && !retiring && listing == null) {
            listing = DetailCreditListing(this, origin, id, title, batch, target)
        }
    }

    fun closeGrid(grid: DetailCreditListing) {
        if (grid !== listing) return
        listing = null
        gridImages = emptySet()
        if (current()) refreshImages()
    }

    fun showGridImages(grid: DetailCreditListing, visible: List<DetailFilm>) {
        if (!grid.current()) return
        gridImages = visible.mapNotNullTo(mutableSetOf()) { it.art }
        refreshImages()
    }

    fun openFromGrid(grid: DetailCreditListing, film: DetailFilm) {
        if (!grid.current() || film.route.libraryId?.let { ContentAccessAuthority.permits(entry.scope, it) } != true) return
        val page = grid.pageOf(film) ?: return
        if (host().open(film.route)) {
            entry.rememberChoice(DetailChoice(origin, person, film.id, portrait = portrait, gridPage = page))
        }
    }

    fun permits(film: DetailFilm) = current() && !retiring && !entry.visible && listing == null &&
        (matches?.films?.contains(film) == true || film in related) &&
        film.route.libraryId?.let { ContentAccessAuthority.permits(entry.scope, it) } == true

    fun open(film: DetailFilm, position: DetailPosition? = null) {
        if (permits(film) && host().open(film.route)) {
            entry.rememberChoice(DetailChoice(origin, person, film.id, position, portrait, related = film in related))
        }
    }

    fun save(film: DetailFilm) {
        if (permits(film)) host().save?.invoke(film.route, film.title)
    }

    fun follow(film: DetailFilm, position: DetailPosition?) {
        if (film !in related || !permits(film)) return
        val reason = film.reason?.takeIf { it.isTopic(origin) } ?: return
        entry.rememberChoice(DetailChoice(origin, person, film.id, position, portrait, related = true))
        entry.openReason(reason)
    }

    fun explore(film: DetailFilm) = entry.openSuggestion(film, this)

    fun retire() {
        active = false
        entry.detailImages = emptySet()
    }
}

@Composable
internal fun rememberDetailCredits(page: DetailPageModel?, related: Boolean = false): DetailCredits? {
    val host = LocalDetailCreditHost.current ?: return null
    if (page == null || page.emptyState != null) return null
    val origin = connectionOrigin(page.route, null) ?: return null
    val entry = host.entry
    if (origin != entry.source || !entry.current()) return null
    val current by rememberUpdatedState(host)
    val profiles by rememberUpdatedState(remember(page.rails) {
        page.rails.filter { it.cardKind == DetailRailCardKind.Profile }
    })
    // A corrected cast can lose the link for the active person while
    // staying on the same screen. Loading their portrait alone must not
    // restart the query, so key this by identities, not image state.
    val linked = remember(profiles) { profiles.map { rail -> rail.stableKey to rail.items.map { it.personTmdbId } } }
    val useTitle = related && (page.kind == DetailPageKind.Movie || page.kind == DetailPageKind.Series)
    val credits = remember(entry, page.stableKey, page.title, linked, useTitle) {
        DetailCredits(entry, origin, { current }, { profiles }, page.title)
    }
    DisposableEffect(credits) { onDispose(credits::retire) }
    if (useTitle) LaunchedEffect(credits) { credits.loadTitle() }
    LaunchedEffect(credits, credits.request) { credits.load(useTitle) }
    return credits
}
