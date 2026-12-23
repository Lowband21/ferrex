package com.ferrex.android.core.browse

import com.ferrex.android.core.library.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class LibraryBrowseQueryTest {
    private val sorts = listOf("title", "date_added", "created_at", "release_date", "last_watched", "rating",
        "runtime", "popularity", "bitrate", "file_size", "content_rating", "resolution")
    private val modes = listOf("media_type", "genres_any", "year_range", "rating_range", "resolution_range", "watch_status", "title_overview_search", "content_ratings_any")
    private fun capabilities(modes: List<String> = this.modes) =
        indexCapabilities(LibraryIndexCapabilitiesWire(supported_sorts = sorts, supported_filter_modes = modes))
    private fun rich() = LibraryBrowseQuery(BrowseSortField.FileSize, BrowseSortDirection.Descending,
        listOf(" Drama ", "SCI-FI", "drama"), ScalarRange(1990, 2020), ScalarRange(35, 85),
        ScalarRange(720, 2160), BrowseWatchStatus.RecentlyWatched(14), " moon ", listOf(" pg ", "PG", "R"))
    private val canonical = """{"expression":null,"search":{"text":"moon","fields":["title","overview"],"fuzzy":false},"filters":{"media_type":"movie","library_ids":["$INDEX039_LIBRARY"],"genres":["drama","sci-fi"],"content_ratings":["PG","R"],"year_range":{"min":1990,"max":2020},"rating_range":{"min":35,"max":85},"resolution_range":{"min":720,"max":2160},"watch_status":{"RecentlyWatched":{"days":14}}},"sort":{"primary":"file_size","order":"descending","secondary":null}}"""

    @Test fun parentalRatingsHaveTheirOwnCapabilityAndQueryIdentity() {
        val base = LibraryBrowseQuery(ratingRange = ScalarRange(70, 100))
        val query = base.copy(contentRatings = listOf(" pg ", "PG", "TV-14")).canonical()
        assertEquals(listOf("PG", "TV-14"), query.contentRatings)
        assertNotEquals(base.identityKey, query.identityKey)
        assertEquals(setOf("media_type", "rating_range", "content_ratings_any"), query.requiredFilterModes)
        assertEquals(query.contentRatings, query.requestFilters(BrowseMediaType.Series).content_ratings)
        assertEquals(base, query.toggleContentRating("PG").toggleContentRating("TV-14"))
    }

    @Test fun selectingFieldDefaultsWithoutRewritingExplicitOrRestoredDirections() {
        val resolution = LibraryBrowseQuery().withSelectedSort(BrowseSortField.Resolution)
        assertEquals(BrowseSortDirection.Descending, resolution.direction)
        val reversed = resolution.copy(direction = BrowseSortDirection.Ascending)
        assertEquals(reversed, reversed.withSelectedSort(BrowseSortField.Resolution))
        assertEquals(reversed, indexJson.decodeFromString<LibraryBrowseQuery>(indexJson.encodeToString(reversed)))
        val rating = reversed.withSelectedSort(BrowseSortField.Rating)
        assertEquals(BrowseSortDirection.Descending, rating.direction)
        assertEquals(BrowseSortDirection.Ascending, rating.withSelectedSort(BrowseSortField.Title).direction)
    }

    @Test fun watchVariantsMatchRustWireAndRejectInventedOrMalformedStates() {
        val variants = mapOf<BrowseWatchStatus, String>(BrowseWatchStatus.Unwatched to "\"Unwatched\"",
            BrowseWatchStatus.InProgress to "\"InProgress\"", BrowseWatchStatus.Completed to "\"Completed\"",
            BrowseWatchStatus.RecentlyWatched(7) to """{"RecentlyWatched":{"days":7}}""")
        for ((value, wire) in variants) {
            assertEquals(wire, indexJson.encodeToString(value)); assertEquals(value, indexJson.decodeFromString<BrowseWatchStatus>(wire))
        }
        for (invalid in listOf("\"watched\"", """{"RecentlyWatched":{"days":"7"}}""", """{"RecentlyWatched":{"days":0}}""",
            """{"RecentlyWatched":{"days":7,"other":true}}"""))
            assertTrue(runCatching { indexJson.decodeFromString<BrowseWatchStatus>(invalid) }.isFailure)
    }

    @Test fun stagingCommitsOnlyAcknowledgedQueryAndKeepsLaterDraftEdits() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        val retained = mutableListOf<LibraryBrowseSelection>()
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)),
            retain = { _, _, value -> retained += value })
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies))
        controls.refreshApplied(); assertEquals(12, controls.state.value.allowedSortFields.size)
        controls.editDraft(rich()); assertTrue(controls.state.value.canApply)
        assertEquals(LibraryBrowseQuery(), controls.state.value.applied)
        val release = CompletableDeferred<Unit>()
        transport.read = { b, request -> release.await(); LibraryIndexResult.Success(indexResponse(b, request, listOf(4), 3)
            .copy(normalized_query = indexJson.parseToJsonElement(canonical).jsonObject)) }
        val pending = async { controls.apply() }; runCurrent()
        assertTrue(controls.state.value.loading); assertNull(controls.state.value.order)
        assertEquals(LibraryBrowseQuery(), controls.state.value.applied)
        controls.editDraft(rich().copy(search = "sun")); release.complete(Unit); pending.await()
        assertEquals("moon", controls.state.value.applied.search); assertEquals("sun", controls.state.value.draft.search)
        assertEquals(LibraryPartitionCount(3, 1), controls.state.value.counts)
        assertTrue(controls.state.value.canApply); assertTrue(controls.admitted(controls.state.value.order!!))
        assertEquals(controls.state.value.selection, retained.last())
        controls.clearFilters(); assertNull(controls.state.value.draft.search)
        assertTrue(controls.state.value.draft.contentRatings.isEmpty())
        assertEquals(BrowseSortField.FileSize, controls.state.value.draft.sort)
        controls.cancelDraft(); assertEquals(controls.state.value.applied, controls.state.value.draft)
        assertEquals(2, transport.requests.size)
        controls.close()
    }

    @Test fun immediateSortDoesNotSubmitDraftFiltersAndFailureDoesNotApplyThem() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)))
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)); controls.refreshApplied()
        controls.editDraft(LibraryBrowseQuery(genres = listOf("Drama")))
        controls.chooseSort(BrowseSortField.Rating, BrowseSortDirection.Descending)
        assertEquals(emptyList<String>(), transport.requests.last().filters.genres)
        assertEquals(emptyList<String>(), controls.state.value.applied.genres)
        assertEquals(listOf("drama"), controls.state.value.draft.genres)
        assertEquals(BrowseSortField.Rating, controls.state.value.applied.sort)
        transport.read = { _, _ -> LibraryIndexResult.Failure("HTTP 503") }
        controls.apply(); assertEquals(emptyList<String>(), controls.state.value.applied.genres)
        assertNull(controls.state.value.order); assertEquals("HTTP 503", controls.state.value.error)
        assertTrue(controls.state.value.draftDiffers)
        controls.close()
    }

    @Test fun presentationPreparationMustSucceedAndStayCurrentBeforeApplyAcknowledgement() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        var reject = true
        val release = CompletableDeferred<Unit>()
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)),
            prepare = { order ->
                if (order.query.ratingRange == null) LibraryIndexResult.Success(Unit)
                else if (reject) LibraryIndexResult.Failure("Cached identities are incomplete")
                else { release.await(); LibraryIndexResult.Success(Unit) }
            })
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)); controls.refreshApplied()
        controls.editDraft(LibraryBrowseQuery(ratingRange = ScalarRange(70, 100))); controls.apply()
        assertEquals(LibraryBrowseQuery(), controls.state.value.applied); assertNull(controls.state.value.order)
        assertEquals("Cached identities are incomplete", controls.state.value.error)
        reject = false
        val pending = async { controls.apply() }; runCurrent()
        assertTrue(controls.state.value.loading); assertEquals(LibraryBrowseQuery(), controls.state.value.applied)
        controls.refreshApplied(); val latest = controls.state.value.order!!
        release.complete(Unit); pending.await()
        assertEquals(LibraryBrowseQuery(), controls.state.value.applied)
        assertEquals(latest, controls.state.value.order); assertTrue(controls.admitted(latest))
        controls.close()
    }

    @Test fun rawIncompleteInputsStayVisibleBlockApplyAndSurviveOtherControlsAndRebind() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        var retained = LibraryBrowseSelection()
        fun owner() = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)),
            retain = { _, _, value -> retained = value })
        var controls = owner()
        val library = LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)
        controls.bind(binding, library); controls.refreshApplied()
        controls.editInput(BrowseInputField.YearMin, "2000")
        assertEquals("2000", controls.state.value.inputs.yearMin)
        assertTrue(BrowseInputField.YearMax in controls.state.value.inputErrors)
        assertNull(controls.state.value.draft.yearRange)
        controls.editDraft(controls.state.value.draft.copy(sort = BrowseSortField.FileSize, direction = BrowseSortDirection.Descending))
        controls.toggleGenre(BrowseGenre.Drama)
        controls.apply(); assertEquals(1, transport.requests.size); assertFalse(controls.state.value.canApply)
        controls.close(); controls = owner(); controls.bind(binding, library, retained)
        assertEquals("2000", controls.state.value.inputs.yearMin); assertNotNull(controls.state.value.draftError)
        controls.editInput(BrowseInputField.YearMax, "2020"); controls.selectWatch(BrowseWatchChoice.RecentlyWatched)
        assertEquals("", controls.state.value.inputs.recentDays); assertTrue(BrowseInputField.RecentDays in controls.state.value.inputErrors)
        controls.editInput(BrowseInputField.RecentDays, "14")
        controls.editInput(BrowseInputField.RatingMin, "7."); controls.editInput(BrowseInputField.RatingMax, "8.5")
        assertEquals("7.", controls.state.value.inputs.ratingMin); assertNull(controls.state.value.draft.ratingRange)
        controls.apply(); assertEquals(1, transport.requests.size)
        controls.editInput(BrowseInputField.RatingMin, "7.0")
        controls.editInput(BrowseInputField.Search, "é".repeat(257))
        assertTrue(BrowseInputField.Search in controls.state.value.inputErrors)
        controls.editInput(BrowseInputField.Search, " moon ")
        assertNull(controls.state.value.draftError); assertEquals(" moon ", controls.state.value.inputs.search)
        transport.read = { _, _ -> LibraryIndexResult.Failure("test stops after submission") }
        controls.apply()
        val request = transport.requests.last().filters
        assertEquals(ScalarRange(2000, 2020), request.year_range); assertEquals(ScalarRange(70, 85), request.rating_range)
        assertEquals(BrowseWatchStatus.RecentlyWatched(14), request.watch_status); assertEquals("moon", request.search)
        assertEquals(listOf("drama"), request.genres); assertEquals("file_size", request.sort); assertEquals("descending", request.order)
        for (text in listOf("1.", "1.25", "NaN", "1e1", "10.1", "-1", "99999999999999999999")) {
            val parsed = LibraryBrowseDraftInputs(ratingMin = text, ratingMax = "10.0").parse(LibraryBrowseQuery())
            assertNull(parsed.query); assertTrue(BrowseInputField.RatingMin in parsed.errors)
        }
        controls.clearFilters(); assertEquals(BrowseSortField.FileSize, controls.state.value.draft.sort)
        assertEquals(LibraryBrowseDraftInputs(), controls.state.value.inputs); assertNull(controls.state.value.draftError)
        controls.close()
    }

    @Test fun laterInvalidTextSurvivesAnApplyAcknowledgementAndCancelRestoresAppliedInputs() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)))
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)); controls.refreshApplied()
        controls.editDraft(LibraryBrowseQuery(ratingRange = ScalarRange(70, 100)))
        val release = CompletableDeferred<Unit>()
        transport.read = { b, request -> release.await(); LibraryIndexResult.Success(indexResponse(b, request)) }
        val pending = async { controls.apply() }; runCurrent()
        controls.editInput(BrowseInputField.YearMin, "2x"); release.complete(Unit); pending.await()
        assertEquals(ScalarRange(70, 100), controls.state.value.applied.ratingRange)
        assertEquals("2x", controls.state.value.inputs.yearMin); assertTrue(controls.state.value.draftDiffers)
        assertFalse(controls.state.value.canApply); assertTrue(controls.admitted(controls.state.value.order!!))
        controls.cancelDraft()
        assertEquals("", controls.state.value.inputs.yearMin); assertEquals("7.0", controls.state.value.inputs.ratingMin)
        assertNull(controls.state.value.draftError); assertFalse(controls.state.value.draftDiffers)
        assertEquals(2, transport.requests.size)
        controls.close()
    }

    @Test fun seriesGenreIntentsUseSeriesNamesAndPreserveIncompleteInputs() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)))
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Series", LibraryKind.Series))
        assertFalse(controls.toggleGenre(BrowseGenre.ScienceFiction)); assertFalse(controls.toggleGenre(BrowseGenre.Action))
        controls.editInput(BrowseInputField.ResolutionMin, "1080")
        assertTrue(controls.toggleGenre(BrowseGenre.SciFiFantasy)); assertTrue(controls.toggleGenre(BrowseGenre.ActionAdventure))
        assertEquals(listOf("action & adventure", "sci-fi & fantasy"), controls.state.value.draft.genres)
        assertTrue(BrowseInputField.ResolutionMax in controls.state.value.inputErrors)
        controls.apply(); assertTrue(transport.requests.isEmpty())
        controls.editInput(BrowseInputField.ResolutionMax, "2160")
        transport.read = { _, _ -> LibraryIndexResult.Failure("test stops after submission") }
        controls.apply()
        assertEquals("series", transport.requests.single().filters.media_type)
        assertEquals(listOf("action & adventure", "sci-fi & fantasy"), transport.requests.single().filters.genres)
        assertEquals(ScalarRange(1080, 2160), transport.requests.single().filters.resolution_range)
        controls.close()
    }

    @Test fun invalidDraftBlocksApplyUntilCorrectedOrCancelled() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)))
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)); controls.refreshApplied()
        val valid = LibraryBrowseQuery(ratingRange = ScalarRange(70, 100))
        assertTrue(controls.editDraft(valid)); assertTrue(controls.state.value.canApply)
        assertFalse(controls.editDraft(valid.copy(ratingRange = ScalarRange(90, 30))))
        assertNotNull(controls.state.value.draftError); assertFalse(controls.state.value.canApply)
        val visible = controls.state.value.order!!
        controls.apply()
        assertEquals(1, transport.requests.size); assertEquals(LibraryBrowseQuery(), controls.state.value.applied)
        assertEquals(visible, controls.state.value.order); assertTrue(controls.admitted(visible))
        assertTrue(controls.editDraft(valid)); assertNull(controls.state.value.draftError); assertTrue(controls.state.value.canApply)
        controls.apply(); assertEquals(valid, controls.state.value.applied); assertEquals(2, transport.requests.size)
        assertFalse(controls.editDraft(valid.copy(ratingRange = ScalarRange(90, 30))))
        controls.cancelDraft()
        assertNull(controls.state.value.draftError); assertEquals(valid, controls.state.value.draft)
        assertEquals(2, transport.requests.size); assertTrue(controls.admitted(controls.state.value.order!!))
        controls.close()
    }

    @Test fun immediateSortCannotCrossARebindFromItsRetentionCallback() = runTest {
        val binding = indexBinding(); val replacement = binding.copy(route = binding.route.copy(epoch = 2))
        val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        lateinit var controls: LibraryBrowseControls
        var rebindOnRetain = false
        controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)), retain = { _, _, _ ->
            if (rebindOnRetain) {
                transport.current = replacement
                controls.bind(replacement, LibraryInfo(INDEX039_LIBRARY, "Replacement library", LibraryKind.Movies))
            }
        })
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies))
        controls.refreshApplied()
        val reads = transport.requests.size
        rebindOnRetain = true
        controls.chooseSort(BrowseSortField.Rating, BrowseSortDirection.Descending)
        assertEquals(reads, transport.requests.size)
        assertEquals(LibraryBrowseQuery(), controls.state.value.applied)
        assertFalse(controls.state.value.loading)
        controls.close()
    }

    @Test fun cancelAndRebindFencePendingApplyAndSeriesChoicesRemainPerType() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)))
        controls.bind(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)); controls.refreshApplied()
        controls.editDraft(rich()); val release = CompletableDeferred<Unit>()
        transport.read = { b, request -> withContext(NonCancellable) { release.await() }; LibraryIndexResult.Success(indexResponse(b, request)
            .copy(normalized_query = indexJson.parseToJsonElement(canonical).jsonObject)) }
        val pending = async { controls.apply() }; runCurrent()
        assertNull(controls.state.value.order)
        transport.read = null
        controls.cancelDraft()
        assertFalse(controls.state.value.loading); assertEquals(LibraryBrowseQuery(), controls.state.value.applied)
        val restored = controls.state.value.order!!
        assertEquals(LibraryBrowseQuery(), restored.query); assertTrue(controls.admitted(restored))
        assertEquals(LibraryPartitionCount(3, 3), controls.state.value.counts)
        assertEquals(3, transport.requests.size)
        assertEquals(LibraryBrowseQuery(), transport.requests.last().filters.query())
        val replacement = binding.copy(route = binding.route.copy(epoch = 2))
        transport.current = replacement; transport.read = null
        controls.bind(replacement, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)); controls.refreshApplied()
        val latest = controls.state.value.order!!
        release.complete(Unit); pending.await(); assertEquals(latest, controls.state.value.order); assertTrue(controls.admitted(latest))
        assertEquals(10, capabilities().availableSortFields.count { it.visibleFor(LibraryKind.Series) })
        assertFalse(BrowseSortField.CreatedAt.visibleFor(LibraryKind.Series)); assertFalse(BrowseSortField.Runtime.visibleFor(LibraryKind.Series))
        controls.close()
    }

    @Test fun richScopedRequestAcceptsRustCanonicalShapeAndRejectsChangedPredicates() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        var echoed = canonical
        transport.read = { b, request -> LibraryIndexResult.Success(indexResponse(b, request, listOf(4), 3)
            .copy(normalized_query = indexJson.parseToJsonElement(echoed).jsonObject)) }
        val controller = LibraryIndexController(transport, StandardTestDispatcher(testScheduler))
        val library = LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)
        val result = controller.load(binding, library, rich()) as LibraryIndexResult.Success
        assertEquals(listOf(indexMovie(4)), result.value.items.map { it.media_id.id })
        assertEquals(listOf("drama", "sci-fi"), result.value.query.genres)
        val body = transport.requests.single().wire
        val filters = body.getValue("filters").jsonObject
        assertEquals(indexJson.parseToJsonElement("""{"RecentlyWatched":{"days":14}}"""), filters["watch_status"])
        assertEquals(JsonPrimitive("moon"), filters["search"])
        assertEquals(indexJson.parseToJsonElement("""["PG","R"]"""), filters["content_ratings"])
        val changed = listOf(canonical.replace("\"PG\",\"R\"", "\"PG\""), canonical.replace("\"drama\",\"sci-fi\"", "\"drama\""),
            canonical.replace("\"max\":2020", "\"max\":2019"), canonical.replace("\"min\":35", "\"min\":70"),
            canonical.replace("\"min\":720", "\"min\":480"), canonical.replace("\"days\":14", "\"days\":7"),
            canonical.replace("\"moon\"", "\"sun\""), canonical.replace("\"fuzzy\":false", "\"fuzzy\":true"),
            canonical.replace("\"title\",\"overview\"", "\"title\""), canonical.replace("\"secondary\":null", "\"secondary\":\"title\""),
            canonical.replace(INDEX039_LIBRARY, INDEX_SERVER))
        for (value in changed) { echoed = value; assertTrue(controller.load(binding, library, rich()) is LibraryIndexResult.Failure) }
    }

    @Test fun allAdvertisedSortsAndDirectionsKeepMovieAndSeriesServerOrder() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        transport.read = { b, request ->
            val result = indexResponse(b, request, listOf(5, 3, 4))
            val query = result.normalized_query!!
            LibraryIndexResult.Success(if (request.filters.media_type == "movie") result else result.copy(
                items = result.items.map { it.copy(media_id = it.media_id.copy(kind = "series")) }, movies = emptyList(), series = listOf(0, 1, 2),
                counts = LibraryPartitionCounts(LibraryPartitionCount(0, 0), LibraryPartitionCount(3, 3)),
                normalized_query = JsonObject(query + ("filters" to JsonObject(query.getValue("filters").jsonObject + ("media_type" to JsonPrimitive("series")))))))
        }
        val controller = LibraryIndexController(transport, StandardTestDispatcher(testScheduler))
        for (kind in listOf(LibraryKind.Movies, LibraryKind.Series)) for (field in sorts) for (direction in BrowseSortDirection.entries) {
            val query = LibraryBrowseQuery(BrowseSortField.entries.first { it.wire == field }, direction)
            val result = controller.load(binding, LibraryInfo(INDEX039_LIBRARY, "Library", kind), query) as LibraryIndexResult.Success
            assertEquals(listOf(5, 3, 4).map(::indexMovie), result.value.items.map { it.media_id.id })
            assertEquals(field, transport.requests.last().filters.sort); assertEquals(direction.wire, transport.requests.last().filters.order)
            assertTrue(controller.admitted(result.value))
        }
    }

    @Test fun everyActiveCapabilityIsRequiredBeforeReadingAndBoundsUseUtf8() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        val controller = LibraryIndexController(transport, StandardTestDispatcher(testScheduler))
        for (missing in modes) {
            transport.capability = LibraryIndexResult.Success(capabilities(modes - missing))
            assertTrue(controller.load(binding, LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies), rich()) is LibraryIndexResult.Unsupported)
        }
        assertTrue(transport.requests.isEmpty())
        assertEquals(listOf("\uE000", "\uD800\uDC00"), LibraryBrowseQuery(genres = listOf("\uD800\uDC00", "\uE000")).canonical().genres)
        assertEquals(512, LibraryBrowseQuery(search = "é".repeat(256)).canonical().search!!.toByteArray().size)
        for (invalid in listOf(rich().copy(search = "é".repeat(257)), rich().copy(genres = listOf("é".repeat(101))),
            rich().copy(yearRange = ScalarRange(2020, 1990)), rich().copy(ratingRange = ScalarRange(0, 101)),
            rich().copy(resolutionRange = ScalarRange(0, 65536)), rich().copy(watchStatus = BrowseWatchStatus.RecentlyWatched(0))))
            assertThrows(IllegalArgumentException::class.java) { invalid.canonical() }
    }

    @Test fun delayedRichQueryCannotReplaceNewerQueryOrAuthority() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.capability = LibraryIndexResult.Success(capabilities())
        val controller = LibraryIndexController(transport, StandardTestDispatcher(testScheduler))
        val release = CompletableDeferred<Unit>(); val library = LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)
        transport.read = { b, request -> withContext(NonCancellable) { release.await() }; LibraryIndexResult.Success(indexResponse(b, request)
            .copy(normalized_query = indexJson.parseToJsonElement(canonical).jsonObject)) }
        val old = async { controller.load(binding, library, rich()) }; runCurrent()
        transport.read = null
        val latest = (controller.load(binding, library, LibraryBrowseQuery()) as LibraryIndexResult.Success).value
        release.complete(Unit); assertNull(old.await()); assertTrue(controller.admitted(latest))
        transport.current = binding.copy(route = binding.route.copy(epoch = 2)); assertFalse(controller.admitted(latest))
    }

    @Test fun identityKeyIsTheCanonicalDigestAndItsMemoNeverReachesWireEqualityOrCopies() {
        fun reference(query: LibraryBrowseQuery) = java.security.MessageDigest.getInstance("SHA-256")
            .digest(indexJson.encodeToString(query.canonical()).toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it) }
        val unicode = LibraryBrowseQuery(genres = listOf("Ação", "\uD83C\uDFAC drama", "ÉPIQUE"), search = "  東京 ")
        for (query in listOf(LibraryBrowseQuery(), rich(), unicode)) {
            val wire = indexJson.encodeToString(query)
            val key = query.identityKey
            assertEquals(reference(query), key); assertSame(key, query.identityKey)
            assertEquals(wire, indexJson.encodeToString(query))
            assertFalse(wire.contains("identityKey"))
            val decoded = indexJson.decodeFromString<LibraryBrowseQuery>(wire)
            assertEquals(query, decoded); assertEquals(query.hashCode(), decoded.hashCode()); assertEquals(key, decoded.identityKey)
            assertEquals(key, query.copy().identityKey)
            assertEquals(reference(query.copy(search = "other")), query.copy(search = "other").identityKey)
            assertEquals(LibraryBrowseSelection(query), indexJson.decodeFromString<LibraryBrowseSelection>(indexJson.encodeToString(LibraryBrowseSelection(query))))
        }
        assertEquals(reference(rich()), rich().canonical().identityKey) // Canonical-equivalent queries share a key.
    }
}
