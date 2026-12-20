package com.ferrex.android.core.channels

import kotlinx.coroutines.CancellationException

/** A screen can be covered or replaced during a page read. The binding,
 * scene, definition revision and negotiated capability must all still match. */
internal class ChannelProgrammeReads(
    private val transport: ChannelTransport,
    private val state: () -> ChannelFeatureState,
    private val options: suspend (ChannelBinding) -> StandardDesktopChannelsCapabilityV1?,
) {
    private fun current(fence: ChannelFeatureFence, revision: Long): ChannelNegotiation? {
        val s = state()
        val selected = s.selected ?: return null
        if (s.binding != fence.binding || s.scene != fence.scene || s.scene.surface != ChannelSurface.TurnBoard ||
            selected.id != s.scene.channelId || selected.revision != revision || selected.archived) return null
        return s.capabilities?.negotiation()?.takeIf { it.personal && it.collection }
    }

    private suspend fun <T> page(
        fence: ChannelFeatureFence, revision: Long, cursor: String?, supported: (StandardDesktopChannelsCapabilityV1) -> Boolean,
        fetch: suspend (String, ChannelNegotiation) -> ChannelResult<T?>,
    ): ChannelResult<T?> {
        val id = fence.scene.channelId ?: return channelLocalFailure("channel_authority_changed")
        val negotiation = current(fence, revision) ?: return channelLocalFailure("channel_authority_changed")
        if (!validChannelCursor(cursor)) return channelLocalFailure("channel_request_invalid")
        return try {
            if (options(fence.binding)?.let(supported) != true) return ChannelResult.Success(null)
            if (current(fence, revision) != negotiation) return channelLocalFailure("channel_authority_changed")
            val value = fetch(id, negotiation)
            if (current(fence, revision) != negotiation) channelLocalFailure("channel_authority_changed") else value
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { ChannelResult.Failure(ChannelFailure("channel_response_invalid", null, ChannelDelivery.ReadOnly)) }
    }

    suspend fun activity(fence: ChannelFeatureFence, revision: Long, cursor: String?): ChannelResult<ChannelActivityPage?> =
        page(fence, revision, cursor, { it.recent_activity_version == 1 }) { id, negotiation ->
            transport.activity(fence.binding, id, cursor, negotiation).also { result ->
                (result as? ChannelResult.Success)?.value?.let { value ->
                    require(value.version == 1 && value.channel_id == id && value.items.size <= 20)
                    require(value.items.distinctBy { it.event_id }.size == value.items.size)
                    require(validChannelCursor(value.next_cursor) && (value.next_cursor == null || value.next_cursor != cursor))
                    value.items.forEach(ChannelActivityEvent::validate)
                }
            }
        }

    suspend fun episodes(fence: ChannelFeatureFence, revision: Long, cursor: String?): ChannelResult<SavedEpisodePage?> =
        page(fence, revision, cursor, { it.independent_selection_version == 1 }) { id, negotiation ->
            require(state().selected is ChannelDocument.Personal)
            transport.savedEpisodes(fence.binding, id, cursor, negotiation).also { result ->
                (result as? ChannelResult.Success)?.value?.let { value ->
                    require(value.version == 1 && value.channel_id == id && value.definition_revision == revision && value.items.size <= 20)
                    require(validChannelCursor(value.next_cursor) && (value.next_cursor == null || value.next_cursor != cursor))
                    validateEpisodeChoices(fence.binding, value.items)
                }
            }
        }
}

/** The only write remains the ordinary confirmed-preview Save. Never fall
 * back to an unfiltered preview when the user included episode edits. */
internal suspend fun ChannelTransport.reviewPersonal(
    binding: ChannelBinding, draft: ChannelAuthoringDraft.Personal, negotiation: ChannelNegotiation,
    selections: Boolean,
): ChannelResult<ChannelAuthoringPreview> {
    val edits = draft.episodeEdits
    if (selections) {
        val request = EpisodePreviewRequest(preview = draft.request, edits = edits.values.toList())
        when (val answer = episodePreview(binding, request, negotiation)) {
            is ChannelResult.Failure -> return answer
            is ChannelResult.Success -> answer.value?.let {
                if (it.version != 1 || it.channel_id != draft.request.channel_id ||
                    it.expected_definition_revision != draft.request.expected_definition_revision || it.preview.content_hash.isBlank())
                    return ChannelResult.Failure(ChannelFailure("channel_response_invalid", null, ChannelDelivery.ReadOnly))
                return ChannelResult.Success(ChannelAuthoringPreview.Personal(it.preview, it.selections))
            }
        }
    }
    if (edits.isNotEmpty()) return ChannelResult.Failure(ChannelFailure("channel_episode_choices_unavailable", null, ChannelDelivery.ReadOnly))
    return when (val answer = personalPreview(binding, draft.request, negotiation)) {
        is ChannelResult.Failure -> answer
        is ChannelResult.Success -> ChannelResult.Success(ChannelAuthoringPreview.Personal(answer.value))
    }
}
