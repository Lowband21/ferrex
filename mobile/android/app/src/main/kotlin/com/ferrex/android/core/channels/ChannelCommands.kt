package com.ferrex.android.core.channels

import kotlinx.serialization.*
import kotlinx.serialization.json.*
import java.util.UUID

@Serializable internal sealed class FiniteCommand {
    @Serializable @SerialName("start") data class Start(val channel_id: String) : FiniteCommand()
    @Serializable @SerialName("resume") data class Resume(val channel_id: String) : FiniteCommand()
    @Serializable @SerialName("resume_retained") data class ResumeRetained(val ticket: FinitePlaybackTicket) : FiniteCommand()
    @Serializable @SerialName("take_over") data class TakeOver(val channel_id: String) : FiniteCommand()
    @Serializable @SerialName("acquire_idle") data class AcquireIdle(val channel_id: String) : FiniteCommand()
    @Serializable @SerialName("switch") data class Switch(val channel_id: String, val observation: FiniteObservation? = null) : FiniteCommand()
    @Serializable @SerialName("checkpoint") data class Checkpoint(val observation: FiniteObservation) : FiniteCommand()
    @Serializable @SerialName("pause") data class Pause(val observation: FiniteObservation) : FiniteCommand()
    @Serializable @SerialName("exit") data class Exit(val observation: FiniteObservation? = null) : FiniteCommand()
    @Serializable @SerialName("advance") data class Advance(val ticket: FinitePlaybackTicket, val reason: FiniteAdvanceReason, val observation: FiniteObservation? = null) : FiniteCommand()
    @Serializable @SerialName("apply_upcoming") data class ApplyUpcoming(val channel_id: String, val occurrence_ids: List<String>) : FiniteCommand()
    @Serializable @SerialName("next_item") data class NextItem(val ticket: FinitePlaybackTicket, val observation: FiniteObservation? = null) : FiniteCommand()
    @Serializable @SerialName("previous_item") data class PreviousItem(val ticket: FinitePlaybackTicket, val observation: FiniteObservation? = null) : FiniteCommand()
    @Serializable @SerialName("load_failed") data class LoadFailed(val ticket: FinitePlaybackTicket) : FiniteCommand()
}
@Serializable internal enum class FiniteAdvanceReason { @SerialName("eof") Eof, @SerialName("user_skip") UserSkip, @SerialName("unavailable") Unavailable }
@Serializable internal sealed class PersonalCommand {
    @Serializable @SerialName("start") data class Start(val channel_id: String) : PersonalCommand()
    @Serializable @SerialName("resume") data class Resume(val channel_id: String) : PersonalCommand()
    @Serializable @SerialName("resume_retained") data class ResumeRetained(val ticket: PersonalPlaybackTicket) : PersonalCommand()
    @Serializable @SerialName("take_over") data class TakeOver(val channel_id: String) : PersonalCommand()
    @Serializable @SerialName("acquire_idle") data class AcquireIdle(val channel_id: String) : PersonalCommand()
    @Serializable @SerialName("switch") data class Switch(val channel_id: String, val observation: PersonalObservation? = null) : PersonalCommand()
    @Serializable @SerialName("checkpoint") data class Checkpoint(val observation: PersonalObservation) : PersonalCommand()
    @Serializable @SerialName("pause") data class Pause(val observation: PersonalObservation) : PersonalCommand()
    @Serializable @SerialName("exit") data class Exit(val observation: PersonalObservation? = null) : PersonalCommand()
    @Serializable @SerialName("complete_item") data class CompleteItem(val ticket: PersonalPlaybackTicket, val observation: PersonalObservation, val reason: PersonalCompletionReason = PersonalCompletionReason.Eof) : PersonalCommand()
    @Serializable @SerialName("skip_turn") data class SkipTurn(val ticket: PersonalPlaybackTicket, val observation: PersonalObservation? = null) : PersonalCommand()
    @Serializable @SerialName("retry_current") data class RetryCurrent(val ticket: PersonalPlaybackTicket) : PersonalCommand()
    @Serializable @SerialName("next_item") data class NextItem(val ticket: PersonalPlaybackTicket, val observation: PersonalObservation? = null) : PersonalCommand()
    @Serializable @SerialName("previous_item") data class PreviousItem(val ticket: PersonalPlaybackTicket, val observation: PersonalObservation? = null) : PersonalCommand()
    @Serializable @SerialName("load_failed") data class LoadFailed(val ticket: PersonalPlaybackTicket) : PersonalCommand()
}
@Serializable internal enum class PersonalCompletionReason { @SerialName("eof") Eof }
@Serializable internal data class FiniteCommandRequest(val command_id: String, val expected_mode_revision: Long, val expected_session_revision: Long? = null, val expected_definition_revision: Long? = null, val device_id: String, val command: FiniteCommand)
@Serializable internal data class PersonalCommandRequest(val command_id: String, val expected_mode_revision: Long, val expected_session_revision: Long? = null, val expected_definition_revision: Long? = null, val device_id: String, val command: PersonalCommand)

internal fun FiniteObservation.validate() {
    ticket.validate(); validateSample(local_engine_generation, event_sequence, position_ms, duration_ms)
}
internal fun PersonalObservation.validate() {
    ticket.validate(); validateSample(local_engine_generation, event_sequence, position_ms, duration_ms)
}
private fun validateSample(generation: Long, sequence: Long, position: Long, duration: Long?) {
    require(generation >= 0 && sequence >= 0 && position >= 0 && (duration == null || duration > 0))
}
internal fun FiniteCommand.validate() {
    when (this) {
        is FiniteCommand.Start -> channelUuid(channel_id)
        is FiniteCommand.Resume -> channelUuid(channel_id)
        is FiniteCommand.ResumeRetained -> ticket.validate()
        is FiniteCommand.TakeOver -> channelUuid(channel_id)
        is FiniteCommand.AcquireIdle -> channelUuid(channel_id)
        is FiniteCommand.Switch -> { channelUuid(channel_id); observation?.validate() }
        is FiniteCommand.Checkpoint -> observation.validate()
        is FiniteCommand.Pause -> observation.validate()
        is FiniteCommand.Exit -> observation?.validate()
        is FiniteCommand.Advance -> { ticket.validate(); observation?.let { it.validate(); require(it.ticket == ticket) } }
        is FiniteCommand.ApplyUpcoming -> { channelUuid(channel_id); require(occurrence_ids.size <= 50 && occurrence_ids.distinct().size == occurrence_ids.size); occurrence_ids.forEach(::channelUuid) }
        is FiniteCommand.NextItem -> { ticket.validate(); observation?.let { it.validate(); require(it.ticket == ticket) } }
        is FiniteCommand.PreviousItem -> { ticket.validate(); observation?.let { it.validate(); require(it.ticket == ticket) } }
        is FiniteCommand.LoadFailed -> ticket.validate()
    }
}
internal fun PersonalCommand.validate() {
    when (this) {
        is PersonalCommand.Start -> channelUuid(channel_id)
        is PersonalCommand.Resume -> channelUuid(channel_id)
        is PersonalCommand.ResumeRetained -> ticket.validate()
        is PersonalCommand.TakeOver -> channelUuid(channel_id)
        is PersonalCommand.AcquireIdle -> channelUuid(channel_id)
        is PersonalCommand.Switch -> { channelUuid(channel_id); observation?.validate() }
        is PersonalCommand.Checkpoint -> observation.validate()
        is PersonalCommand.Pause -> observation.validate()
        is PersonalCommand.Exit -> observation?.validate()
        is PersonalCommand.CompleteItem -> { ticket.validate(); observation.validate(); require(observation.ticket == ticket) }
        is PersonalCommand.SkipTurn -> { ticket.validate(); observation?.let { it.validate(); require(it.ticket == ticket) } }
        is PersonalCommand.RetryCurrent -> ticket.validate()
        is PersonalCommand.NextItem -> { ticket.validate(); observation?.let { it.validate(); require(it.ticket == ticket) } }
        is PersonalCommand.PreviousItem -> { ticket.validate(); observation?.let { it.validate(); require(it.ticket == ticket) } }
        is PersonalCommand.LoadFailed -> ticket.validate()
    }
}
internal val FiniteCommand.mayLoad get() = this is FiniteCommand.ResumeRetained || this is FiniteCommand.NextItem || this is FiniteCommand.PreviousItem || this is FiniteCommand.Start || this is FiniteCommand.Resume || this is FiniteCommand.TakeOver || this is FiniteCommand.AcquireIdle || this is FiniteCommand.Switch || this is FiniteCommand.Advance
internal val PersonalCommand.mayLoad get() = this is PersonalCommand.ResumeRetained || this is PersonalCommand.NextItem || this is PersonalCommand.PreviousItem || this is PersonalCommand.Start || this is PersonalCommand.Resume || this is PersonalCommand.TakeOver || this is PersonalCommand.AcquireIdle || this is PersonalCommand.Switch || this is PersonalCommand.CompleteItem || this is PersonalCommand.SkipTurn || this is PersonalCommand.RetryCurrent

@Serializable internal enum class ChannelArchiveTarget { Finite, Personal }
@Serializable internal enum class ChannelMutationKind { SaveFinite, SavePersonal, UpdateFinite, UpdatePersonal, FiniteCommand, PersonalCommand, Archive, Follow }
/** Immutable exact request bytes. The operation ID for Archive is local correlation only. */
@Serializable internal class ChannelMutation private constructor(
    val kind: ChannelMutationKind, val operationId: String, val channelId: String?,
    val body: String, val personalNegotiated: Boolean, val collectionNegotiated: Boolean,
    val archiveTarget: ChannelArchiveTarget? = null,
    val followTarget: ChannelFollowTarget? = null,
) {
    val negotiation get() = ChannelNegotiation(personalNegotiated, collectionNegotiated)
    val method get() = if (kind in setOf(ChannelMutationKind.UpdateFinite, ChannelMutationKind.UpdatePersonal)) "PUT" else "POST"
    val endpoint get() = when (kind) {
        ChannelMutationKind.SaveFinite, ChannelMutationKind.SavePersonal -> "/api/v1/channels"
        ChannelMutationKind.UpdateFinite, ChannelMutationKind.UpdatePersonal -> "/api/v1/channels/$channelId"
        ChannelMutationKind.FiniteCommand, ChannelMutationKind.PersonalCommand -> "/api/v1/channel-mode/commands"
        ChannelMutationKind.Archive -> "/api/v1/channels/$channelId/archive"
        ChannelMutationKind.Follow -> "/api/v1/channels/follow"
    }
    val canRetryIdentically get() = kind != ChannelMutationKind.Archive
    fun validate(deviceId: String) {
        channelUuid(operationId); channelId?.let(::channelUuid); require(body.toByteArray().size <= 1_048_576)
        when (kind) {
            ChannelMutationKind.SaveFinite, ChannelMutationKind.SavePersonal -> channelRequestJson.decodeFromString<ChannelSaveRequest>(body).let {
                channelUuid(it.preview_id); require(it.command_id == operationId && channelId == null)
            }
            ChannelMutationKind.UpdateFinite, ChannelMutationKind.UpdatePersonal -> channelRequestJson.decodeFromString<ChannelUpdateRequest>(body).let {
                channelUuid(it.preview_id); require(it.command_id == operationId && it.expected_revision >= 0 && channelId != null)
            }
            ChannelMutationKind.FiniteCommand -> channelRequestJson.decodeFromString<FiniteCommandRequest>(body).let {
                revisions(it.command_id, it.expected_mode_revision, it.expected_session_revision, it.expected_definition_revision)
                require(it.device_id == deviceId); it.command.validate()
            }
            ChannelMutationKind.PersonalCommand -> channelRequestJson.decodeFromString<PersonalCommandRequest>(body).let {
                require(personalNegotiated); revisions(it.command_id, it.expected_mode_revision, it.expected_session_revision, it.expected_definition_revision)
                require(it.device_id == deviceId); it.command.validate()
            }
            ChannelMutationKind.Archive -> channelRequestJson.decodeFromString<ChannelArchiveRequest>(body).let { require(channelId != null && it.expected_revision >= 0 && archiveTarget != null); if (archiveTarget == ChannelArchiveTarget.Personal) require(personalNegotiated) }
            ChannelMutationKind.Follow -> channelRequestJson.decodeFromString<FollowChannelRequest>(body).let {
                require(personalNegotiated && channelId == null && followTarget != null)
                followTarget.validate(); require(it.command_id == operationId && it.media_id == followTarget.mediaId)
            }
        }
        if (kind != ChannelMutationKind.Follow) require(followTarget == null)
        if (kind != ChannelMutationKind.Archive) require(archiveTarget == null)
        if (kind == ChannelMutationKind.SavePersonal || kind == ChannelMutationKind.UpdatePersonal) require(personalNegotiated)
    }
    private fun revisions(id: String, mode: Long, session: Long?, definition: Long?) {
        require(id == operationId && mode >= 0 && (session == null || session >= 0) && (definition == null || definition >= 0))
    }
    companion object {
        fun follow(target: ChannelFollowTarget, negotiation: ChannelNegotiation, commandId: String = UUID.randomUUID().toString()): ChannelMutation {
            target.validate(); require(negotiation.personal)
            return ChannelMutation(ChannelMutationKind.Follow, commandId, null,
                channelRequestJson.encodeToString(FollowChannelRequest(commandId, target.mediaId)), negotiation.personal, negotiation.collection, followTarget = target)
        }
        fun save(previewId: String, personal: Boolean, negotiation: ChannelNegotiation, commandId: String = UUID.randomUUID().toString()) =
            ChannelMutation(if (personal) ChannelMutationKind.SavePersonal else ChannelMutationKind.SaveFinite, commandId, null,
                channelRequestJson.encodeToString(ChannelSaveRequest(previewId, commandId)), negotiation.personal, negotiation.collection)
        fun update(channelId: String, previewId: String, revision: Long, personal: Boolean, negotiation: ChannelNegotiation, commandId: String = UUID.randomUUID().toString()) =
            ChannelMutation(if (personal) ChannelMutationKind.UpdatePersonal else ChannelMutationKind.UpdateFinite, commandId, channelId,
                channelRequestJson.encodeToString(ChannelUpdateRequest(previewId, commandId, revision)), negotiation.personal, negotiation.collection)
        fun finite(channelId: String, request: FiniteCommandRequest, negotiation: ChannelNegotiation) = ChannelMutation(ChannelMutationKind.FiniteCommand,
            request.command_id, channelId, channelRequestJson.encodeToString(request), negotiation.personal, negotiation.collection)
        fun personal(channelId: String, request: PersonalCommandRequest, negotiation: ChannelNegotiation) = ChannelMutation(ChannelMutationKind.PersonalCommand,
            request.command_id, channelId, channelRequestJson.encodeToString(request), negotiation.personal, negotiation.collection)
        fun archive(channelId: String, request: ChannelArchiveRequest, negotiation: ChannelNegotiation, target: ChannelArchiveTarget) = ChannelMutation(ChannelMutationKind.Archive,
            UUID.randomUUID().toString(), channelId, channelRequestJson.encodeToString(request), negotiation.personal, negotiation.collection, target)
    }
}

/** The existing immutable body supplies command kind/revisions; no second journal. */
internal val ChannelMutation.commandKind: String? get() = runCatching {
    channelRequestJson.parseToJsonElement(body).jsonObject["command"]?.jsonObject?.get("kind")?.jsonPrimitive?.content
}.getOrNull()
internal val ChannelMutation.checkpoint get() = commandKind == "checkpoint"
internal val ChannelMutation.critical get() = commandKind in setOf("complete_item", "skip_turn", "advance", "next_item", "previous_item", "exit")
/** It can begin something here, unlike a saved definition, a place or an end. */
internal val ChannelMutation.starts get() = commandKind.let { it != null && it !in setOf("checkpoint", "pause", "exit", "load_failed", "apply_upcoming") }
/** An item was over. Only whoever still sees its last picture gets to see the next one. */
internal val ChannelMutation.ends get() = commandKind == "complete_item" || commandKind == "advance" && runCatching {
    channelRequestJson.parseToJsonElement(body).jsonObject["command"]?.jsonObject?.get("reason")?.jsonPrimitive?.content
}.getOrNull() == "eof"
internal val ChannelMutation.expectedModeRevision: Long? get() = runCatching {
    channelRequestJson.parseToJsonElement(body).jsonObject["expected_mode_revision"]?.jsonPrimitive?.long
}.getOrNull()
internal val ChannelMutation.expectedSessionRevision: Long? get() = runCatching {
    channelRequestJson.parseToJsonElement(body).jsonObject["expected_session_revision"]?.jsonPrimitive?.longOrNull
}.getOrNull()
