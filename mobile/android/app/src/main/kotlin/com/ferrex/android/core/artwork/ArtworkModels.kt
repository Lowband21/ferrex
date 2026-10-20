package com.ferrex.android.core.artwork

import kotlinx.serialization.Serializable
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import com.ferrex.android.core.image.BackdropImageSize
import kotlinx.serialization.json.Json
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey

internal val artworkJson = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = true }
@Serializable data class ArtworkEntity(val kind: String, val id: String) {
    init { require(kind == "channel" || kind == "collection"); require(java.util.UUID.fromString(id).toString() == id) }
}
@Serializable data class ArtworkCrop(val x: Int = 0, val y: Int = 0, val width: Int = 10000, val height: Int = 10000) {
    init { require(x >= 0 && y >= 0 && width in 1..10000 && height in 1..10000 && x + width <= 10000 && y + height <= 10000) }
}
@OptIn(ExperimentalSerializationApi::class)
@Serializable data class ArtworkVariant(val iid: String, val origin: String, val crop: ArtworkCrop = ArtworkCrop(),
    @EncodeDefault(EncodeDefault.Mode.NEVER) val image_source: ArtworkImageSource? = null)
@Serializable data class ArtworkImageSource(val kind: String, val category: String? = null) {
    fun key(iid: String, slot: ArtworkSlot): ImageRequestKey? = when(kind) {
        "attached_blob" -> ImageRequestKey(iid, slot.category)
        "catalog" -> when(category) {
            "poster" -> ImageRequestKey(iid, BrowseImageCategory.Poster)
            "backdrop" -> ImageRequestKey(iid, BrowseImageCategory.Backdrop, BackdropImageSize.W780)
            "thumbnail" -> ImageRequestKey(iid, BrowseImageCategory.Episode)
            "profile" -> ImageRequestKey(iid, BrowseImageCategory.Profile)
            else -> null
        }
        else -> null
    }
}
data class ArtworkCapabilities(val supported: Boolean, val sourceMetadataVersion: Int? = null)
@Serializable data class ArtworkPresentation(val revision: Long, val poster: ArtworkVariant? = null, val backdrop: ArtworkVariant? = null, val thumbnail: ArtworkVariant? = null) {
    fun variant(slot: ArtworkSlot) = when (slot) { ArtworkSlot.Poster -> poster; ArtworkSlot.Backdrop -> backdrop; ArtworkSlot.Thumbnail -> thumbnail }
    fun command(): ArtworkCommand = ArtworkCommand(expected_revision = revision, poster = poster.override(), backdrop = backdrop.override(), thumbnail = thumbnail.override())
}
/** The display frame may inherit a poster; its manifest key still belongs to that source slot. */
data class ArtworkDisplaySource(val variant: ArtworkVariant, val sourceSlot: ArtworkSlot) {
    val key: ImageRequestKey? get() = variant.imageKey(sourceSlot)
}
fun ArtworkPresentation.imageSource(target: ArtworkSlot): ArtworkDisplaySource? =
    variant(target)?.let { ArtworkDisplaySource(it, target) }
        ?: poster?.let { ArtworkDisplaySource(it, ArtworkSlot.Poster) }
/** A known chooser key is provenance for this exact IID, never permission to replace it. */
fun ArtworkVariant.imageKey(target: ArtworkSlot, knownSource: ImageRequestKey? = null, sourceMetadataVersion: Int? = null): ImageRequestKey? {
    image_source?.let { return it.key(iid, target) }
    knownSource?.takeIf { it.iid == iid }?.let { return it }
    // v1 automatic slots are canonical, and attached uploads accept every category.
    if (origin == "automatic" || origin == "uploaded") return ImageRequestKey(iid, target.category)
    // v1 Poster/Backdrop choosers are category restricted. Thumbnail accepts several sources.
    if (sourceMetadataVersion == null && target != ArtworkSlot.Thumbnail) return ImageRequestKey(iid, target.category)
    return null
}
fun ArtworkPresentation.withoutImageSources() = copy(poster = poster?.copy(image_source = null),
    backdrop = backdrop?.copy(image_source = null), thumbnail = thumbnail?.copy(image_source = null))
internal fun ArtworkDraft.forJournal() = copy(base = base.withoutImageSources())
private fun ArtworkVariant?.override(): ArtworkOverride? = this?.takeIf { it.origin != "automatic" }?.let { ArtworkOverride(ArtworkSource("existing", iid = it.iid), it.crop) }
@Serializable enum class ArtworkSlot(val label: String, val category: BrowseImageCategory) {
    Poster("Poster", BrowseImageCategory.Poster), Backdrop("Backdrop", BrowseImageCategory.Backdrop), Thumbnail("Thumbnail", BrowseImageCategory.Episode)
}
@Serializable(with = ArtworkSourceSerializer::class) data class ArtworkSource(val kind: String, val iid: String? = null, val upload_id: String? = null)
@Serializable data class ArtworkOverride(val source: ArtworkSource, val crop: ArtworkCrop = ArtworkCrop())
@Serializable data class ArtworkCommand(val command_id: String = java.util.UUID.randomUUID().toString(), val expected_revision: Long,
    val poster: ArtworkOverride? = null, val backdrop: ArtworkOverride? = null, val thumbnail: ArtworkOverride? = null) {
    fun variant(slot: ArtworkSlot) = when (slot) { ArtworkSlot.Poster -> poster; ArtworkSlot.Backdrop -> backdrop; ArtworkSlot.Thumbnail -> thumbnail }
    fun replacing(slot: ArtworkSlot, value: ArtworkOverride?) = when(slot) {
        ArtworkSlot.Poster -> copy(poster = value); ArtworkSlot.Backdrop -> copy(backdrop = value); ArtworkSlot.Thumbnail -> copy(thumbnail = value)
    }
}
@Serializable data class ArtworkUpload(val upload_id: String, val iid: String, val width: Int, val height: Int, val expires_at: String)
@Serializable data class ArtworkStage(val id: String, val path: String, val mime: String, val slot: ArtworkSlot, val uploaded: ArtworkUpload? = null)
@Serializable data class ArtworkDraft(val entity: ArtworkEntity, val title: String, val base: ArtworkPresentation, val command: ArtworkCommand,
    val stages: List<ArtworkStage> = emptyList(), val pending: Boolean = false, val conflict: Boolean = false)
/** Compare saved intent, not the UUID/revision or response-only source metadata. */
internal fun ArtworkDraft.hasChanges(): Boolean = ArtworkSlot.entries.any { slotChanged(it) }
private fun ArtworkDraft.slotChanged(slot: ArtworkSlot): Boolean = command.variant(slot) != base.variant(slot).override()
/** Unknown commands remain retryable even when their old journal has no semantic edit. */
internal fun ArtworkDraft.canSave(): Boolean = !conflict && stages.none { it.uploaded == null } && (pending || hasChanges())
internal fun ArtworkDraft.requiresDiscardConfirmation(): Boolean = conflict || stages.isNotEmpty() || hasChanges()
internal fun ArtworkDraft.slotCaption(slot: ArtworkSlot): String {
    val value = command.variant(slot)
    val label = when {
        value == null -> "Automatic"
        value.source.kind == "upload" || (!slotChanged(slot) && base.variant(slot)?.origin == "uploaded") -> "Uploaded image"
        else -> "Selected image"
    }
    return when {
        pending -> "$label · Save not confirmed"
        slotChanged(slot) -> "$label after Save"
        else -> label
    }
}
data class ArtworkState(val supported: Boolean = false, val presentations: Map<ArtworkEntity, ArtworkPresentation> = emptyMap(),
    val draft: ArtworkDraft? = null, val busy: Boolean = false, val message: String? = null,
    val search: ArtworkCandidateSearch = ArtworkCandidateSearch(), val sourceMetadataVersion: Int? = null)
/** A queued close uses this command's latest edits, never a replacement editor's draft. */
internal fun ArtworkState.currentDraftForClose(rendered: ArtworkDraft): ArtworkDraft? = draft?.takeIf {
    it.entity == rendered.entity && it.command.command_id == rendered.command.command_id
}
/** Read-only search state never enters the command/recovery journal. */
data class ArtworkChoice(val title: String, val key: ImageRequestKey, val mediaId: com.ferrex.android.core.search.SearchMediaId,
    val libraryId: String)
data class ArtworkCandidatePage(val choices: List<ArtworkChoice>, val more: Boolean = false)
data class ArtworkCandidateSearch(val serial: Long = 0, val commandId: String? = null, val slot: ArtworkSlot? = null,
    val query: String = "", val loading: Boolean = false, val choices: List<ArtworkChoice> = emptyList(),
    val more: Boolean = false, val error: String? = null)
internal object ArtworkSearchLimits {
    const val GROUPS = 20
    const val CHOICES = 80
    const val QUERY = 256
    const val DEBOUNCE_MS = 250L
}

object ArtworkSourceSerializer : kotlinx.serialization.KSerializer<ArtworkSource> {
    override val descriptor = kotlinx.serialization.descriptors.buildClassSerialDescriptor("ArtworkSource")
    override fun serialize(encoder: kotlinx.serialization.encoding.Encoder, value: ArtworkSource) {
        val fields = when(value.kind) {
            "existing" -> mapOf("kind" to kotlinx.serialization.json.JsonPrimitive("existing"), "iid" to kotlinx.serialization.json.JsonPrimitive(requireNotNull(value.iid)))
            "upload" -> mapOf("kind" to kotlinx.serialization.json.JsonPrimitive("upload"), "upload_id" to kotlinx.serialization.json.JsonPrimitive(requireNotNull(value.upload_id)))
            else -> error("Unsupported artwork source")
        }
        (encoder as kotlinx.serialization.json.JsonEncoder).encodeJsonElement(kotlinx.serialization.json.JsonObject(fields))
    }
    override fun deserialize(decoder: kotlinx.serialization.encoding.Decoder): ArtworkSource {
        val fields = (decoder as kotlinx.serialization.json.JsonDecoder).decodeJsonElement() as kotlinx.serialization.json.JsonObject
        fun field(name: String) = (fields[name] as? kotlinx.serialization.json.JsonPrimitive)?.content
        return ArtworkSource(requireNotNull(field("kind")), field("iid"), field("upload_id"))
    }
}
