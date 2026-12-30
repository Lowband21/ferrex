package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.ChannelProgress

/** Carry the gesture itself through admission. A late change to the board must
 * never turn Play on my own into permission to move another player. */
internal sealed interface ChannelPlayChoice {
    data object Play : ChannelPlayChoice
    data object Solo : ChannelPlayChoice
    data class Move(val offer: ChannelMoveOffer) : ChannelPlayChoice
}

/** Home, phone and TV all use the local half of the same join-first decision.
 * A local reply never grants permission to displace a live player. */
internal class ChannelPlayChoices(private val progress: ChannelProgress?, val elsewhere: Boolean,
    val move: ChannelMoveOffer? = null, private val privateChannel: Boolean = false) {
    val shared get() = progress == ChannelProgress.Shared
    val individual get() = !shared
    val primary get() = when {
        shared -> "Play together"
        elsewhere -> "Play channel"
        else -> null
    }
    val separate get() = if (move != null) "Move playback here" else "Play on my own"
    val canSeparate get() = individual && (progress != null || move != null)
    fun allows(choice: ChannelPlayChoice) = when (choice) {
        ChannelPlayChoice.Play -> true
        ChannelPlayChoice.Solo -> canSeparate && move == null
        is ChannelPlayChoice.Move -> canSeparate && move == choice.offer
    }
    val explanation get() = move?.let { "Can’t join " + it.source + ". Try Play again or move playback here." }
        ?: if (privateChannel && individual && progress != null)
            "Play joins your other screens at the same scene. Control playback from any screen. Use Devices to add, move or remove a screen."
        else progress?.explanation
    val confirmation get() = (move?.source ?: "Playback on the other device") +
        " will stop. This channel will start here from its saved position."

    fun admission(idle: Boolean, choice: ChannelPlayChoice = ChannelPlayChoice.Play): ChannelAdmission? = when {
        shared || !allows(choice) -> null
        !elsewhere -> ChannelAdmission.Local
        idle -> ChannelAdmission.AcquireIdle
        choice is ChannelPlayChoice.Move -> ChannelAdmission.ConfirmedMove
        else -> null
    }

    fun playLabel(model: ChannelBoardReadModel): String {
        val finite = model as? ChannelBoardReadModel.Finite
        return primary ?: when (model.localPlay.action) {
            ChannelLocalPlayAction.Together -> "Play together"
            ChannelLocalPlayAction.CheckOtherDevice -> "Play channel"
            ChannelLocalPlayAction.TakeOver -> "Switch here"
            ChannelLocalPlayAction.Start ->
                if (finite?.session?.status == FiniteSessionStatus.Exhausted) "Start again" else "Play channel"
            ChannelLocalPlayAction.Switch -> "Switch channel"
            ChannelLocalPlayAction.RetryCurrent, ChannelLocalPlayAction.RetryRefusedLaunch -> "Retry playback"
            ChannelLocalPlayAction.Resume -> if (finite?.updated != null) "Resume current" else "Resume"
            null -> "Play channel"
        }
    }
}

internal val ChannelBoardReadModel.playChoices get() =
    ChannelPlayChoices(board.access?.channel_progress, localPlay.action == ChannelLocalPlayAction.CheckOtherDevice,
        localPlay.move, privateChannel = board.access?.visibility == "private")

/** Artwork and series names can arrive while the player opens. Match the
 * original authorized summary and occurrence, independent of display metadata. */
internal fun ChannelHomeReadState.matchesHomePlayback(expected: ChannelHomeReadKey, card: ChannelHomeCardPresentation): Boolean {
    if (key != expected || supported != true || !fresh || failure != null ||
        card.channelId !in expected.channelIds || !card.hasProgrammeOrSources) return false
    val row = summaries?.cards?.singleOrNull { it.channel_id == card.channelId } ?: return false
    return row.kind == card.kind && row.definition_revision == card.definitionRevision &&
        row.session_id == card.sessionId && row.session_revision == card.sessionRevision &&
        row.current?.media_id == card.current?.mediaId && row.current?.occurrence_id == card.current?.occurrenceId &&
        row.current?.turn_id == card.current?.turnId && row.current?.source_id == card.current?.sourceId
}

/** A card is an invitation to read the channel. Starting a different
 * delivery or moving playback here requires a new choice on its board. */
internal fun ChannelFeatureReadModel.canPlayFromHome(card: ChannelHomeCardPresentation, idle: Boolean = false): Boolean {
    val model = board ?: return false
    val mode = playbackMode ?: return false
    val device = fence?.binding?.deviceId ?: return false
    if (model.board.channelId != card.channelId || model.localPlay.action == null || model.playChoices.shared ||
        mode.active_channel_id != null && mode.device_id != device && !idle) return false
    return when (model) {
        is ChannelBoardReadModel.Finite -> {
            val run = model.session ?: return false
            val current = run.lineup.entries.getOrNull(run.cursor)?.takeIf {
                run.has_started && run.status != FiniteSessionStatus.Exhausted
            }
            card.kind == HomeChannelKindV1.Finite && card.definitionRevision == model.definition.revision &&
                run.id == card.sessionId && run.revision == card.sessionRevision && model.updated == null &&
                current?.occurrence_id == card.current?.occurrenceId && current?.media_id == card.current?.mediaId
        }
        is ChannelBoardReadModel.Personal -> {
            val run = model.session ?: return false
            val turn = run.current_turn
            val current = turn?.items?.getOrNull(run.item_index)
            card.kind == HomeChannelKindV1.Personal && card.definitionRevision == model.definition.revision &&
                run.id == card.sessionId && run.revision == card.sessionRevision &&
                current?.occurrence_id == card.current?.occurrenceId && current?.media_id == card.current?.mediaId &&
                (current == null || (turn?.turn_id == card.current?.turnId && turn?.source_id == card.current?.sourceId &&
                    run.displayItem(current).notice == null))
        }
    }
}

internal fun channelHomePresentation(state: ChannelHomeReadState, resolver: ChannelMediaIdentityResolver): ChannelHomePresentation {
    val key = state.key
    fun item(value: ChannelSummaryItemV1): ChannelHomeItemPresentation {
        val episode = value.canonical_media_key as? CanonicalMediaKey.Episode
        val identity = key?.let { resolver.resolve(it.binding, value.media_id, episode?.let { e -> CanonicalSeriesKey(e.provider, e.series_id) }) }
        val season = episode?.season_number ?: identity?.seasonNumber
        val number = episode?.episode_number ?: identity?.episodeNumber
        return ChannelHomeItemPresentation(value.media_id, value.title, identity?.seriesTitle,
            if (season != null && number != null) "S${season.toString().padStart(2, '0')} E${number.toString().padStart(2, '0')}" else null,
            identity?.posterId, value.occurrence_id, value.turn_id, value.source_id, identity?.wideArt)
    }
    val byId = state.summaries?.cards.orEmpty().associateBy { it.channel_id }
    val cards = key?.channelIds.orEmpty().mapNotNull(byId::get).map { card ->
        ChannelHomeCardPresentation(card.channel_id, card.kind, card.title, card.definition_revision, card.session_id, card.session_revision,
            card.server_state, card.follow_role, card.source_count, card.future_empty, card.current?.let(::item), card.next_preview?.let(::item),
            card.preview_revision, card.preview_stale)
    }
    return ChannelHomePresentation(key, state.loading, state.supported, state.summaries != null && !state.fresh, cards,
        state.summaries?.unavailable_channel_ids.orEmpty(), state.summaries?.mode, state.failure)
}

/** A replay turn contains just the replayed delivery. Forward navigation
 * can point to an already delivered item before any future turns. */
internal val PersonalChannelSession.replayingItem: Boolean
    get() = item_replay || replayNext != null

internal val PersonalChannelSession.replayNext: CommittedTurnItem?
    get() = next_item?.takeIf { next ->
        current_turn?.items?.none { it.occurrence_id == next.occurrence_id } == true
    }

/** Respect a withdrawal in either copy of the same occurrence. */
internal fun PersonalChannelSession.displayItem(item: CommittedTurnItem): CommittedTurnItem {
    if (item.notice != null) return item
    val withdrawn = current_turn?.items?.firstOrNull { it.occurrence_id == item.occurrence_id && it.notice != null }?.notice
        ?: next_item?.takeIf { it.occurrence_id == item.occurrence_id }?.notice
        ?: previous_item?.takeIf { it.occurrence_id == item.occurrence_id }?.notice
    return if (withdrawn == null) item else item.copy(notice = withdrawn)
}

/** Pure projection shared by phone/TV; list positions never become playable identities. */
internal fun ChannelFeatureState.board(resolver: ChannelMediaIdentityResolver): ChannelBoardPresentation? {
    val binding = binding ?: return null; val document = selected ?: return null
    if (scene.channelId != document.id || scene.surface != ChannelSurface.TurnBoard) return null
    val enabled = recoveryRestored && pending == null && !sending && status == ChannelFeatureStatus.Ready
    // The individual session and its forecast are retained for a future
    // mode change. They cannot describe or edit the group's current order.
    if (document.access?.channel_progress == ChannelProgress.Shared) {
        return ChannelBoardPresentation(document.id, document.title, null, emptyList(), emptyList(), false, false,
            enabled && session != null, false, enabled,
            sourceEditable = document.access?.is_owner == true &&
                (document !is ChannelDocument.Finite || document.definition.preview.request.source !is FiniteSource.Proposal ||
                    capabilities?.proposal_authoring == true),
            access = document.access)
    }
    return when (document) {
        is ChannelDocument.Finite -> {
            val session = (session as? ChannelSessionDocument.Finite)?.session
            fun item(entry: FiniteEntry) = channelItemPresentation(binding, entry.occurrence_id, entry.media_id, entry.title, null, null,
                entry.duration_ms, entry.resume_position_ms, ProgressPolicy.Ordinary, resolver).copy(required = entry.locked)
            val current = session?.lineup?.entries?.getOrNull(session.cursor)?.let { entry ->
                ChannelTurnPresentation(entry.occurrence_id, null, ProgressPolicy.Ordinary, listOf(item(entry).copy(positionMs = session.position_ms)), false)
            }
            val future = session?.lineup?.entries?.drop(session.cursor + 1).orEmpty().map { entry ->
                ChannelTurnPresentation(entry.occurrence_id, null, ProgressPolicy.Ordinary, listOf(item(entry)), false)
            }
            ChannelBoardPresentation(document.id, document.title, current, future, emptyList(), false, false,
                enabled && session != null, enabled && session?.ticket != null, enabled,
                sourceEditable = document.access?.is_owner != false &&
                    (document.definition.preview.request.source !is FiniteSource.Proposal || capabilities?.proposal_authoring == true),
                access = document.access)
        }
        is ChannelDocument.Personal -> {
            val session = (session as? ChannelSessionDocument.Personal)?.session
            val current = session?.current_turn?.let { turn ->
                val delivered = turn.items.drop(session.item_index) + listOfNotNull(session.replayNext)
                ChannelTurnPresentation(turn.turn_id, turn.source_id, turn.progress_policy, delivered.mapIndexed { index, original ->
                    val item = session.displayItem(original)
                    if (item.notice != null) {
                        // Preserve the slot, but don't rehydrate redacted data from an older library cache.
                        ChannelItemPresentation(item.occurrence_id, item.media_id, "Unavailable item", null, null, null,
                            null, 0, item.progress_policy, unavailable = true)
                    } else channelItemPresentation(binding, item.occurrence_id, item.media_id, item.title,
                        item.canonical_media_key, item.canonical_series_key, item.duration_ms,
                        if (index == 0) session.position_ms else item.initial_position_ms, item.progress_policy, resolver)
                }, false)
            }
            // A stale projection cannot supply the next title or create new artwork demand.
            // Keep the committed turn available while the guide offers a refresh.
            val checked = (forecast ?: session?.future)?.takeIf { validForecast(binding, it, document.revision) }
            val forecast = checked?.takeUnless { it.stale || forecastFailure != null }
            val future = forecast?.turns.orEmpty().map { turn ->
                ChannelTurnPresentation(turn.preview_turn_key, turn.source_id, turn.progress_policy, turn.items.mapIndexed { index, item ->
                    channelItemPresentation(binding, "${turn.preview_turn_key}:$index", item.media_id, item.title, item.canonical_media_key,
                        (item.canonical_media_key as? CanonicalMediaKey.Episode)?.let { CanonicalSeriesKey(it.provider, it.series_id) },
                        item.duration_ms, item.resume_position_ms, turn.progress_policy, resolver)
                }, turn.partial)
            }
            ChannelBoardPresentation(document.id, document.title, current, future, checked?.notices.orEmpty(), forecast == null,
                forecast?.has_more ?: false, enabled && session != null, enabled && session?.ticket != null, enabled,
                sourceEditable = document.access?.is_owner != false, access = document.access)
        }
    }
}
