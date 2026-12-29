package com.ferrex.android.core.channels

import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.*

internal fun validHomeSummaryRequest(request: HomeChannelSummariesRequestV1): Boolean = runCatching {
    require(request.version == 1 && request.channel_ids.size <= CHANNEL_HOME_SUMMARIES_MAX && request.channel_ids.distinct().size == request.channel_ids.size)
    request.channel_ids.forEach(::channelUuid)
}.isSuccess
internal fun validHomeSummaries(request: HomeChannelSummariesRequestV1, response: HomeChannelSummariesV1): Boolean = runCatching {
    require(validHomeSummaryRequest(request) && response.version == 1 && validMode(response.mode))
    val ids = response.cards.map { it.channel_id } + response.unavailable_channel_ids
    require(ids.size == request.channel_ids.size && ids.distinct().size == ids.size && ids.toSet() == request.channel_ids.toSet())
    fun item(value: ChannelSummaryItemV1) {
        channelUuid(value.media_id.id); require(value.media_id.kind in setOf("movie", "episode") && value.title.isNotBlank())
        listOfNotNull(value.occurrence_id, value.turn_id, value.source_id).forEach(::channelUuid)
        value.canonical_media_key?.let { key -> key.validate(); require((key is CanonicalMediaKey.Movie) == (value.media_id.kind == "movie")) }
    }
    response.cards.forEach { card ->
        channelUuid(card.channel_id); channelUuid(card.session_id)
        require(card.title.isNotBlank() && card.definition_revision > 0 && card.session_revision >= 0 && card.source_count in 0..50)
        require((card.kind == HomeChannelKindV1.Finite) == (card.server_state is HomeChannelServerStateV1.Finite))
        require(card.follow_role == null || card.follow_role == "normal_personal")
        if (card.kind == HomeChannelKindV1.Finite) require(card.follow_role == null && card.source_count == 1 && !card.future_empty)
        else require(card.future_empty == (card.source_count == 0))
        card.current?.let(::item); card.next_preview?.let(::item)
        if (card.preview_stale && card.next_preview != null) require(card.next_preview.occurrence_id != null &&
            (card.kind == HomeChannelKindV1.Finite || (card.next_preview.turn_id != null &&
                (card.current?.turn_id == null || card.current.turn_id == card.next_preview.turn_id))))
    }
}.isSuccess

internal fun validSourceAdmission(record: ChannelPendingRecord): Boolean = runCatching {
    val source = record.source ?: return true
    channelUuid(source.operationId); record.mutation.validate(record.scope.device)
    val command = when (record.mutation.kind) {
        ChannelMutationKind.FiniteCommand -> channelRequestJson.decodeFromString<FiniteCommandRequest>(record.mutation.body).command
        ChannelMutationKind.PersonalCommand -> channelRequestJson.decodeFromString<PersonalCommandRequest>(record.mutation.body).command
        else -> error("Source action is a channel observation")
    }
    when (command) {
        is FiniteCommand.Checkpoint -> { require(source.purpose == ChannelSourcePurpose.Checkpoint && record.mutation.channelId == command.observation.ticket.channel_id); require(command.observation.local_engine_generation > 0 && command.observation.event_sequence > 0) }
        is PersonalCommand.Checkpoint -> { require(source.purpose == ChannelSourcePurpose.Checkpoint && record.mutation.channelId == command.observation.ticket.ticket.channel_id); require(command.observation.local_engine_generation > 0 && command.observation.event_sequence > 0) }
        is FiniteCommand.Advance -> { require(source.purpose == ChannelSourcePurpose.Eof && command.reason == FiniteAdvanceReason.Eof)
            val observation = requireNotNull(command.observation); require(record.mutation.channelId == command.ticket.channel_id && observation.ticket == command.ticket && observation.local_engine_generation > 0 && observation.event_sequence > 0) }
        is PersonalCommand.CompleteItem -> { require(source.purpose == ChannelSourcePurpose.Eof && command.reason == PersonalCompletionReason.Eof)
            require(record.mutation.channelId == command.ticket.ticket.channel_id && command.observation.local_engine_generation > 0 && command.observation.event_sequence > 0) }
        is PersonalCommand.SkipTurn -> {
            val observation = requireNotNull(command.observation)
            require(source.purpose == ChannelSourcePurpose.SkipTurn && record.mutation.channelId == command.ticket.ticket.channel_id &&
                observation.ticket == command.ticket && observation.local_engine_generation > 0 && observation.event_sequence > 0)
        }
        else -> error("Command is not source EOF/checkpoint/personal SkipTurn")
    }
    source.normalDecisionJson?.let { require(validNormalSourceDecision(source, it)) }
    source.canonicalFactJson?.let { require(validSourceFact(source, it)) }
    when (source.phase) {
        ChannelSourcePhase.Captured, ChannelSourcePhase.External -> require(source.normalDecisionJson == null && source.canonicalFactJson == null)
        ChannelSourcePhase.NormalDelegated -> require(source.purpose in setOf(ChannelSourcePurpose.Eof, ChannelSourcePurpose.Checkpoint) && source.normalDecisionJson != null && source.canonicalFactJson == null)
        ChannelSourcePhase.Canonical -> require(source.canonicalFactJson != null)
    }
    require(source.phase == ChannelSourcePhase.Captured || record.hadUncertainDelivery)
}.isSuccess
/** Correlation only; Runtime's actual typed peer validator additionally checks receipt/context/closure. */
internal fun validSourceFact(source: ChannelSourceAdmission, body: String): Boolean = runCatching {
    require(body.toByteArray().size in 1..131072)
    val node = channelRequestJson.parseToJsonElement(body).jsonObject
    require(node["version"]?.jsonPrimitive?.int == 1 && node["operation_id"]?.jsonPrimitive?.content == source.operationId)
    if (source.purpose == ChannelSourcePurpose.Eof) require(node["eof_accepted"]?.jsonPrimitive?.boolean == true)
}.isSuccess
internal fun validNormalSourceDecision(source: ChannelSourceAdmission, body: String): Boolean = runCatching {
    require(body.toByteArray().size in 1..131072)
    val node = channelRequestJson.parseToJsonElement(body).jsonObject
    require(node["version"]?.jsonPrimitive?.int == 1 && node["operation_id"]?.jsonPrimitive?.content == source.operationId)
    if (source.purpose == ChannelSourcePurpose.Checkpoint) {
        val receipt = com.ferrex.android.core.companion.wire.connectedJson.decodeFromString<com.ferrex.android.core.companion.wire.TransferReceipt>(body)
        require(receipt.state == com.ferrex.android.core.companion.wire.TransferState.Cancelled && !receipt.ownershipCommitted && receipt.sourceOwnershipVerifiedAtClose && receipt.sourceExecutionId != null)
    } else require(source.purpose == ChannelSourcePurpose.Eof)
}.isSuccess
internal fun sameSourceIdentity(a: ChannelSourceAdmission?, b: ChannelSourceAdmission?): Boolean = when {
    a == null || b == null -> a == b
    else -> a.purpose == b.purpose && a.operationId == b.operationId && b.phase.ordinal >= a.phase.ordinal &&
        (a.normalDecisionJson == null || a.normalDecisionJson == b.normalDecisionJson) &&
        (a.canonicalFactJson == null || a.canonicalFactJson == b.canonicalFactJson)
}

internal fun validMode(mode: ChannelMode): Boolean = runCatching {
    require(mode.revision >= 0 && mode.generation >= 0); mode.active_channel_id?.let(::channelUuid); mode.device_id?.let(::channelUuid)
    require(mode.active_channel_id == null || mode.device_id != null)
}.isSuccess
internal fun validDefinition(document: ChannelDocument): Boolean = runCatching {
    channelUuid(document.id); require(document.revision >= 0)
    when (document) {
        is ChannelDocument.Finite -> { require(document.definition.schema_version == 1 && document.definition.preview.schema_version == 1 && document.definition.preview.entries.size <= 50); document.definition.preview.entries.forEach { validEntry(it) } }
        is ChannelDocument.Personal -> { require(document.definition.schema_version == 2); validateSources(document.definition.sources, allowEmpty = true) }
    }
}.isSuccess
private fun validEntry(entry: FiniteEntry) {
    channelUuid(entry.occurrence_id); require(entry.media_id.kind in setOf("movie", "episode")); require(entry.resume_position_ms >= 0)
    require(entry.duration_ms == null || entry.duration_ms > 0)
}
private fun validateSources(sources: List<ChannelSourceEntry>, allowEmpty: Boolean = false) {
    require(sources.size in (if (allowEmpty) 0..50 else 1..50) && sources.map { it.source_id }.distinct().size == sources.size)
    sources.forEach { source ->
        channelUuid(source.source_id)
        when (val locator = source.source) {
            is PersonalSource.Collection -> channelUuid(locator.collection_id)
            is PersonalSource.Series -> require(locator.media_id.kind == "series")
        }
        if (source.progress_policy == ProgressPolicy.Ordinary) require(source.independent_start == null && source.caught_up == CaughtUp.Wait)
    }
}
internal fun validSession(document: ChannelSessionDocument): Boolean = runCatching {
    channelUuid(document.channelId); require(document.revision >= 0)
    when (document) {
        is ChannelSessionDocument.Finite -> document.session.let {
            channelUuid(it.id); channelUuid(it.lineup.id); require(it.position_ms >= 0 && it.lineup.entries.size <= 50 && it.cursor in 0..it.lineup.entries.size)
            require(it.lineup.entries.distinctBy { row -> row.occurrence_id }.size == it.lineup.entries.size)
            it.lineup.entries.forEach(::validEntry); it.ticket?.validate()
        }
        is ChannelSessionDocument.Personal -> document.session.let {
            channelUuid(it.id); require(it.schema_version == 2 && it.position_ms >= 0 && it.definition_revision >= 0 && it.scheduler_revision >= 0 && it.source_states.size <= 50)
            channelUuid(it.round.round_id); require(it.round.number >= 0 && it.round.source_ids.size <= 50 && it.round.source_ids.distinct().size == it.round.source_ids.size)
            require(it.round.next_index in 0..it.round.source_ids.size); it.round.source_ids.forEach(::channelUuid)
            it.current_turn?.let { turn ->
                channelUuid(turn.turn_id); channelUuid(turn.source_id); channelUuid(turn.round_id_at_commit)
                require(turn.items.size in 1..50 && it.item_index in 0..turn.items.size)
                require(turn.items.distinctBy { item -> item.occurrence_id }.size == turn.items.size)
                turn.items.forEach { item ->
                    channelUuid(item.occurrence_id); channelUuid(item.viewing_id); item.canonical_media_key.validate()
                    require(item.media_id.kind in setOf("movie", "episode") && item.progress_policy == turn.progress_policy && item.initial_position_ms >= 0)
                }
            }
            it.ticket?.validate()
        }
    }
}.isSuccess
internal fun validForecast(binding: ChannelBinding, forecast: ChannelForecast, definitionRevision: Long): Boolean = runCatching {
    require(forecast.definition_revision == definitionRevision && forecast.scheduler_revision >= 0 && forecast.watch_revision >= 0 &&
        forecast.policy_revision == binding.policyRevision && forecast.corpus_revision == binding.corpusRevision && forecast.refresh_after_ms > 0)
    require(forecast.turns.size <= 50 && forecast.turns.sumOf { it.items.size } <= 50)
    require(forecast.turns.distinctBy { it.preview_turn_key }.size == forecast.turns.size)
    forecast.turns.forEach { turn ->
        channelUuid(turn.source_id); require(turn.preview_turn_key.isNotBlank())
        turn.items.forEach { item -> item.canonical_media_key.validate(); require(item.media_id.kind in setOf("movie", "episode") && item.resume_position_ms >= 0) }
    }
}.isSuccess
internal fun validDraft(draft: ChannelAuthoringDraft, capabilities: ChannelCapabilities): Boolean = runCatching {
    require(capabilities.finiteSupported)
    fun policy(value: FiniteChannelPolicy) { require(value.max_entries in 1..capabilities.max_entries && value.repeat in capabilities.repeat) }
    fun title(value: String) { require(value.isNotBlank() && value.toByteArray(Charsets.UTF_8).size <= CHANNEL_TITLE_MAX_BYTES) }
    when (draft) {
        is ChannelAuthoringDraft.Finite -> draft.request.let {
            title(it.title); policy(it.policy); channelUuid(it.library_id); require(it.additional_library_ids.size <= 49); it.additional_library_ids.forEach(::channelUuid)
            when (val source = it.source) {
                is FiniteSource.Manual -> require(source.media_ids.size in 1..50)
                is FiniteSource.Filter -> require(source.rule.isNotEmpty())
                is FiniteSource.Proposal -> { require(capabilities.proposal_authoring && it.additional_library_ids.isEmpty()); channelUuid(source.proposal_id) }
                is FiniteSource.Collection -> error("Use negotiated collection preview")
            }
        }
        is ChannelAuthoringDraft.Collection -> draft.request.let { require(capabilities.collectionSupported); title(it.title); policy(it.policy); channelUuid(it.collection_id) }
        is ChannelAuthoringDraft.Personal -> draft.request.let {
            draft.episodeEdits.validate()
            require(capabilities.personalSupported); title(it.draft.title)
            require((it.channel_id == null) == (it.expected_definition_revision == null)); it.channel_id?.let(::channelUuid)
            require(it.expected_definition_revision == null || it.expected_definition_revision >= 0)
            val capability = capabilities.personal_channels!!; val program = it.draft
            validateSources(program.sources, allowEmpty = it.channel_id != null); require(program.sources.size <= capability.max_sources)
            require(program.source_order in capability.source_orders && program.turn_length.wireKind in capability.turn_lengths)
            when (val length = program.turn_length) {
                is TurnLength.EpisodeCount -> require(length.episodes in 1..capability.max_turn_items)
                is TurnLength.ApproximateTime -> require(length.target_ms > 0)
                TurnLength.OneItem -> Unit
            }
            program.sources.forEach { source ->
                require(source.collection_processing in capability.collection_processing && source.progress_policy in capability.progress_policies && source.caught_up in capability.caught_up)
                require(source.independent_start == null || source.independent_start in capability.independent_start)
                if (source.source is PersonalSource.Collection) require(capabilities.collectionSupported)
            }
        }
    }
}.isSuccess
/** A refreshed series can expand to different episodes and new occurrence IDs.
 * The original accepted selection, policy and required sources must survive. */
internal fun FiniteChannelPreview.preservesProgramme(saved: FiniteChannelPreview): Boolean {
    if (saved.request.source !is FiniteSource.Proposal) return true
    if (collection_source != null || saved.collection_source != null ||
        request != saved.request.copy(title = request.title) ||
        entries.size > saved.request.policy.max_entries || authoring_provenance != saved.authoring_provenance) return false
    val required = saved.entries.filter { it.locked }.map { it.source_media_id }.toSet()
    return required.all { source -> entries.any { it.source_media_id == source } } &&
        entries.none { it.source_media_id in required && !it.locked }
}

internal fun validPreview(binding: ChannelBinding, draft: ChannelAuthoringDraft, preview: ChannelAuthoringPreview): Boolean = runCatching {
    channelUuid(preview.id); require(preview.expiresAtMillis > 0)
    when (preview) {
        is ChannelAuthoringPreview.Finite -> {
            val value = preview.value; require(value.schema_version == 1 && value.entries.size <= 50); value.entries.forEach(::validEntry)
            when (draft) {
                is ChannelAuthoringDraft.Finite -> require(value.request == draft.request.copy(title = draft.request.title.trim()))
                is ChannelAuthoringDraft.Collection -> {
                    val evidence = requireNotNull(value.collection_source)
                    require(value.request.title == draft.request.title.trim() && value.request.policy == draft.request.policy &&
                        value.request.source == FiniteSource.Collection(draft.request.collection_id) && evidence.collection_id == draft.request.collection_id)
                    validCollectionEvidence(binding, evidence)
                }
                is ChannelAuthoringDraft.Personal -> error("Unexpected finite preview")
            }
        }
        is ChannelAuthoringPreview.Personal -> {
            val request = (draft as ChannelAuthoringDraft.Personal).request; val value = preview.value
            require(value.schema_version == 2 && value.channel_id == request.channel_id && value.expected_definition_revision == request.expected_definition_revision && value.draft == request.draft)
            validateEpisodeChoices(binding, preview.episodes, draft.episodeEdits)
            val expectedRevision = Math.addExact(request.expected_definition_revision ?: 0, 1)
            require(validForecast(binding, value.forecast, expectedRevision))
            value.source_evidence.forEach { e ->
                require(e.source_id in request.draft.sources.map { it.source_id } && e.complete && e.policy_revision == binding.policyRevision && e.corpus_revision == binding.corpusRevision)
                e.collection_evidence?.let { validCollectionEvidence(binding, it) }
            }
            require(value.initialization.all { it.source_id in request.draft.sources.map { source -> source.source_id } })
        }
    }
}.isSuccess
private fun validCollectionEvidence(binding: ChannelBinding, evidence: CollectionSourceEvidence) {
    require(evidence.version == 1 && evidence.complete && evidence.server_id == binding.route.identity.serverId && evidence.owner_id == binding.route.identity.accountId &&
        evidence.policy_revision == binding.policyRevision && evidence.corpus_revision == binding.corpusRevision && evidence.libraries.all { it in binding.route.permittedLibraries })
}
internal fun finiteCommandCurrent(id: String, command: FiniteCommand, session: FiniteChannelSession?): Boolean = runCatching {
    channelUuid(id); command.validate()
    fun ticket(ticket: FinitePlaybackTicket) { require(ticket.channel_id == id && ticket == session?.ticket) }
    when (command) {
        is FiniteCommand.Start -> require(command.channel_id == id)
        is FiniteCommand.Resume -> require(command.channel_id == id)
        is FiniteCommand.ResumeRetained -> { ticket(command.ticket); require(session?.status == FiniteSessionStatus.Paused) }
        is FiniteCommand.TakeOver -> require(command.channel_id == id)
        is FiniteCommand.AcquireIdle -> require(command.channel_id == id)
        is FiniteCommand.Switch -> {
            require(command.channel_id == id && session != null && session.channel_id != id)
            command.observation?.let { require(it.ticket == session.ticket) }
        }
        is FiniteCommand.Exit -> command.observation?.let { ticket(it.ticket) }
        is FiniteCommand.Checkpoint -> ticket(command.observation.ticket)
        is FiniteCommand.Pause -> ticket(command.observation.ticket)
        is FiniteCommand.Advance -> ticket(command.ticket)
        is FiniteCommand.NextItem -> ticket(command.ticket)
        is FiniteCommand.PreviousItem -> ticket(command.ticket)
        is FiniteCommand.LoadFailed -> ticket(command.ticket)
        is FiniteCommand.ApplyUpcoming -> require(command.channel_id == id && session != null)
    }
}.isSuccess
/** Personal Pause revokes delivery, while this exact retained occurrence can be steered. */
internal fun personalPausedTicketMatches(id: String, ticket: PersonalPlaybackTicket, session: PersonalChannelSession?): Boolean {
    if (session?.status != PersonalSessionStatus.Paused || session.ticket != null || session.channel_id != id) return false
    val turn = session.current_turn ?: return false
    val item = turn.items.getOrNull(session.item_index) ?: return false
    val source = ticket.ticket
    val viewing = ticket.viewing_binding
    return source.channel_id == id && source.session_id == session.id && source.occurrence_id == item.occurrence_id &&
        source.media_id == item.media_id && source.lease_epoch == null && viewing.turn_id == turn.turn_id &&
        viewing.source_id == turn.source_id && viewing.viewing_id == item.viewing_id &&
        viewing.canonical_media_key == item.canonical_media_key && viewing.progress_policy == item.progress_policy &&
        viewing.cursor_id == item.cursor_id && viewing.cursor_cycle == item.cursor_cycle
}

internal fun personalCommandCurrent(id: String, command: PersonalCommand, session: PersonalChannelSession?): Boolean = runCatching {
    channelUuid(id); command.validate()
    fun ticket(ticket: PersonalPlaybackTicket) { require(ticket.ticket.channel_id == id && ticket == session?.ticket) }
    when (command) {
        is PersonalCommand.Start -> require(command.channel_id == id)
        is PersonalCommand.Resume -> require(command.channel_id == id)
        is PersonalCommand.ResumeRetained -> require(personalPausedTicketMatches(id, command.ticket, session))
        is PersonalCommand.TakeOver -> require(command.channel_id == id)
        is PersonalCommand.AcquireIdle -> require(command.channel_id == id)
        is PersonalCommand.Switch -> {
            require(command.channel_id == id && session != null && session.channel_id != id)
            command.observation?.let { require(it.ticket == session.ticket) }
        }
        is PersonalCommand.Exit -> command.observation?.let { ticket(it.ticket) }
        is PersonalCommand.Checkpoint -> ticket(command.observation.ticket)
        is PersonalCommand.Pause -> ticket(command.observation.ticket)
        is PersonalCommand.CompleteItem -> ticket(command.ticket)
        is PersonalCommand.SkipTurn -> ticket(command.ticket)
        is PersonalCommand.RetryCurrent -> ticket(command.ticket)
        is PersonalCommand.NextItem -> if (command.observation == null && session?.status == PersonalSessionStatus.Paused)
            require(personalPausedTicketMatches(id, command.ticket, session)) else ticket(command.ticket)
        is PersonalCommand.PreviousItem -> if (command.observation == null && session?.status == PersonalSessionStatus.Paused)
            require(personalPausedTicketMatches(id, command.ticket, session)) else ticket(command.ticket)
        is PersonalCommand.LoadFailed -> ticket(command.ticket)
    }
}.isSuccess
internal fun validAcknowledgement(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue): Boolean = runCatching {
    when (value) {
        is ChannelMutationValue.Follow -> {
            require(mutation.kind == ChannelMutationKind.Follow && mutation.followTarget != null)
            mutation.validate(binding.deviceId)
            require(validFollowResponse(value.value, mutation.followTarget))
        }
        is ChannelMutationValue.Definition -> {
            require(mutation.kind in setOf(ChannelMutationKind.SaveFinite, ChannelMutationKind.SavePersonal, ChannelMutationKind.UpdateFinite, ChannelMutationKind.UpdatePersonal))
            require(validDefinition(value.value) && (mutation.channelId == null || value.value.id == mutation.channelId))
            require((value.value is ChannelDocument.Personal) == (mutation.kind in setOf(ChannelMutationKind.SavePersonal, ChannelMutationKind.UpdatePersonal)))
            if (mutation.kind in setOf(ChannelMutationKind.UpdateFinite, ChannelMutationKind.UpdatePersonal)) {
                val request = channelRequestJson.decodeFromString<ChannelUpdateRequest>(mutation.body)
                require(value.value.revision > request.expected_revision)
            }
        }
        is ChannelMutationValue.Archive -> {
            require(mutation.kind == ChannelMutationKind.Archive && value.value.channel_id == mutation.channelId)
            val request = channelRequestJson.decodeFromString<ChannelArchiveRequest>(mutation.body)
            require(value.value.archived == request.archived && value.value.revision > request.expected_revision)
        }
        is ChannelMutationValue.LegacyArchive -> {
            require(mutation.kind == ChannelMutationKind.Archive && mutation.archiveTarget == ChannelArchiveTarget.Finite)
            val request = channelRequestJson.decodeFromString<ChannelArchiveRequest>(mutation.body)
            require(value.value.id == mutation.channelId && value.value.archived == request.archived && value.value.revision > request.expected_revision && validDefinition(ChannelDocument.Finite(value.value)))
        }
        is ChannelMutationValue.Command -> {
            require(mutation.kind in setOf(ChannelMutationKind.FiniteCommand, ChannelMutationKind.PersonalCommand))
            val response = value.value; require(validMode(response.mode)); response.session?.let { require(validSession(it)) }
            val finite = if (mutation.kind == ChannelMutationKind.FiniteCommand) channelRequestJson.decodeFromString<FiniteCommandRequest>(mutation.body) else null
            val personal = if (mutation.kind == ChannelMutationKind.PersonalCommand) channelRequestJson.decodeFromString<PersonalCommandRequest>(mutation.body) else null
            require(response.mode.revision >= (finite?.expected_mode_revision ?: personal!!.expected_mode_revision))
            if (mutation.personalNegotiated) {
                val receipt = requireNotNull(response.receipt)
                require(receipt.command_id == mutation.operationId && receipt.mode_revision >= (finite?.expected_mode_revision ?: personal!!.expected_mode_revision))
                if (receipt.mode_revision == response.mode.revision) {
                    response.session?.let { require(receipt.session_revision == it.revision) }
                } else {
                    // A superseded replay settles its original receipt and supplies current mode only.
                    require(receipt.mode_revision < response.mode.revision && receipt.replayed && !receipt.directive_current &&
                        response.session == null && response.directive == null)
                }
            }
            response.session?.let { require(it.channelId == mutation.channelId && (it is ChannelSessionDocument.Personal) == (personal != null)) }
            if (response.receipt?.directive_current == false) require(response.directive == null)
            response.directive?.let { directive ->
                require(finite?.command?.mayLoad == true || personal?.command?.mayLoad == true)
                require(directive.channelId == mutation.channelId && response.mode.active_channel_id == directive.channelId && response.mode.device_id == binding.deviceId)
                when (directive) {
                    is ChannelDirective.Finite -> {
                        require(finite != null); val ticket = directive.ticket; ticket.validate()
                        val session = (response.session as ChannelSessionDocument.Finite).session
                        val entry = session.lineup.entries[session.cursor]
                        require(session.ticket == ticket && session.id == ticket.session_id && response.mode.generation == ticket.server_generation &&
                            entry.occurrence_id == ticket.occurrence_id && entry.media_id == ticket.media_id)
                    }
                    is ChannelDirective.Personal -> {
                        require(personal != null); val wrapper = directive.ticket; wrapper.validate(); val ticket = wrapper.ticket; val viewing = wrapper.viewing_binding
                        val session = (response.session as ChannelSessionDocument.Personal).session
                        val turn = requireNotNull(session.current_turn); val item = turn.items[session.item_index]
                        require(session.ticket == wrapper && session.id == ticket.session_id && response.mode.generation == ticket.server_generation &&
                            turn.turn_id == viewing.turn_id && turn.source_id == viewing.source_id && turn.progress_policy == viewing.progress_policy &&
                            item.occurrence_id == ticket.occurrence_id && item.media_id == ticket.media_id && item.viewing_id == viewing.viewing_id &&
                            item.canonical_media_key == viewing.canonical_media_key && item.progress_policy == viewing.progress_policy &&
                            item.cursor_id == viewing.cursor_id && item.cursor_cycle == viewing.cursor_cycle)
                    }
                }
            }
        }
    }
}.isSuccess
