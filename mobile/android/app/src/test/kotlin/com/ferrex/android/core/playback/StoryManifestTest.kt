package com.ferrex.android.core.playback

import java.io.ByteArrayInputStream
import org.junit.Assert.*
import org.junit.Test

class StoryManifestTest {
    private val movie = StoryEdition(StoryWork.Movie(11), "a".repeat(64), 600_000)
    private val source = StoryBinding("10000000-0000-4000-8000-000000000001", "cut")
    private val cut = StoryInstructions(listOf(StoryScene(0, 10, 510), StoryScene(0, 2_100, 3_500)),
        listOf(1, 0), listOf(StoryLink(1, replay = listOf(0))))
    private val manifest = StoryManifest(1, listOf(movie), cut)

    @Test fun portableVersionOneUsesTheSameDiscriminatorAndDefaultsAsTheServer() {
        val input = """{"version":1,"editions":[{"work":{"kind":"movie","tmdb_id":11},"sha256":"${"a".repeat(64)}","duration_ms":600000}],"instructions":{"scenes":[{"source":0,"start_ms":10,"end_ms":510},{"source":0,"start_ms":2100,"end_ms":3500}],"order":[1,0],"links":[{"trigger":1,"replay":[0]}]}}"""
        val loaded = StoryManifest.read(input.byteInputStream())
        assertEquals(cut, loaded.instructions)
        assertEquals(listOf(movie), loaded.editions)
        assertEquals(1_900L, loaded.duration())
        for (work in listOf(movie.work, StoryWork.Episode(55, 0, 11), StoryWork.Unknown)) {
            val original = StoryManifest(1, listOf(movie.copy(work = work)), cut)
            val decoded = StoryManifest.decode(original.portable())
            assertEquals(original.editions, decoded.editions)
            assertEquals(work != StoryWork.Unknown, decoded.comparable)
            assertArrayEquals(original.portable(), decoded.portable())
        }
    }

    @Test fun twoEpisodeEditMatchesTheServerExampleAndRequiresAnIndependentPrerequisite() {
        val document = """
            {"version":1,"editions":[
              {"work":{"kind":"episode","series_tmdb_id":3917,"season":1,"episode":1},
               "sha256":"${"a".repeat(64)}","duration_ms":45000},
              {"work":{"kind":"episode","series_tmdb_id":3917,"season":1,"episode":2},
               "sha256":"${"b".repeat(64)}","duration_ms":60000}
            ],"instructions":{"scenes":[
              {"source":0,"start_ms":5000,"end_ms":10500},
              {"source":0,"start_ms":18000,"end_ms":20000},
              {"source":1,"start_ms":9000,"end_ms":14000}
            ],"order":[0,2],"links":[{"trigger":2,"requires":[1],"replay":[0]}]}}
        """.trimIndent()
        val edit = StoryManifest.read(document.byteInputStream())
        assertEquals(10_500L, edit.duration())
        assertEquals(listOf(StoryLink(2, listOf(1), listOf(0))), edit.instructions.links)
        for ((field, invalid) in listOf(
            """"requires":[1]""" to """"requires":[2]""",
            """"trigger":2""" to """"trigger":2,"trigger":2""",
            """"end_ms":10500""" to """"end_ms":10500.0""",
            """"end_ms":10500""" to """"end_ms":105e2""",
        )) {
            val malformed = document.replace(field, invalid)
            assertNotEquals(malformed, document)
            assertTrue(runCatching { StoryManifest.read(malformed.byteInputStream()) }.isFailure)
        }
    }

    @Test fun duplicateForeignDeepAndIncorrectlyTypedFieldsAreRejectedBeforeInspection() {
        val input = manifest.portable().decodeToString()
        val version = """"version":1"""
        for (malformed in listOf(
            input.replace(version, """"version":2"""),
            input.replace(version, """"version":"1""""),
            input.replace(version, """"version":1, "version":1"""),
            input.replace(version, """"vers\u0069on":1, "version":1"""),
            input.replace(version, """"version":1,"url":"file:///test""""),
            input.replace(""""tmdb_id":11""", """"tmdb_id":"11""""),
            input.replace(""""end_ms":510""", """"end_ms":510,"name":"A""""),
            input.replace(""""source":0""", """"source":-1"""),
            input.replace(""""trigger":1""", """"trigger":0"""),
            input.replace(""""order":[1,0]""", """"order":[1,2]"""),
            input.replace(""""start_ms":10""", """"start_ms":11"""),
            input.replace("a".repeat(64), "A".repeat(64)),
            "[".repeat(10_000) + "]".repeat(10_000),
        )) {
            assertTrue(runCatching { StoryManifest.decode(malformed.encodeToByteArray()) }.isFailure)
        }
        assertTrue(runCatching { StoryManifest.decode(byteArrayOf(-65)) }.isFailure)
    }

    @Test fun streamLimitAppliesBeforeTrustingAMissingOrLyingSize() {
        val full = manifest.portable().decodeToString().padEnd(STORY_DOCUMENT_BYTES).encodeToByteArray()
        assertEquals(cut, StoryManifest.read(ByteArrayInputStream(full)).instructions)
        val tooBig = ByteArrayInputStream(full + ByteArray(1_024))
        assertTrue(runCatching { StoryManifest.read(tooBig) }.isFailure)
        assertEquals(1_023, tooBig.available())
    }

    @Test fun editAndLinkBudgetsAreIndependentAndEverySourceMustBeUsed() {
        fun rejected(instructions: StoryInstructions) = assertTrue(runCatching {
            StoryManifest(1, listOf(movie), instructions).duration()
        }.isFailure)
        rejected(cut.copy(links = listOf(StoryLink(1, requires = listOf(4), replay = listOf(0)))))
        rejected(cut.copy(links = listOf(StoryLink(1, requires = listOf(1), replay = listOf(0)))))
        rejected(cut.copy(scenes = listOf(StoryScene(0, 0, 90_001), cut.scenes.last())))
        rejected(cut.copy(links = listOf(StoryLink(1, replay = List(13) { 0 }))))
        rejected(StoryInstructions(listOf(StoryScene(0, 0, movie.duration)), List(73) { 0 }))
        assertTrue(runCatching { StoryManifest(1, listOf(movie, movie), cut).duration() }.isFailure)
        assertTrue(runCatching { StoryManifest(1, listOf(movie.copy(work = StoryWork.Episode(1, -1, 1))), cut).duration() }.isFailure)
        assertFalse(validEditName("\n"))
        assertFalse(validEditName("雨".repeat(41)))
    }

    @Test fun timedMarksSeparateAProtectedTriggerFromTheOrderedFullEdit() {
        val draft = StoryDraft()
        assertTrue(draft.mark(2_025))
        assertFalse(draft.append(2_524))
        assertTrue(draft.append(2_525))
        assertNull(draft.instructions(true))
        assertTrue(draft.append(20_000))
        assertEquals(listOf(StoryScene(0, 2_025, 2_525), StoryScene(0, 8_000, 20_000)), draft.scenes)
        val link = requireNotNull(draft.instructions(true))
        assertTrue(link.order.isEmpty())
        assertEquals(listOf(StoryLink(1, replay = listOf(0))), link.links)
        val full = requireNotNull(draft.instructions(false))
        assertEquals(listOf(0, 1), full.order)
        assertTrue(full.links.isEmpty())
        draft.undo()
        assertTrue(draft.append(1_500))
        assertNull(draft.instructions(true))
        assertTrue(draft.mark(5_000))
        assertNull(draft.instructions(false))
        draft.undo()
        assertNotNull(draft.instructions(false))
    }

    @Test fun crossEpisodeDraftRemapsOrderedRepeatsAndRejectsTheWholeStaleCut() {
        val other = StoryBinding("20000000-0000-4000-8000-000000000002", "episode 1")
        val scenes = listOf(StoryScene(0, 50, 950), StoryScene(0, 33_000, 34_000))
        val parts = DraftBody(listOf(other), StoryInstructions(scenes, listOf(1, 0, 1)))
        val draft = StoryDraft()
        assertTrue(draft.appendCut(source, parts))
        assertEquals(listOf(other), draft.additional)
        assertEquals(listOf(33_000L, 50L, 33_000L), draft.scenes.map { it.start })
        assertNull(draft.instructions(false))
        val before = draft.scenes
        val stale = DraftBody(listOf(other, source.copy(revision = "changed")), StoryInstructions(
            listOf(scenes[0], scenes[1].copy(source = 1)), listOf(0, 1)))
        assertFalse(draft.appendCut(source, stale))
        assertFalse(draft.appendCut(source, DraftBody(parts.sources, cut)))
        assertFalse(draft.appendCut(source, DraftBody(listOf(other, other), stale.instructions)))
        assertFalse(draft.appendCut(source, DraftBody(listOf(other, source), parts.instructions)))
        assertEquals(before, draft.scenes)
        assertTrue(draft.append(5_000))
        val full = requireNotNull(draft.instructions(false))
        assertEquals(listOf(0, 1, 2, 3), full.order)
        assertEquals(listOf(1, 1, 1, 0), full.scenes.map { it.source })
        val callback = requireNotNull(draft.instructions(true))
        assertEquals(StoryLink(3, replay = listOf(0, 1, 2)), callback.links.single())
        repeat(4) { draft.undo() }
        assertTrue(draft.additional.isEmpty())
    }

    @Test fun exactMatchesRequireTheCurrentRevisionAndCannotFallBackToOtherCuts() {
        fun match(status: String, binding: StoryBinding? = null) = StoryReview.inspect(manifest, source,
            StoryMatches(listOf(StoryMatch(status, binding))))
        assertTrue(match("exact", source).reviewed)
        assertTrue(match("other_cut").needsComparison)
        assertFalse(match("other_cut").reviewed)
        assertTrue(runCatching { match("exact", source.copy(revision = "changed")) }.isFailure)
        for (status in listOf("missing", "ambiguous", "future")) {
            assertTrue(runCatching { match(status) }.isFailure)
        }
    }

    @Test fun proposalsNeedAllAudiovisualMatchesAndPerSceneApprovalWithoutOrderChanges() {
        val timed = cut.copy(scenes = cut.scenes.map { it.copy(start = it.start + 50, end = it.end + 50) })
        val revised = StoryManifest(1, listOf(movie.copy(sha256 = "b".repeat(64))), timed)
        val matches = timed.scenes.mapIndexed { i, scene -> Adjustment(i, "matched", StoryInterval(scene.start, scene.end)) }
        val reviewed = StoryProposal(matches, revised).review(manifest, source)
        assertFalse(reviewed.reviewed)
        reviewed.step(true)
        assertTrue(reviewed.reviewed)
        reviewed.step(false)
        assertFalse(reviewed.reviewed)
        val changed = StoryManifest(1, revised.editions, timed.copy(order = listOf(0, 1)))
        assertTrue(runCatching { StoryProposal(matches, changed).review(manifest, source) }.isFailure)
        assertTrue(runCatching { StoryProposal(matches).review(manifest, source) }.isFailure)
        for (status in listOf("visual_only", "gap", "ambiguous", "matched")) {
            val first = Adjustment(0, status, if (status == "matched") StoryInterval(10, 510) else matches[0].candidate)
            val response = StoryProposal(listOf(first, matches.last()), revised)
            assertTrue(runCatching { response.review(manifest, source) }.isFailure)
        }
    }
}
