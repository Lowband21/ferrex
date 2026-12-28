package com.ferrex.android.ui.connections

import android.app.Application
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import android.view.KeyEvent.KEYCODE_DPAD_UP
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.Density
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.CompletableDeferred
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Render the product dialog against a controlled library using real scope checks. */
internal abstract class ConnectionsScreenFixture {
    protected val film = "00000000-0000-4000-8000-000000000004"
    protected val library = "00000000-0000-4000-8000-000000000002"
    protected val opened = mutableListOf<MediaRouteArgs>()
    protected val inDetails = mutableStateOf(false)
    protected var reads = 0
    protected var writes = 0
    protected lateinit var entry: ConnectionEntry

    protected var pending: CompletableDeferred<Unit>? = null
    protected var failRead = false
    protected var failWrite = false
    protected var admitted = true
    protected val requests = mutableListOf<JsonObject>()

    protected val shelfId = "00000000-0000-4000-8000-000000000003"
    protected fun shelfState(art: ConnectionPosters): CollectionSaveState {
        val members = art.cards.mapIndexed { index, card ->
            val id = CollectionMediaId("movie", card.route.mediaId)
            CollectionMember(id.itemKey, id, card.title, card.subtitle, index)
        }
        return CollectionSaveState(inspection = CollectionInspection("night", shelfId, "After dark",
            CollectionCaller(null, "collections"), loading = false, snapshot = CollectionSnapshot(shelfId, members, 1)))
    }

    protected fun show(
        tv: Boolean, cinema: Boolean = false, path: Boolean = false, pair: Boolean = false,
        narrow: Boolean = false, fromPoster: Boolean = false, scoped: Boolean = false, team: Boolean = false,
        person: Boolean = false, longProfile: Boolean = false,
        homeRoute: (@Composable (ConnectionPosters) -> Unit)? = null,
        shelf: (@Composable (ConnectionPosters) -> Unit)? = null,
        tvDetails: (@Composable (ConnectionPosters, ConnectionEntry, DetailLoadResult.Movie, () -> Unit) -> Unit)? = null,
    ): RenderedScreen {
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val grant = ContentAccessAuthority.snapshot(scope)!!.connectionAuthority()
        val root = if (person) buildJsonObject {
            putJsonObject("source") { put("person", 42) }
        } else if (path) buildJsonObject {
            putJsonObject("source") { put("person", 1) }
            putJsonObject("other") { put("person", 2) }
            put("view", "trace")
            putJsonObject("filters") { put("second_role", "Director") }
        } else if (cinema) buildJsonObject {
            putJsonObject("source") { putJsonObject("work") { put("Movie", film) } }
            if (pair) putJsonObject("other") { putJsonObject("work") { put("Movie", "00000000-0000-4000-8000-000000000009") } }
        } else connectionOrigin(null, shelfId)!!
        val next = JsonObject(root + ("topic" to JsonPrimitive("keyword:radio")))
        val saved = ConnectionInterest("keyword:radio", true, grant)
        val link = ConnectionLink(SearchMediaId(SearchMediaType.Movie, film), library)
        val card = ConnectionCard("Signal", "97 min", listOf("Radio operator"), link, emptyList())
        val coverage = ConnectionCoverage(4, 3, 0, 0, 0, 0, 0)
        val posters = if (cinema || shelf != null) ConnectionPosters(library) else null
        fun option(label: String, view: String) = ConnectionAction(label, JsonObject(root + ("view" to JsonPrimitive(view))))
        fun suggestion(index: Int, title: String, duration: String, reason: String): ConnectionCard {
            val id = "00000000-0000-4000-8000-00000000001$index"
            val other = link.copy(id = SearchMediaId(SearchMediaType.Movie, id), poster = id)
            return ConnectionCard(title, "Film · $duration", listOf(reason), other,
                listOf(ConnectionAction("Explore", buildJsonObject {
                    putJsonObject("source") { putJsonObject("work") { put("Movie", id) } }
                })))
        }
        val picks = listOf(
            suggestion(0, "Arrival", "2016 · 116 min", "Science Fiction"),
            suggestion(1, "Blade Runner 2049", "2017 · 164 min", "Hans Zimmer · Music"),
            suggestion(2, "Annihilation", "2018 · 115 min", "Oscar Isaac · Cast"),
        )
        val images = posters?.images.orEmpty()
        fun trace(request: JsonObject): ConnectionPage {
            val trace = JsonObject(request - "expected" + ("view" to JsonPrimitive("trace")))
            val filters = trace.getValue("filters").jsonObject
            val role = filters["first_role"]?.jsonPrimitive?.content ?: "Any role"
            if (request["view"] == JsonPrimitive("trace_first_role")) {
                val cast = JsonObject(filters + ("first_role" to JsonPrimitive("Cast")))
                val roles = listOf(ConnectionAction("Any role", root),
                    ConnectionAction("Cast", JsonObject(trace + ("filters" to cast))))
                return ConnectionPage("Amy Adams", "Choose a credit. Cast includes guest appearances.", emptyList(),
                    listOf(ConnectionGroup("choice", "Credit role", "", emptyList(), roles)), coverage = coverage, authority = grant)
            }
            val original = listOf(
                ConnectionAction("Amy Adams · $role", JsonObject(trace + ("view" to JsonPrimitive("trace_first_role")))),
                ConnectionAction("Denis Villeneuve · Director", JsonObject(trace + ("view" to JsonPrimitive("trace_second_role")))),
            )
            if (request.containsKey("omit")) {
                return ConnectionPage("Trace credits", "Amy Adams → Denis Villeneuve",
                    original + ConnectionAction("Restore skipped links", JsonObject(trace - "omit")), emptyList(),
                    notice = "No path found in the available credits with these roles and exclusions.",
                    coverage = coverage, authority = grant)
            }
            val arrival = picks.first()
            val skip = ConnectionAction("Find a path without this", JsonObject(trace + ("omit" to
                buildJsonArray { add(arrival.actions.single().request.getValue("source")) })))
            val steps = listOf(
                ConnectionCard("Amy Adams", "Cast", emptyList(), actions = emptyList()),
                arrival.copy(reasons = listOf("Amy Adams · Cast", "Denis Villeneuve · Director"), actions = arrival.actions + skip),
                ConnectionCard("Denis Villeneuve", "Director", emptyList(), actions = listOf(option("See credits", "explore"))),
            )
            val group = ConnectionGroup("path", "Shortest credit path",
                "Only credits on available films or individual episodes can connect two people.", steps, emptyList())
            return ConnectionPage("Trace credits", "Amy Adams → Arrival → Denis Villeneuve",
                original, listOf(group), coverage = coverage, authority = grant)
        }
        fun between(request: JsonObject): ConnectionPage {
            val limit = JsonObject(root + ("filters" to buildJsonObject { put("max_minutes", 120) }))
            if (request["view"] == JsonPrimitive("filters")) {
                return ConnectionPage("Filters", "", emptyList(), listOf(ConnectionGroup("choice", "Running time", "",
                    emptyList(), listOf(ConnectionAction("120 min", limit)))), coverage = coverage, authority = grant)
            }
            val arrival = picks.first()
            val reasons = listOf("Dune · Denis Villeneuve · Director", "Nocturnal Animals · Amy Adams · Cast")
            fun keep(label: String, topic: String) = ConnectionAction(label,
                JsonObject(request + ("topic" to JsonPrimitive(topic))))
            val actions = listOf(keep("Denis Villeneuve · Director", "person:9:Director"), keep("Amy Adams · Cast", "person:2:Cast"))
            val match = arrival.copy(reasons = reasons, actions = arrival.actions + actions)
            val filters = if (request.containsKey("filters")) "Filters · ≤ 120 min" else "Filters"
            return ConnectionPage("Dune + Nocturnal Animals", "Each film needs a reason from both choices.",
                listOf(option("Change second choice", "choose"), option("Trace credits", "trace"), option(filters, "filters")),
                listOf(ConnectionGroup("credits", "Between the two", "A different shared credit on each side",
                    listOf(match), emptyList())), coverage = coverage, authority = grant)
        }
        val backend = object : MediaSearchTransport {
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("Unused")
            override suspend fun connections(scope: ServerCacheScope, request: JsonObject): ApiResult<ConnectionPage> {
                reads++
                requests.add(request)
                pending?.await()
                if (failRead) return ApiResult.HttpError(404, "Unavailable")
                if (person) {
                    val query = JsonObject(root + ("view" to JsonPrimitive("profile")))
                    val details = when {
                        request["view"] != JsonPrimitive("profile") -> ConnectionProfile(42, 1, about = query)
                        narrow -> ConnectionProfile(42, 1)
                        else -> ConnectionProfile(42, 1, "Acting", "Albany", "May 2, 1960", "April 15, 2008",
                            age = 47, biography = if (longProfile) "Ari worked in radio. ".repeat(180) else "Ari was a narrator.")
                    }
                    val roles = ConnectionGroup("credits", "Credits", "", listOf(card), emptyList())
                    return ApiResult.Success(ConnectionPage("Ari Shore", "", emptyList(), listOf(roles),
                        coverage = coverage, authority = grant, profile = details))
                }
                if (shelf != null) {
                    val answer = ConnectionGroup("credits", "Denis Villeneuve · Director",
                        "2 of 3 here · 1 of 6 elsewhere. Shared by Arrival and Blade Runner 2049.",
                        emptyList(), listOf(ConnectionAction("See all matches", next)),
                        ConnectionInterest("director:9", true, grant))
                    return ApiResult.Success(ConnectionPage("After dark",
                        "Patterns in 3 titles compared with the rest of your library.",
                        listOf(option("Filters", "filters"), option("Following", "following")), listOf(answer),
                        coverage = ConnectionCoverage(9, 8, 6, 2, 1, 1, 1), authority = grant))
                }
                if (path) return ApiResult.Success(trace(request))
                if (pair) return ApiResult.Success(between(request))
                if (fromPoster) return ApiResult.Success(requireNotNull(posters).suggestions(request, grant))
                if (cinema && request["source"] == picks.first().actions.first().request["source"]) {
                    val cast = ConnectionGroup("credits", "Denis Villeneuve · Director", "Shared credit",
                        listOf(picks[1]), emptyList(), null)
                    return ApiResult.Success(ConnectionPage("Arrival", "2016 · 116 min", emptyList(), listOf(cast),
                        coverage = coverage, authority = grant))
                }
                if (cinema && request["topic"] == null) {
                    val actions = listOf(option("Add a title or person", "choose"), option("Cast & crew", "credits"),
                        option("Filters", "filters"), option("Following", "following"))
                    val choices = listOf(ConnectionAction("See all matches", next),
                        ConnectionAction("Skip this reason", JsonObject(root + ("filters" to buildJsonObject { put("without", saved.topic) }))))
                    val director = ConnectionGroup("credits", "Denis Villeneuve · Director", "Shared credit",
                        picks.take(2), choices, saved)
                    val groups = listOf(
                        if (team) director.copy(
                            title = "Devi Shore + Ari Lane",
                            detail = "Recurring team · 3 titles in your library",
                            shared = listOf(ConnectionEvidence("Shared by The Signal and both matches",
                                listOf(ConnectionFact("Cast", "Devi Shore"), ConnectionFact("Director", "Ari Lane")))),
                            items = listOf(
                                picks.first().copy(title = "Small Hours", evidence = listOf(ConnectionEvidence(
                                    "Also with The Signal", listOf(ConnectionFact("Writer", "Alex Vega"), ConnectionFact("Genre", "Action"))))),
                                picks[1].copy(title = "Blue Hour", evidence = listOf(ConnectionEvidence(
                                    "Also with The Signal", listOf(ConnectionFact("Editor", "Noor Patel"))))),
                            ),
                        ) else if (scoped) director.copy(
                            shared = listOf(ConnectionEvidence("Shared by Dune and both matches",
                                listOf(ConnectionFact("Director", "Denis Villeneuve")))),
                            items = listOf(
                                picks.first().copy(reasons = listOf("Denis Villeneuve · Director")),
                                picks[1].copy(evidence = listOf(ConnectionEvidence("Also with Dune",
                                    listOf(ConnectionFact("Composer", "Hans Zimmer"))))),
                            ),
                        ) else director,
                        ConnectionGroup("similarity", "Alien world", "Shared subject",
                            if (scoped) listOf(picks.last().copy(evidence = listOf(
                                ConnectionEvidence("Also with Dune", listOf(ConnectionFact("Cast", "Oscar Isaac"))))))
                            else picks.takeLast(1), choices, saved,
                            shared = if (scoped) listOf(ConnectionEvidence("Shared with Dune",
                                listOf(ConnectionFact("Subject", "Alien world")))) else emptyList()))
                    return ApiResult.Success(ConnectionPage(if (team) "The Signal" else "Dune",
                        "Choose a connection to explore, or bring a second title.", actions, groups, coverage = coverage, authority = grant))
                }
                val more = request.containsKey("topic")
                val choices = if (more) emptyList() else listOf(ConnectionAction("See all matches", next))
                val groups = if (more) listOf(ConnectionGroup("similarity", "Radio", "", listOf(card), emptyList(),
                    if (tv) null else saved.copy(follow = writes % 2 == 0))) else emptyList()
                return ApiResult.Success(ConnectionPage(if (more) "Results" else "Shelf", "", choices, groups,
                    coverage = coverage, authority = grant))
            }
            override suspend fun connectionInterest(scope: ServerCacheScope, change: ConnectionInterest): ApiResult<ConnectionInterest> {
                assertEquals(saved.copy(follow = writes == 0), change)
                writes++
                if (failWrite) return ApiResult.HttpError(502, "Lost response")
                return ApiResult.Success(change)
            }
        }
        val trails = mutableStateMapOf<ULong, ConnectionTrail>()
        entry = ConnectionEntry(scope, ConnectionReader(backend), 1uL, root.takeUnless { fromPoster }, trails) { admitted }
        if (shelf == null && !fromPoster) entry.open() else if (shelf == null && tv) {
            val card = requireNotNull(posters).cards.first()
            entry.openPoster(card.route, card.imageKey, card.backdropKey)
        }
        val width = if (tv) 1920 else if (narrow) 960 else 1080
        val height = if (tv) 1080 else if (narrow) 1920 else 2280
        return RenderedScreen(width, height, television = tv) {
            FerrexTheme {
                if (!inDetails.value) {
                    val density = if (narrow) Density(3f, 1.6f) else LocalDensity.current
                    CompositionLocalProvider(LocalDensity provides density) {
                        if (shelf != null) shelf(requireNotNull(posters))
                        else if (homeRoute != null) homeRoute(requireNotNull(posters))
                        else if (fromPoster && !tv) requireNotNull(posters).Home(entry)
                        ConnectionDialog(entry, tv, images, posters?.loader) {
                            opened.add(it)
                            inDetails.value = true
                            true
                        }
                    }
                } else if (fromPoster) {
                    val art = requireNotNull(posters)
                    val movie = remember { if (homeRoute != null) art.arrival(opened.single()) else art.bladeRunner(opened.single()) }
                    val details = remember {
                        ConnectionEntry(scope, entry.reader, 2uL, connectionOrigin(movie.route, null), trails) { inDetails.value && admitted }
                    }
                    val back = { inDetails.value = false }
                    val host = DetailCreditHost(details, { error("Unexpected related title") })
                    CompositionLocalProvider(LocalDetailCreditHost provides host) {
                        if (tv) {
                            val titleScreen = requireNotNull(tvDetails)
                            titleScreen(art, details, movie, back)
                        } else art.Details(details, movie, entry.frame, back)
                    }
                }
            }
        }
    }

    protected fun RenderedScreen.select(label: String, during: String? = null) {
        val button = nodes().single { node ->
            (node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
                label in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()) &&
                node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        assertTrue(button.config[SemanticsActions.OnClick].action!!.invoke())
        if (during != null) {
            advanceFrames(7)
            picture(during)
        }
        settle()
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class ConnectionsScreenTest : ConnectionsScreenFixture() {
    @Test
    fun theExplanationBelongsToTheFirstUsableGroup() {
        val start = ConnectionLink(SearchMediaId(SearchMediaType.Movie, film), library)
        val origin = requireNotNull(connectionOrigin(start.route(), null))
        fun title(index: Int, name: String, role: String) = ConnectionCard(
            name, "Film · 2017 · 99 min", listOf(role),
            ConnectionLink(SearchMediaId(SearchMediaType.Movie, film.dropLast(1) + index), library), emptyList(),
        )
        val self = title(4, "Origin", "Cast")
        val filmA = title(5, "North", "Cast")
        val filmB = title(6, "South", "Director")
        val badEpisode = filmA.copy(open = ConnectionLink(SearchMediaId(SearchMediaType.Episode, film), library))
        val missing = listOf(self, badEpisode, filmA.copy(open = null), filmB.copy(title = "  "))
        val director = ConnectionGroup("credits", "Pat Lee · Director", "Shared credit", missing, emptyList())
        val theme = ConnectionGroup("similarity", "Rivalry", "A theme suggested by keywords or the synopsis",
            listOf(filmB), emptyList())
        val page = ConnectionPage("Pat Lee", "", emptyList(), listOf(theme, director),
            coverage = ConnectionCoverage(3, 3, 0, 0, 0, 0, 0), authority = ConnectionAuthority("viewer", "server", 1, 1))
        val fallback = requireNotNull(page.forDetails(origin, null))
        assertEquals("Possible theme", fallback.lead)
        assertEquals("Rivalry", fallback.title)
        assertEquals("South", fallback.films.single().title)
        assertNull(page.forDetails(origin, 5L))
        assertNull(page.copy(groups = listOf(director)).forDetails(origin, null))
        val routed = page.copy(groups = listOf(theme, director.copy(items = missing + listOf(filmA, filmA, filmB))))
        val shared = requireNotNull(routed.forDetails(origin, null))
        assertEquals("Also directed by", shared.lead)
        assertEquals("Pat Lee", shared.title)
        assertEquals(listOf("North", "South"), shared.films.map { it.title })
        assertEquals("2017 · 99 min", shared.films.first().timing)
        assertTrue(shared.films.all { it.credit == null })
        val different = requireNotNull(routed.forDetails(origin, 5L))
        assertEquals("More credits for", different.lead)
        assertEquals(listOf("Cast", "Director"), different.films.map { it.credit })
    }

    @Test
    fun profileChecksThePersonOnBothSidesAndLabelsAgeAtDeath() {
        val source = buildJsonObject { putJsonObject("source") { put("person", 42) } }
        val full = JsonObject(source + ("view" to JsonPrimitive("profile")))
        val correct = ConnectionProfile(42, 1, about = full)
        assertTrue(correct.belongsTo(source))
        assertFalse(correct.copy(id = 7).belongsTo(source))
        assertFalse(correct.copy(about = source).belongsTo(source))
        assertFalse(correct.belongsTo(full))
        assertTrue(correct.copy(about = null).belongsTo(full))
        assertEquals("1 title in your library", correct.summary())
        assertEquals("Died aged 47 · Albany", correct.copy(age = 47, died = "April 15, 2008", birthplace = "Albany").summary())
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun profileIsAnExplicitReadAndLeavesTheSameCreditsInPlace() {
        show(false, person = true).use { screen ->
            assertEquals(1, reads)
            val trail = entry.trail
            assertTrue(screen.visible("1 title in your library"))
            screen.select("About")
            assertEquals(2, reads)
            assertEquals("profile", requests.last()["view"]?.jsonPrimitive?.content)
            assertEquals(42, requests.last()["source"]?.jsonObject?.get("person")?.jsonPrimitive?.int)
            assertTrue(screen.visible("April 15, 2008 (age 47)"))
            assertTrue(screen.visible("Ari was a narrator."))
            screen.picture("connections-about-phone")
            screen.select("Done")
            assertSame(trail, entry.trail)
            assertTrue(screen.visible("Died aged 47 · Albany"))
            assertFalse(screen.visible("Ari was a narrator."))
            assertEquals(2, reads)
            assertEquals(0, writes)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun profileOpensBesideCreditsAndReturnsTheRemoteToAbout() {
        show(true, person = true).use { screen ->
            assertTrue(screen.focused().orEmpty().contains("About"))
            screen.press(KEYCODE_DPAD_CENTER)
            assertTrue(screen.visible("Ari was a narrator."))
            assertEquals("Done", screen.focused())
            screen.picture("connections-about-tv")
            screen.press(KEYCODE_DPAD_CENTER)
            assertTrue(screen.focused().orEmpty().contains("About"))
            assertEquals(2, reads)
        }
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-port-xxhdpi")
    fun largeTypeAndMissingDetailsKeepAboutUsable() {
        show(false, person = true, narrow = true).use { screen ->
            failRead = true
            screen.select("About")
            assertTrue(screen.visible("Try again"))
            screen.picture("connections-about-retry")
            failRead = false
            screen.select("Try again")
            assertTrue(screen.visible("No biography available."))
            screen.select("Done")
            assertEquals(3, reads)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun aLongerProfileScrollsIndependentlyAndKeepsDoneReachable() {
        show(true, person = true, longProfile = true).use { screen ->
            val trail = entry.trail
            screen.press(KEYCODE_DPAD_CENTER)
            fun offset() = screen.nodes().mapNotNull {
                it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange)
            }.single { it.maxValue() > 0f }.value()
            assertEquals(0f, offset(), 1f)
            screen.press(KEYCODE_DPAD_DOWN)
            val moved = offset()
            assertTrue(moved > 0f)
            assertEquals("Done", screen.focused())
            screen.press(KEYCODE_DPAD_UP)
            assertTrue(offset() < moved)
            screen.press(KEYCODE_DPAD_CENTER)
            assertSame(trail, entry.trail)
            assertTrue(screen.focused().orEmpty().contains("About"))
            assertEquals(2, reads)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun dismissingAnUnfinishedProfileDoesNotReplaceTheSummary() {
        show(false, person = true).use { screen ->
            val gate = CompletableDeferred<Unit>()
            pending = gate
            screen.select("About")
            assertEquals(2, reads)
            screen.select("Done")
            gate.complete(Unit)
            screen.settle()
            assertTrue(screen.visible("1 title in your library"))
            assertFalse(screen.visible("Died aged 47 · Albany"))
            assertFalse(screen.visible("Ari was a narrator."))
            screen.select("About")
            assertEquals(3, reads)
            assertTrue(screen.visible("Ari was a narrator."))
            screen.select("Done")
            assertTrue(screen.visible("Died aged 47 · Albany"))
        }
    }

    @Test
    fun guestCreditsCountEpisodes() {
        val totals = ConnectionCoverage(2, 1, 6, 2, 1, 1, 1)
        assertEquals("2/6 episodes · 1 with guest credits", totals.episodeCredits())
        assertEquals("1/1 episode · 1 with guest credits", totals.copy(episodes = 1, episodesWithCredits = 1).episodeCredits())
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun sharedDirectorHasAScopeAndPerFilmCreditsStayWithTheirPoster() {
        show(false, cinema = true, scoped = true).use { screen ->
            screen.picture("connections-scoped-phone")
            assertTrue(screen.visible("Shared by Dune and both matches"))
            assertTrue(screen.visible("Director"))
            assertTrue(screen.visible("Denis Villeneuve"))
            assertTrue(screen.visible("Arrival"))
            assertFalse(screen.visible("Denis Villeneuve · Director"))
            assertFalse(screen.visible("Hans Zimmer · Music"))

            fun scroll(distance: Float) {
                val pane = screen.nodes().single {
                    it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null
                }
                assertTrue(pane.config[SemanticsActions.ScrollBy].action!!.invoke(0f, distance))
                screen.settle()
            }
            scroll(screen.height * .22f)
            screen.picture("connections-scoped-phone-films")
            for (label in listOf("Arrival", "Blade Runner 2049", "Also with Dune", "Composer", "Hans Zimmer")) {
                assertTrue(label, screen.visible(label))
            }
            scroll(screen.height * 2f)
            screen.picture("connections-scoped-phone-subject")
            for (label in listOf("Shared with Dune", "Subject", "Alien world", "Annihilation", "Oscar Isaac")) {
                assertTrue(label, screen.visible(label))
            }
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun aSharedDirectorBranchesToTwoFilmsAndIsDistinctFromTheComposer() {
        show(true, cinema = true, scoped = true).use { screen ->
            screen.picture("connections-scoped-tv")
            for (label in listOf("Shared by Dune and both matches", "Director", "Denis Villeneuve",
                    "Arrival", "Blade Runner 2049", "Composer", "Hans Zimmer")) {
                assertTrue(label, screen.visible(label))
            }
            assertFalse(screen.visible("Hans Zimmer · Music"))
            fun actionTop(title: String) = screen.nodes().single { node ->
                "Details, $title" in node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() &&
                    node.config.getOrNull(SemanticsActions.OnClick) != null
            }.positionInRoot.y
            assertEquals(actionTop("Arrival"), actionTop("Blade Runner 2049"), 1f)
            screen.select("Subject, Alien world")
            assertTrue(screen.visible("Shared with Dune"))
            assertTrue(screen.visible("Annihilation"))
            assertTrue(screen.visible("Oscar Isaac"))
            assertFalse(screen.visible("Hans Zimmer"))
            screen.picture("connections-scoped-tv-subject")
            screen.select("Director, Denis Villeneuve")
            assertTrue(screen.visible("Shared by Dune and both matches"))
            assertFalse(screen.visible("Annihilation"))
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun focusingDetailsKeepsTheEntireSharedTeamAndBothCaptionsInView() {
        show(true, cinema = true, team = true).use { screen ->
            val heading = "Shared by The Signal and both matches"
            for (label in listOf(heading, "Devi Shore", "Ari Lane", "Small Hours", "Blue Hour", "Alex Vega", "Noor Patel")) {
                assertTrue(label, screen.visible(label))
            }
            val scope = screen.nodes().single { node ->
                node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == heading }
            }
            assertTrue(scope.boundsInRoot.height + 1f >= scope.size.height)
            val actions = screen.nodes().filter { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any {
                    it == "Details, Small Hours" || it == "Details, Blue Hour"
                } && node.config.getOrNull(SemanticsActions.OnClick) != null
            }
            assertEquals(2, actions.size)
            assertEquals(actions.first().positionInRoot.y, actions.last().positionInRoot.y, 1f)
            assertTrue(actions.all { it.boundsInRoot.height + 1f >= it.size.height })
        }
    }

    @Test
    fun knownCreditsAndExactDestinationsCanBeNamedWithoutChangingTheRequest() {
        val credit = ConnectionGroup("credits", "Lisa Cholodenko · Director", "Shared credit", emptyList(), emptyList())
        assertEquals("Also directed by" to "Lisa Cholodenko", credit.creditHeading())
        assertNull(credit.copy(detail = "Two of four titles").creditHeading())
        assertNull(credit.copy(title = "Unfamiliar job").creditHeading())
        val item = ConnectionCard("Arrival", "", emptyList(),
            ConnectionLink(SearchMediaId(SearchMediaType.Movie, film), library), emptyList())
        val origin = requireNotNull(connectionOrigin(item.open?.route(), null))
        val exact = ConnectionAction("Explore", origin)
        val other = ConnectionAction("Explore", requireNotNull(connectionOrigin(null, library)))
        assertEquals("Start from Arrival", exact.caption(item))
        assertEquals("Explore", other.caption(item))
        assertEquals(origin, exact.request)
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun remoteCanReachTheSuggestedTitleFromTheDialogHeader() {
        show(true).use { screen ->
            assertTrue(screen.visible("Shelf"))
            assertEquals("Back", screen.focused())
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_CENTER)
            assertTrue(screen.visible("Signal"))
            screen.press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_CENTER)
            assertEquals(film, opened.single().mediaId)
            assertEquals(0, writes)
            // Mimic revealing the parent frame. Only the request survives.
            inDetails.value = false
            screen.settle()
            assertTrue(screen.visible("Signal"))
            assertTrue(screen.focused().orEmpty().contains("Details"))
            assertEquals(3, reads)
            screen.picture("connections-tv")
            screen.select("Back")
            assertTrue(screen.visible("Shelf"))
            assertEquals(4, reads)
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h760dp-port-xxhdpi")
    fun followRequiresAnExplicitTapAndReturningRereadsTheShelf() {
        show(false).use { screen ->
            screen.select("See all matches")
            assertTrue(screen.visible("Signal"))
            assertEquals(0, writes)
            screen.picture("connections-phone")
            screen.select("Follow this connection")
            assertTrue(screen.visible("Unfollow"))
            screen.select("Details")
            assertEquals(film, opened.single().mediaId)
            inDetails.value = false
            screen.settle()
            assertTrue(screen.visible("Unfollow"))
            screen.select("Back")
            assertTrue(screen.visible("Shelf"))
            assertEquals(5, reads)
            assertEquals(1, writes)
            screen.select("Close")
            assertFalse(entry.visible)
        }
    }
}
