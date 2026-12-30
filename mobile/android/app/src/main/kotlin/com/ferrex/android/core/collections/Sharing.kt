package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import java.util.UUID
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
enum class ItemVisibility(val label: String, val audience: String) {
    @SerialName("private") Private("Private", "Only you"),
    @SerialName("shared") Shared("Shared", "You and the people you select"),
    @SerialName("public") Public("Public", "Everyone on this server, including people who join later"),
}

enum class SharingKind { Collection, Channel, Playlist }

@Serializable
enum class ChannelProgress(val label: String, val explanation: String) {
    @SerialName("shared") Shared("Shared", "One saved place. Play joins anyone already watching. Everyone can control playback."),
    @SerialName("individual") Individual("Individual", "Play joins the first viewer, who controls playback. Guests keep their own place and can play separately."),
}

data class SharingTarget(val kind: SharingKind, val id: String, val library: String? = null, val revision: Long? = null) {
    fun path(): String {
        require(UUID.fromString(id).toString() == id.lowercase())
        val group = when (kind) {
            SharingKind.Collection -> "collections"
            SharingKind.Channel -> "channels"
            SharingKind.Playlist -> {
                require(library != null && UUID.fromString(library).toString() == library.lowercase())
                "music/$library/playlists"
            }
        }
        return "/api/v1/$group/$id/visibility"
    }
}

@Serializable
data class SharingSettings(
    val visibility: ItemVisibility,
    val revision: Long,
    @SerialName("is_owner") val isOwner: Boolean,
    @SerialName("can_share_with_users") val canChoose: Boolean,
    @SerialName("shared_user_ids") val selected: List<String> = emptyList(),
    @SerialName("channel_progress") val progress: ChannelProgress? = null,
    @SerialName("record_listens") val recordListens: Boolean? = null,
    @SerialName("music_assistant") val musicAssistant: Boolean? = null,
)

@Serializable
data class SharingPerson(
    val id: String,
    @SerialName("display_name") val displayName: String,
    val username: String,
)

@Serializable
data class SharingChange(
    val visibility: ItemVisibility,
    @SerialName("expected_revision") val revision: Long,
    @SerialName("shared_user_ids") val selected: List<String>,
    @SerialName("channel_progress") val progress: ChannelProgress? = null,
    @SerialName("record_listens") val recordListens: Boolean? = null,
    @SerialName("music_assistant") val musicAssistant: Boolean? = null,
)

/** Only an open editor holds account names. No selection is part of the saved UI state. */
internal data class SharingDraft(
    val saved: SharingSettings,
    val visibility: ItemVisibility = saved.visibility,
    val selected: Set<String> = saved.selected.toSet(),
    val people: List<SharingPerson>? = null,
    val progress: ChannelProgress? = saved.progress,
    val recordListens: Boolean? = saved.recordListens,
    val musicAssistant: Boolean? = saved.musicAssistant,
) {
    val needsPeople get() = saved.isOwner && saved.canChoose && visibility == ItemVisibility.Shared

    fun choose(next: ItemVisibility): SharingDraft {
        if (!saved.isOwner || (next == ItemVisibility.Shared && !saved.canChoose)) return this
        return copy(visibility = next, people = people.takeIf { next == ItemVisibility.Shared },
            musicAssistant = musicAssistant?.let { it && next == ItemVisibility.Public })
    }

    fun loaded(rows: List<SharingPerson>) = if (!needsPeople) this else
        copy(people = rows, selected = selected.intersect(rows.map { it.id }.toSet()))

    fun toggle(id: String): SharingDraft {
        if (!needsPeople || people?.any { it.id == id } != true) return this
        return copy(selected = if (id in selected) selected - id else selected + id)
    }

    fun change(): SharingChange? {
        if (!saved.isOwner) return null
        val ids = if (visibility == ItemVisibility.Shared) {
            if (!saved.canChoose || people == null || selected.isEmpty() ||
                !people.map { it.id }.toSet().containsAll(selected)) return null
            selected.sorted()
        } else emptyList()
        val mode = progress.takeIf { visibility != ItemVisibility.Private && saved.progress != null }
        if (visibility == saved.visibility && ids == saved.selected.sorted() &&
            (mode == null || mode == saved.progress) && recordListens == saved.recordListens &&
            musicAssistant == saved.musicAssistant) return null
        return SharingChange(visibility, saved.revision, ids, mode, recordListens,
            musicAssistant.takeIf { visibility == ItemVisibility.Public })
    }
}

interface SharingTransport {
    suspend fun visibility(authority: CollectionAuthority, target: SharingTarget): ApiResult<SharingSettings> =
        ApiResult.HttpError(404, "Visibility unavailable")
    suspend fun people(authority: CollectionAuthority): ApiResult<List<SharingPerson>> =
        ApiResult.HttpError(404, "Sharing unavailable")
    suspend fun saveVisibility(authority: CollectionAuthority, target: SharingTarget, change: SharingChange): ApiResult<SharingSettings> =
        ApiResult.HttpError(404, "Visibility unavailable")
}

internal class SharingSession(
    private val authority: CollectionAuthority,
    private val transport: SharingTransport,
    val current: () -> Boolean,
    val refreshCollection: () -> Unit,
) {
    private suspend fun <T> checked(request: suspend () -> ApiResult<T>): ApiResult<T> {
        if (!current()) return ApiResult.HttpError(401, "Session changed")
        val result = request()
        return if (current()) result else ApiResult.HttpError(401, "Session changed")
    }
    suspend fun read(target: SharingTarget) = checked { transport.visibility(authority, target) }
    suspend fun people() = checked { transport.people(authority) }
    suspend fun save(target: SharingTarget, change: SharingChange) =
        checked { transport.saveVisibility(authority, target, change) }
}
