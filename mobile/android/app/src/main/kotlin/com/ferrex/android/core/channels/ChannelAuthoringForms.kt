package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import java.util.UUID

internal const val CHANNEL_TITLE_MAX_BYTES = 200 // Both existing finite and personal reducers use UTF-8 byte length.
internal data class ChannelFormKey(val binding: ChannelBinding, val generation: Long, val revision: Long)
/** Editable view state, including incomplete input. No command identity, receipt or mutation queue. */
internal data class ChannelAuthoringForm(
    val key: ChannelFormKey,
    val editingChannelId: String?,
    val draft: ChannelAuthoringDraft,
    val expectedDefinitionRevision: Long? = null,
    val stagedScene: ChannelScene? = null,
    val stagedDraftRevision: Long? = null,
    val stagedFormRevision: Long? = null,
    val saveOperationId: String? = null,
    val visible: Boolean = true,
    val turnLengthInput: ChannelTurnLengthInput? = (draft as? ChannelAuthoringDraft.Personal)?.request?.draft?.turn_length?.let(::channelTurnLengthInput),
    val navigation: ChannelAuthoringNavigation = ChannelAuthoringNavigation(),
    val sourceDefaults: ChannelPresetSourceDefaultsV1? = null,
    val lineup: ChannelLineupInputs? = ChannelLineupInputs.forDraft(draft),
)
internal data class ChannelFormIssue(val field: String, val code: String)
internal enum class ChannelTurnLengthKind(val wireKind: String) {
    OneItem("one_item"), EpisodeCount("episode_count"), ApproximateTime("approximate_time");
}
/** Retained text belongs to the form, including incomplete input. Wire milliseconds remain exact. */
internal data class ChannelTurnLengthInput(val kind: ChannelTurnLengthKind, val episodes: String = "", val minutes: String = "", val seconds: String = "")
internal fun channelTurnLengthInput(length: TurnLength): ChannelTurnLengthInput = when (length) {
    TurnLength.OneItem -> ChannelTurnLengthInput(ChannelTurnLengthKind.OneItem)
    is TurnLength.EpisodeCount -> ChannelTurnLengthInput(ChannelTurnLengthKind.EpisodeCount, episodes = length.episodes.toString())
    is TurnLength.ApproximateTime -> {
        val remainder = length.target_ms % 60_000
        val fraction = (remainder % 1000).toString().padStart(3, '0').trimEnd('0')
        ChannelTurnLengthInput(ChannelTurnLengthKind.ApproximateTime, minutes = (length.target_ms / 60_000).toString(),
            seconds = (remainder / 1000).toString() + if (fraction.isEmpty()) "" else ".$fraction")
    }
}
private data class ChannelTurnLengthParse(val value: TurnLength? = null, val issue: ChannelFormIssue? = null)
private fun parseChannelTurnLength(input: ChannelTurnLengthInput): ChannelTurnLengthParse {
    fun issue(field: String, code: String) = ChannelTurnLengthParse(issue = ChannelFormIssue(field, code))
    return when (input.kind) {
        ChannelTurnLengthKind.OneItem -> ChannelTurnLengthParse(TurnLength.OneItem)
        ChannelTurnLengthKind.EpisodeCount -> {
            if (input.episodes.isEmpty()) return issue("episodes", "channel_turn_count_required")
            val value = input.episodes.takeIf { it.length <= 19 && it.all { digit -> digit in '0'..'9' } }?.toIntOrNull()
            if (value == null || value < 1) issue("episodes", "channel_turn_count_invalid") else ChannelTurnLengthParse(TurnLength.EpisodeCount(value))
        }
        ChannelTurnLengthKind.ApproximateTime -> {
            if (input.minutes.isEmpty() && input.seconds.isEmpty()) return issue("duration", "channel_turn_duration_required")
            val minutes = if (input.minutes.isEmpty()) 0L else input.minutes.takeIf { it.length <= 19 && it.all { digit -> digit in '0'..'9' } }?.toLongOrNull()
            if (minutes == null || !input.seconds.matches(Regex("([0-9]{1,2}(\\.[0-9]{1,3})?)?"))) return issue("duration", "channel_turn_duration_invalid")
            val parts = input.seconds.ifEmpty { "0" }.split('.')
            val wholeSeconds = parts[0].toLong()
            if (wholeSeconds >= 60) return issue("duration", "channel_turn_duration_invalid")
            val milliseconds = parts.getOrNull(1)?.padEnd(3, '0')?.toLong() ?: 0L
            val target = runCatching { Math.addExact(Math.multiplyExact(minutes, 60_000L), wholeSeconds * 1000 + milliseconds) }.getOrNull()
            if (target == null || target < 1) issue("duration", "channel_turn_duration_invalid") else ChannelTurnLengthParse(TurnLength.ApproximateTime(target))
        }
    }
}
@kotlinx.serialization.Serializable
internal data class ChannelSourceSettings(val processing: CollectionProcessing, val progress: ProgressPolicy,
    val startingPoint: IndependentStart?, val caughtUp: CaughtUp)
internal sealed interface ChannelFormEdit {
    data class Title(val value: String) : ChannelFormEdit
    data class SourceOrderEdit(val value: SourceOrder) : ChannelFormEdit
    data class TurnLengthEdit(val value: TurnLength) : ChannelFormEdit
    data class TurnLengthKindEdit(val value: ChannelTurnLengthKind) : ChannelFormEdit
    data class TurnEpisodeCountInput(val value: String) : ChannelFormEdit
    data class TurnMinutesInput(val value: String) : ChannelFormEdit
    data class TurnSecondsInput(val value: String) : ChannelFormEdit
    data class AddSource(val reference: PersonalSource, val settings: ChannelSourceSettings) : ChannelFormEdit
    data class SourceSettings(val sourceId: String, val value: ChannelSourceSettings) : ChannelFormEdit
    data class RemoveSource(val sourceId: String) : ChannelFormEdit
    data class SourceOrderIds(val sourceIds: List<String>) : ChannelFormEdit
    data object ReplaceSource : ChannelFormEdit
    data object RestoreSource : ChannelFormEdit
    data class LineupMethod(val filter: Boolean) : ChannelFormEdit
    data class Match(val field: ChannelFilterField, val value: String) : ChannelFormEdit
    data class ManualMedia(val mediaIds: List<CollectionMediaId>,
        val picked: Pair<CollectionMediaId, ChannelPickOrigin>? = null) : ChannelFormEdit
    data class Libraries(val primary: String, val additional: List<String> = emptyList()) : ChannelFormEdit
    data class Collection(val collectionId: String) : ChannelFormEdit
    data class FinitePolicy(val value: FiniteChannelPolicy) : ChannelFormEdit
}
internal fun ChannelAuthoringDraft.title(): String = when (this) {
    is ChannelAuthoringDraft.Finite -> request.title
    is ChannelAuthoringDraft.Collection -> request.title
    is ChannelAuthoringDraft.Personal -> request.draft.title
}
internal fun channelDraftForDefinition(document: ChannelDocument): ChannelAuthoringDraft = when (document) {
    is ChannelDocument.Personal -> document.definition.let { ChannelAuthoringDraft.Personal(PersonalPreviewRequest(it.id, it.revision,
        PersonalChannelDraft(it.title, it.source_order, it.turn_length, it.sources.toList()))) }
    is ChannelDocument.Finite -> document.definition.preview.request.let { request ->
        (request.source as? FiniteSource.Collection)?.let { ChannelAuthoringDraft.Collection(CollectionPreviewRequest(request.title, it.collection_id, request.policy)) }
            ?: ChannelAuthoringDraft.Finite(request)
    }
}
internal fun emptyPersonalDraft(order: SourceOrder, length: TurnLength) = ChannelAuthoringDraft.Personal(
    PersonalPreviewRequest(draft = PersonalChannelDraft("", order, length, emptyList())))
internal fun emptyFiniteManualDraft(libraryId: String, policy: FiniteChannelPolicy) = ChannelAuthoringDraft.Finite(
    FinitePreviewRequest("", libraryId, source = FiniteSource.Manual(emptyList()), policy = policy))
internal fun emptyFiniteCollectionDraft(collectionId: String, policy: FiniteChannelPolicy) = ChannelAuthoringDraft.Collection(
    CollectionPreviewRequest("", collectionId, policy))

/** Reordering preserves source IDs; overlapping references deliberately remain distinct outer turns. */
internal fun applyChannelFormEdit(draft: ChannelAuthoringDraft, edit: ChannelFormEdit, newSourceId: () -> String = { UUID.randomUUID().toString() }): ChannelAuthoringDraft? = runCatching {
    if ((draft as? ChannelAuthoringDraft.Finite)?.request?.source is FiniteSource.Proposal) {
        require(edit is ChannelFormEdit.Title)
    }
    when (edit) {
        is ChannelFormEdit.Title -> when (draft) {
            is ChannelAuthoringDraft.Personal -> draft.copy(request = draft.request.copy(draft = draft.request.draft.copy(title = edit.value)))
            is ChannelAuthoringDraft.Finite -> draft.copy(request = draft.request.copy(title = edit.value))
            is ChannelAuthoringDraft.Collection -> draft.copy(request = draft.request.copy(title = edit.value))
        }
        is ChannelFormEdit.SourceOrderEdit -> (draft as ChannelAuthoringDraft.Personal).let { it.copy(request = it.request.copy(draft = it.request.draft.copy(source_order = edit.value))) }
        is ChannelFormEdit.TurnLengthEdit -> (draft as ChannelAuthoringDraft.Personal).let { it.copy(request = it.request.copy(draft = it.request.draft.copy(turn_length = edit.value))) }
        is ChannelFormEdit.TurnLengthKindEdit, is ChannelFormEdit.TurnEpisodeCountInput,
        is ChannelFormEdit.TurnMinutesInput, is ChannelFormEdit.TurnSecondsInput -> error("Text input requires its retained form")
        is ChannelFormEdit.AddSource -> (draft as ChannelAuthoringDraft.Personal).let {
            val id = newSourceId(); channelUuid(id); require(it.request.draft.sources.none { source -> source.source_id == id })
            val setting = edit.settings
            it.copy(request = it.request.copy(draft = it.request.draft.copy(sources = it.request.draft.sources + ChannelSourceEntry(id, edit.reference,
                setting.processing, setting.progress, setting.startingPoint, setting.caughtUp))))
        }
        is ChannelFormEdit.SourceSettings -> (draft as ChannelAuthoringDraft.Personal).let {
            require(it.request.draft.sources.any { source -> source.source_id == edit.sourceId })
            it.copy(request = it.request.copy(draft = it.request.draft.copy(sources = it.request.draft.sources.map { source ->
                if (source.source_id != edit.sourceId) source else source.copy(collection_processing = edit.value.processing,
                    progress_policy = edit.value.progress, independent_start = edit.value.startingPoint, caught_up = edit.value.caughtUp)
            })))
        }
        is ChannelFormEdit.RemoveSource -> (draft as ChannelAuthoringDraft.Personal).let {
            require(it.request.draft.sources.any { source -> source.source_id == edit.sourceId })
            it.copy(request = it.request.copy(draft = it.request.draft.copy(sources = it.request.draft.sources.filterNot { source -> source.source_id == edit.sourceId })))
        }
        is ChannelFormEdit.SourceOrderIds -> (draft as ChannelAuthoringDraft.Personal).let {
            val byId = it.request.draft.sources.associateBy { source -> source.source_id }
            require(edit.sourceIds.size == byId.size && edit.sourceIds.toSet() == byId.keys)
            it.copy(request = it.request.copy(draft = it.request.draft.copy(sources = edit.sourceIds.map(byId::getValue))))
        }
        ChannelFormEdit.ReplaceSource, ChannelFormEdit.RestoreSource,
        is ChannelFormEdit.Match, is ChannelFormEdit.LineupMethod -> error("Switching sources requires the retained form")
        is ChannelFormEdit.ManualMedia -> (draft as ChannelAuthoringDraft.Finite).let {
            require(it.request.source is FiniteSource.Manual)
            it.copy(request = it.request.copy(source = FiniteSource.Manual(edit.mediaIds.toList())))
        }
        is ChannelFormEdit.Libraries -> (draft as ChannelAuthoringDraft.Finite).let {
            it.copy(request = it.request.copy(library_id = edit.primary, additional_library_ids = edit.additional.toList()))
        }
        is ChannelFormEdit.Collection -> (draft as ChannelAuthoringDraft.Collection).let { it.copy(request = it.request.copy(collection_id = edit.collectionId)) }
        is ChannelFormEdit.FinitePolicy -> when (draft) {
            is ChannelAuthoringDraft.Finite -> draft.copy(request = draft.request.copy(policy = edit.value))
            is ChannelAuthoringDraft.Collection -> draft.copy(request = draft.request.copy(policy = edit.value))
            is ChannelAuthoringDraft.Personal -> error("Personal turns use their advertised policy")
        }
    }
}.getOrNull()

internal fun applyChannelAuthoringFormEdit(form: ChannelAuthoringForm, edit: ChannelFormEdit): ChannelAuthoringForm? {
    val personal = form.draft as? ChannelAuthoringDraft.Personal
    val current = personal?.let { form.turnLengthInput ?: channelTurnLengthInput(it.request.draft.turn_length) }
    val input = when (edit) {
        ChannelFormEdit.ReplaceSource, ChannelFormEdit.RestoreSource ->
            return form.switchSavedSource(restore = edit == ChannelFormEdit.RestoreSource)
        is ChannelFormEdit.LineupMethod, is ChannelFormEdit.Match, is ChannelFormEdit.ManualMedia -> return form.changeLineup(edit)
        is ChannelFormEdit.TurnLengthKindEdit -> current?.copy(kind = edit.value) ?: return null
        is ChannelFormEdit.TurnEpisodeCountInput -> current?.copy(episodes = edit.value) ?: return null
        is ChannelFormEdit.TurnMinutesInput -> current?.copy(minutes = edit.value) ?: return null
        is ChannelFormEdit.TurnSecondsInput -> current?.copy(seconds = edit.value) ?: return null
        is ChannelFormEdit.TurnLengthEdit -> if (personal != null) channelTurnLengthInput(edit.value) else return null
        else -> return applyChannelFormEdit(form.draft, edit)?.let { form.copy(draft = it) }
    }
    val parsed = parseChannelTurnLength(input)
    val changed = parsed.value?.let { applyChannelFormEdit(form.draft, ChannelFormEdit.TurnLengthEdit(it)) } ?: form.draft
    return form.copy(draft = changed, turnLengthInput = input)
}

internal fun channelFormIssues(binding: ChannelBinding, draft: ChannelAuthoringDraft, capabilities: ChannelCapabilities?): List<ChannelFormIssue> {
    val issues = mutableListOf<ChannelFormIssue>(); val title = draft.title()
    if (title.isBlank()) issues += ChannelFormIssue("title", "channel_title_required")
    if (title.toByteArray(Charsets.UTF_8).size > CHANNEL_TITLE_MAX_BYTES) issues += ChannelFormIssue("title", "channel_title_too_long")
    when (draft) {
        is ChannelAuthoringDraft.Personal -> {
            if (draft.request.channel_id == null && draft.request.draft.sources.isEmpty()) issues += ChannelFormIssue("sources", "channel_source_required")
            if (draft.request.draft.sources.map { it.source_id }.distinct().size != draft.request.draft.sources.size) issues += ChannelFormIssue("sources", "channel_duplicate_source_id")
        }
        is ChannelAuthoringDraft.Finite -> {
            if (draft.request.library_id !in binding.route.permittedLibraries || draft.request.additional_library_ids.any { it !in binding.route.permittedLibraries })
                issues += ChannelFormIssue("libraries", "channel_library_unavailable")
            if ((draft.request.source as? FiniteSource.Manual)?.media_ids?.isEmpty() == true) issues += ChannelFormIssue("media", "channel_media_required")
        }
        is ChannelAuthoringDraft.Collection -> if (runCatching { channelUuid(draft.request.collection_id) }.isFailure) issues += ChannelFormIssue("collection", "channel_collection_required")
    }
    if (capabilities == null) issues += ChannelFormIssue("capabilities", "channel_capability_unavailable")
    else if (issues.isEmpty() && !validDraft(draft, capabilities)) issues += ChannelFormIssue("program", "channel_policy_unavailable")
    return issues
}

/** A retained local edit never silently adopts a later saved definition revision. */
internal fun channelAuthoringIssues(state: ChannelFeatureState, form: ChannelAuthoringForm): List<ChannelFormIssue> {
    val issues = channelFormIssues(form.key.binding, form.draft, state.capabilities).toMutableList()
    (form.draft as? ChannelAuthoringDraft.Personal)?.let { personal ->
        val input = form.turnLengthInput ?: channelTurnLengthInput(personal.request.draft.turn_length)
        val parsed = parseChannelTurnLength(input)
        parsed.issue?.let(issues::add)
        val capability = state.capabilities?.personal_channels
        if (capability != null && input.kind.wireKind !in capability.turn_lengths) issues += ChannelFormIssue("turn_length", "channel_turn_unavailable")
        if (parsed.value is TurnLength.EpisodeCount && capability != null && parsed.value.episodes > capability.max_turn_items)
            issues += ChannelFormIssue("episodes", "channel_turn_count_limit")
        if (parsed.value != null && parsed.value != personal.request.draft.turn_length) issues += ChannelFormIssue("turn_length", "channel_turn_input_changed")
    }
    if ((form.draft as? ChannelAuthoringDraft.Finite)?.request?.source is FiniteSource.Filter && form.lineup?.validMinutes == false)
        issues += ChannelFormIssue("minutes", "channel_filter_runtime_invalid")
    if (form.outOfScopePicks().isNotEmpty())
        issues += ChannelFormIssue("libraries", "channel_pick_library_required")
    val id = form.editingChannelId
    if (id != null) {
        val expected = form.expectedDefinitionRevision
        val known = listOfNotNull(state.selected?.takeIf { it.id == id }?.revision, state.definitions.find { it.id == id }?.revision).maxOrNull()
        if (expected == null || (known != null && known != expected)) issues += ChannelFormIssue("definition", "channel_definition_changed")
    }
    return issues
}
