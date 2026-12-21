package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.serialization.json.*

/** Remember the library of a pick even after a different library replaces
 * the resident cache. Kept on this form, never in the preview or command. */
internal data class ChannelPickOrigin(val library: String, val label: String? = null)

internal fun ChannelAuthoringForm.outOfScopePicks(
    libraryOf: (CollectionMediaId) -> String? = { null },
): Map<CollectionMediaId, String> {
    val request = (draft as? ChannelAuthoringDraft.Finite)?.request ?: return emptyMap()
    val manual = request.source as? FiniteSource.Manual ?: return emptyMap()
    return buildMap {
        for (id in manual.media_ids) {
            val library = lineup?.origins?.get(id)?.library ?: libraryOf(id) ?: continue
            if (library != request.library_id && library !in request.additional_library_ids) put(id, library)
        }
    }
}

/** Both ways to build a lineup keep their input while the editor is open.
 * Only the active source enters a preview, and incomplete minutes stay local. */
internal data class ChannelLineupInputs(
    val titles: List<CollectionMediaId> = emptyList(),
    val genre: String = "",
    val title: String = "",
    val minutes: String = "",
    val origins: Map<CollectionMediaId, ChannelPickOrigin> = emptyMap(),
) {
    val validMinutes: Boolean
        get() = minutes.isBlank() || (minutes.trim().toLongOrNull() ?: 0) > 0

    fun filter(): FiniteSource.Filter {
        fun clause(name: String, op: String, type: String, value: JsonPrimitive) = buildJsonObject {
            put("type", "field")
            put("field", name)
            put("operator", op)
            putJsonObject("value") { put("type", type); put("value", value) }
        }
        val clauses = buildJsonArray {
            if (genre.isNotBlank()) add(clause("genre", "contains", "string", JsonPrimitive(genre.trim())))
            if (title.isNotBlank()) add(clause("title", "contains", "string", JsonPrimitive(title.trim())))
            minutes.trim().toLongOrNull()?.takeIf { it > 0 }?.let {
                add(clause("runtime_minutes", "less_than_or_equal", "integer", JsonPrimitive(it)))
            }
        }
        return FiniteSource.Filter(buildJsonObject {
            put("schema_version", 1)
            putJsonObject("predicate") { put("type", "all"); put("clauses", clauses) }
            putJsonObject("sort") { put("schema_version", 1); put("tie_breaker", "stable_media_key") }
            putJsonObject("limit") { put("schema_version", 1); put("window", "all") }
        })
    }

    companion object {
        /** Only offer field edits when every predicate, sort, limit and
         * extension can be reproduced exactly. Preserve all other sources. */
        fun forDraft(draft: ChannelAuthoringDraft): ChannelLineupInputs? {
            val request = (draft as? ChannelAuthoringDraft.Finite)?.request ?: return null
            val source = request.source
            if (source is FiniteSource.Manual) {
                // A single-library preview establishes the origin of all its
                // sources. A multi-library preview needs a qualified lookup.
                val origins = if (request.additional_library_ids.isEmpty() && request.library_id.isNotBlank())
                    source.media_ids.associateWith { ChannelPickOrigin(request.library_id) } else emptyMap()
                return ChannelLineupInputs(titles = source.media_ids, origins = origins)
            }
            if (source !is FiniteSource.Filter) return null
            val predicate = source.rule["predicate"] as? JsonObject ?: return null
            val fields = predicate["clauses"] as? JsonArray ?: return null
            if (fields.size > 3) return null
            var inputs = ChannelLineupInputs()
            for (entry in fields) {
                val field = entry as? JsonObject ?: return null
                val payload = field["value"] as? JsonObject ?: return null
                val value = (payload["value"] as? JsonPrimitive)?.contentOrNull ?: return null
                inputs = when ((field["field"] as? JsonPrimitive)?.content) {
                    "genre" -> inputs.copy(genre = value)
                    "title" -> inputs.copy(title = value)
                    "runtime_minutes" -> inputs.copy(minutes = value)
                    else -> return null
                }
            }
            return inputs.takeIf { it.validMinutes && it.filter() == source }
        }
    }
}

/** A local, confirmed change of source. Never part of the preview request.
 * Only this definition can be replaced or put back in the editor. */
internal data class ReplacedChannelSource(val channel: String, val revision: Long, val original: FinitePreviewRequest)

internal fun ChannelAuthoringForm.switchSavedSource(restore: Boolean): ChannelAuthoringForm? {
    val finite = draft as? ChannelAuthoringDraft.Finite ?: return null
    val id = editingChannelId ?: return null
    val revision = expectedDefinitionRevision ?: return null
    if (saveOperationId != null || navigation.reviewing || navigation.picker != null) return null
    val request = finite.request
    val next = if (restore) {
        val saved = finite.replacing?.takeIf { it.channel == id && it.revision == revision } ?: return null
        ChannelAuthoringDraft.Finite(saved.original.copy(title = request.title))
    } else {
        if (finite.replacing != null || lineup != null ||
            (request.source !is FiniteSource.Proposal && request.source !is FiniteSource.Filter)) return null
        ChannelAuthoringDraft.Finite(request.copy(source = FiniteSource.Manual(emptyList())),
            ReplacedChannelSource(id, revision, request))
    }
    return copy(draft = next, lineup = ChannelLineupInputs.forDraft(next), navigation = ChannelAuthoringNavigation(),
        stagedScene = null, stagedDraftRevision = null, stagedFormRevision = null)
}

internal fun FiniteChannelPreview.matchesSavedSource(saved: FiniteChannelDefinition?, draft: ChannelAuthoringDraft): Boolean {
    val changed = (draft as? ChannelAuthoringDraft.Finite)?.replacing
        ?: return saved == null || preservesProgramme(saved.preview)
    // validPreview has already checked the exact new request. A replacement
    // cannot inherit required titles, collection evidence or proposal provenance.
    return saved != null && saved.id == changed.channel && saved.revision == changed.revision &&
        saved.preview.request.source == changed.original.source &&
        (request.source is FiniteSource.Manual || request.source is FiniteSource.Filter) &&
        collection_source == null && authoring_provenance == null && entries.none { it.locked }
}

internal enum class ChannelFilterField { Genre, Title, Minutes }

internal fun ChannelAuthoringForm.changeLineup(edit: ChannelFormEdit): ChannelAuthoringForm? {
    val finite = draft as? ChannelAuthoringDraft.Finite ?: return null
    val inputs = lineup ?: return null
    val active = finite.request.source
    val next = when (edit) {
        is ChannelFormEdit.ManualMedia -> {
            if (active !is FiniteSource.Manual) return null
            val origins = inputs.origins.filterKeys { it in edit.mediaIds }.toMutableMap()
            edit.picked?.let { (id, origin) ->
                if (id !in edit.mediaIds || id in active.media_ids || origin.library !in key.binding.route.permittedLibraries ||
                    (origin.library != finite.request.library_id && origin.library !in finite.request.additional_library_ids)) return null
                origins[id] = origin
            }
            inputs.copy(titles = edit.mediaIds.toList(), origins = origins)
        }
        is ChannelFormEdit.LineupMethod -> inputs
        is ChannelFormEdit.Match -> {
            if (active !is FiniteSource.Filter) return null
            when (edit.field) {
                ChannelFilterField.Genre -> inputs.copy(genre = edit.value)
                ChannelFilterField.Title -> inputs.copy(title = edit.value)
                ChannelFilterField.Minutes -> inputs.copy(minutes = edit.value)
            }
        }
        else -> return null
    }
    val filtered = (edit as? ChannelFormEdit.LineupMethod)?.filter ?: (active is FiniteSource.Filter)
    val source = if (filtered) next.filter() else FiniteSource.Manual(next.titles)
    return copy(draft = finite.copy(request = finite.request.copy(source = source)), lineup = next)
}
