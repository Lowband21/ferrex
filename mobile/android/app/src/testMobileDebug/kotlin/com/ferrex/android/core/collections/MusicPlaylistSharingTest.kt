package com.ferrex.android.core.collections

import java.util.UUID
import kotlinx.serialization.json.Json
import org.junit.Assert.*
import org.junit.Test

class MusicPlaylistSharingTest {
    private val author = SharingSettings(ItemVisibility.Private, 7, true, true)

    @Test
    fun independentPlaylistPreservesPrivateVisibilityAndUsesTheSameRevision() {
        val library = UUID.randomUUID().toString()
        val id = UUID.randomUUID().toString()
        val target = SharingTarget(SharingKind.Playlist, id, library, 7)
        assertEquals("/api/v1/music/$library/playlists/$id/visibility", target.path())
        assertTrue(runCatching { target.copy(library = "../").path() }.isFailure)
        val draft = SharingDraft(author.copy(progress = ChannelProgress.Shared, recordListens = true))
        assertNull(draft.change())
        val changed = draft.copy(recordListens = false)
        val request = requireNotNull(changed.change())
        assertEquals(7L, request.revision)
        assertEquals(ItemVisibility.Private, request.visibility)
        assertTrue(request.selected.isEmpty())
        assertNull(request.progress)
        assertTrue(Json.encodeToString(SharingChange.serializer(), request).contains("\"record_listens\":false"))
        val published = requireNotNull(changed.choose(ItemVisibility.Public).change())
        assertEquals(ChannelProgress.Shared, published.progress)
        assertEquals(false, published.recordListens)
    }

    @Test fun householdAccessStartsOffAndDoesNotSurviveGoingPrivate() {
        val draft = SharingDraft(author.copy(recordListens = true, musicAssistant = false))
        val published = draft.choose(ItemVisibility.Public)
        assertEquals(false, published.change()?.musicAssistant)
        val included = published.copy(musicAssistant = true)
        assertTrue(Json.encodeToString(SharingChange.serializer(), requireNotNull(included.change()))
            .contains("\"music_assistant\":true"))
        val closed = included.choose(ItemVisibility.Private)
        assertNull(closed.change())
        assertEquals(false, closed.choose(ItemVisibility.Public).change()?.musicAssistant)
    }
}
