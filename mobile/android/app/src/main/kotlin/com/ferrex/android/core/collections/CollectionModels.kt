package com.ferrex.android.core.collections

import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.MediaRouteArgs
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.*
import java.util.UUID

/** Repository identity, never an artwork ID or a card occurrence. Rust MediaID is externally tagged. */
@Serializable(with = CollectionMediaIdSerializer::class)
data class CollectionMediaId(val kind: String, val id: String) {
    init {
        require(kind in setOf("movie", "series", "season", "episode"))
        require(UUID.fromString(id).toString() == id)
    }
    val itemKey: String get() = "$kind:$id"
    companion object {
        fun saveTarget(route: MediaRouteArgs): CollectionMediaId? = when (route.mediaType) {
            BrowseMediaType.Movie -> runCatching { CollectionMediaId("movie", route.mediaId) }.getOrNull()
            BrowseMediaType.Series -> runCatching { CollectionMediaId("series", route.mediaId) }.getOrNull()
            else -> null
        }
    }
}
object CollectionMediaIdSerializer : KSerializer<CollectionMediaId> {
    override val descriptor = buildClassSerialDescriptor("CollectionMediaId")
    override fun serialize(encoder: Encoder, value: CollectionMediaId) {
        (encoder as JsonEncoder).encodeJsonElement(buildJsonObject {
            put(value.kind.replaceFirstChar { it.uppercase() }, value.id)
        })
    }
    override fun deserialize(decoder: Decoder): CollectionMediaId {
        val obj = (decoder as JsonDecoder).decodeJsonElement().jsonObject
        if (obj.size != 1) throw SerializationException("Invalid media identity")
        val (kind, id) = obj.entries.single()
        return try { CollectionMediaId(kind.lowercase(), id.jsonPrimitive.content) }
        catch (e: IllegalArgumentException) { throw SerializationException("Invalid media identity", e) }
    }
}

data class CollectionAuthority(
    val serverUrl: String,
    val userId: String,
    val sessionKey: String,
    val contentAccessKey: String? = null,
    val contentAccessEpoch: Long = 0,
) {
    companion object {
        /** Production Save authority needs a current grant as well as a login. */
        fun fromVerifiedSession(serverUrl: String, userId: String, sessionKey: String): CollectionAuthority? {
            val scope = ServerCacheScope.from(serverUrl, userId)
            if (!ContentAccessAuthority.isCurrent(scope)) return null
            return CollectionAuthority(scope.canonicalServerUrl, userId, sessionKey,
                scope.authorizationKey, scope.authorizationEpoch)
        }
    }
}
/** Ephemeral bearer is captured for this exact auth session and is never persisted in UI/evidence. */
class CollectionCredentials(val authority: CollectionAuthority, val accessToken: String)
@Serializable data class CollectionIdentity(val id: String)
@Serializable data class CollectionVersion(val revision: Long)
@Serializable data class CollectionOwner(@SerialName("owner_type") val type: String, @SerialName("user_id") val userId: String? = null)
@Serializable data class CollectionSummary(
    val identity: CollectionIdentity, val title: String, val kind: String,
    val owner: CollectionOwner, val version: CollectionVersion,
    val artwork: CollectionArtwork? = null,
)
@Serializable data class CollectionAvailability(val status: String = "available")
@Serializable data class CollectionMember(
    @SerialName("item_key") val itemKey: String,
    @SerialName("media_id") val mediaId: CollectionMediaId,
    val title: String, val subtitle: String? = null,
    val position: Int, val availability: CollectionAvailability = CollectionAvailability(),
)
@Serializable data class CollectionPage(@SerialName("next_cursor") val nextCursor: String? = null, val total: Int, val limit: Int)
@Serializable data class CollectionsPage(val collections: List<CollectionSummary>, val page: CollectionPage)
@Serializable data class CollectionItemsPage(
    @SerialName("collection_id") val collectionId: String,
    val items: List<CollectionMember>, val page: CollectionPage, val version: CollectionVersion,
)
data class CollectionSnapshot(val collectionId: String, val members: List<CollectionMember>, val revision: Long)
@Serializable data class CollectionAddItem(@SerialName("media_id") val mediaId: CollectionMediaId)
@Serializable data class CollectionAddRequest(
    val items: List<CollectionAddItem>,
    @SerialName("duplicate_policy") val duplicatePolicy: String = "deduplicate_media",
    @SerialName("expected_revision") val expectedRevision: Long,
)
@Serializable data class CollectionAddResult(@SerialName("item_key") val itemKey: String, val status: String)
@Serializable data class CollectionAddResponse(
    @SerialName("collection_id") val collectionId: String,
    val results: List<CollectionAddResult>, val version: CollectionVersion,
)
@Serializable data class CollectionRemoveRequest(
    @SerialName("item_keys") val itemKeys: List<String>,
    @SerialName("expected_revision") val expectedRevision: Long,
)
@Serializable data class CollectionRemoveResponse(
    @SerialName("collection_id") val collectionId: String,
    @SerialName("removed_item_keys") val removedItemKeys: List<String>,
    @SerialName("missing_item_keys") val missingItemKeys: List<String>,
    val version: CollectionVersion,
)

/** Captured navigation ownership is separate from the write/receipt identity. */
data class CollectionCaller(val route: MediaRouteArgs?, val surfaceKey: String)
data class CollectionSaveTarget(val mediaId: CollectionMediaId, val title: String, val caller: CollectionCaller)

@Serializable data class CollectionArtwork(val poster_iid: String? = null, val backdrop_iid: String? = null, val thumbnail_iid: String? = null, val presentation: com.ferrex.android.core.artwork.ArtworkPresentation? = null)

fun CollectionArtwork.presentationOrLegacy(): com.ferrex.android.core.artwork.ArtworkPresentation = presentation ?: com.ferrex.android.core.artwork.ArtworkPresentation(0,
    poster_iid?.let { com.ferrex.android.core.artwork.ArtworkVariant(it, "selected") },
    backdrop_iid?.let { com.ferrex.android.core.artwork.ArtworkVariant(it, "selected") },
    thumbnail_iid?.let { com.ferrex.android.core.artwork.ArtworkVariant(it, "selected") })
