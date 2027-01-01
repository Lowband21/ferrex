package com.ferrex.android.core.home

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.artwork.ArtworkImageSource
import com.ferrex.android.core.artwork.ArtworkVariant
import com.ferrex.android.core.artwork.ArtworkCrop
import com.ferrex.connectivity.HomeChannelArtwork
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.connectivity.HomeChannelList
import com.ferrex.connectivity.HomeHandle
import com.ferrex.connectivity.HomeRead
import com.ferrex.connectivity.ResponseException
import com.ferrex.connectivity.decodeHomeCapabilities
import com.ferrex.connectivity.HomeCatalogStatus as CoreCatalogStatus
import com.ferrex.connectivity.HomeChannelsConfig as CoreChannelsConfig
import com.ferrex.connectivity.HomeEnrollment as CoreEnrollment
import com.ferrex.connectivity.HomeItem as CoreItem
import com.ferrex.connectivity.HomeMediaKind as CoreMediaKind
import com.ferrex.connectivity.HomePlayHint as CorePlayHint
import com.ferrex.connectivity.HomeRow as CoreRow
import com.ferrex.connectivity.HomeRowSource as CoreRowSource
import com.ferrex.connectivity.HomeRowStatus as CoreRowStatus
import com.ferrex.connectivity.HomeRowType as CoreRowType
import com.ferrex.connectivity.HomeSuggestions as CoreSuggestions
import com.ferrex.connectivity.HomeWatchStatus as CoreWatchStatus

/*
 * Home through ferrex-client-core. This file is the only one that touches the generated bindings for Home: client-core
 * decodes the capabilities and chooses the read, then decodes and checks the answer against it, and what leaves here is
 * Android's own Home types. A read crosses once for the answer, once for its summary, once per window of whole rows
 * (at most 256 items each, so a full Home of 34 rows of 20 is three) and once per channel list, all on the
 * transport's response thread (OkHttp's dispatcher), where the Kotlin decode ran; the Home UI reads the Kotlin result
 * only.
 */

private fun HomeChannelArtwork.display(): ArtworkVariant {
    val source = category?.let { ArtworkImageSource("catalog", it.name.lowercase()) }
        ?: ArtworkImageSource("attached_blob")
    return ArtworkVariant(iid, if (category == null) "uploaded" else "selected",
        ArtworkCrop(x.toInt(), y.toInt(), width.toInt(), height.toInt()), source)
}

private const val NOT_UNDERSTOOD = "Home response was not understood"
private const val WINDOW = 256u

/** A `GET /api/v1/native-capabilities` answer, decoded by client-core, which chooses the Home read as Android did. */
internal fun decodeHomeCapabilitiesAnswer(status: Int, retryAfter: String?, body: ByteArray): ApiResult<HomeCapabilities> = try {
    val decoded = decodeHomeCapabilities(status.toUShort(), retryAfter, body)
    ApiResult.Success(HomeCapabilities(decoded.serverId, decoded.read?.let {
        HomeReadChoice(it.path, it.sourcesVersion.toInt(), it.channelResumeVersion?.toInt(), it.itemLimit.toInt())
    }))
} catch (_: ResponseException) { refused(status) }

/**
 * The answer to [read], decoded and checked against it by client-core (HomeHandle), its rows and channel lists read out
 * window by window. What needs the session (the server ID and the policy and corpus revisions) the caller checks.
 */
internal fun decodeHomeAnswer(read: HomeReadChoice, status: Int, retryAfter: String?, body: ByteArray): ApiResult<HomeResponse> = try {
    HomeHandle.decode(HomeRead(read.path, read.sources_version.toUInt(), read.channel_resume_version?.toUInt(), read.item_limit.toUInt()),
        status.toUShort(), retryAfter, body).use { handle -> ApiResult.Success(handle.home()) }
} catch (_: ResponseException) { refused(status) }
catch (_: IllegalArgumentException) { ApiResult.ParseError(NOT_UNDERSTOOD) }

/** A refusal the transport did not classify itself, or an unreadable success. */
private fun refused(status: Int): ApiResult<Nothing> =
    if (status in 200..299) ApiResult.ParseError(NOT_UNDERSTOOD) else ApiResult.HttpError(status, "HTTP $status")

private fun HomeHandle.home(): HomeResponse {
    val summary = summary()
    val collected = ArrayList<CoreRow>(summary.rowCount.toInt())
    var window = rows(0u, UInt.MAX_VALUE)
    while (true) {
        collected += window.rows
        if (!window.hasMore) break
        window = rows(window.offset + window.rows.size.toUInt(), UInt.MAX_VALUE)
    }
    fun ids(list: HomeChannelList): List<String> {
        val ids = ArrayList<String>()
        var part = channelIds(list, 0u, WINDOW)
        while (true) {
            ids += part.channelIds
            if (!part.hasMore) break
            part = channelIds(list, part.offset + part.channelIds.size.toUInt(), WINDOW)
        }
        return ids
    }
    val rowChannels = ids(HomeChannelList.ROW)
    val resumeChannels = ids(HomeChannelList.RESUME)
    val placements = mutableMapOf<String, HomeChannelPlacement>()
    while (placements.size < rowChannels.size + resumeChannels.size) {
        val page = channelPlacements(placements.size.toUInt(), WINDOW)
        for (slot in page) {
            placements[slot.channelId] = HomeChannelPlacement(slot.personal, slot.sessionId, slot.sessionRevision,
                slot.progress, slot.continueIndex?.toInt(), slot.title, slot.poster?.display(), slot.backdrop?.display(), slot.hasPosition)
        }
        if (page.size < WINDOW.toInt()) break
    }
    return HomeResponse(
        schema_version = summary.schemaVersion.toInt(),
        server_id = summary.serverId,
        authority = HomeAuthority(summary.policyRevision, summary.corpusRevision),
        catalog_status = when (summary.catalogStatus) {
            CoreCatalogStatus.READY -> HomeCatalogStatus.Ready
            CoreCatalogStatus.UNCONFIGURED -> HomeCatalogStatus.Unconfigured
        },
        catalog_revision = summary.catalogRevision,
        layout_revision = summary.layoutRevision,
        taste = HomeTaste(summary.tasteSupported, summary.tasteEnabled),
        rows = collected.map { it.row(rowChannels) },
        suggestions = when (val suggestions = summary.suggestions) {
            null -> null
            is CoreSuggestions.V1 -> HomeSuggestions(1, suggestions.enrollment.android(), suggestions.recommendedRowKeys)
            is CoreSuggestions.Unsupported -> HomeSuggestions(suggestions.version.toLong())
        },
        row_sources = summary.rowSources?.let {
            HomeRowSources(it.version.toLong(), it.maxRows.toInt(), it.maxAttachedCollections.toInt(), it.channelsSupported)
        },
        channels_config_v1 = when (summary.channelsConfig) {
            null -> null
            CoreChannelsConfig.NotConfigured -> HomeChannelsConfigState.NotConfigured
            is CoreChannelsConfig.Configured -> HomeChannelsConfigState.Configured(HomeChannelsConfigV1(1, ids(HomeChannelList.SAVED)))
            CoreChannelsConfig.Unsupported -> HomeChannelsConfigState.Unsupported
        },
        continue_channel_ids = resumeChannels,
        channelPlacements = placements,
    )
}

private fun CoreRow.row(channels: List<String>) = HomeRow(
    row_key = rowKey,
    kind = when (rowType) {
        CoreRowType.CONTINUE_WATCHING -> HomeRowKind.ContinueWatching
        CoreRowType.COLLECTION -> HomeRowKind.Collection
        CoreRowType.CHANNELS -> HomeRowKind.Channels
    },
    title = title,
    position = position.toInt(),
    pinned = pinned,
    hidden = hidden,
    state = when (status) {
        CoreRowStatus.READY -> HomeRowState.Ready
        CoreRowStatus.EMPTY -> HomeRowState.Empty
        CoreRowStatus.HIDDEN -> HomeRowState.Hidden
        CoreRowStatus.UNAVAILABLE -> HomeRowState.Unavailable
    },
    items = items.map { it.item() },
    catalog = catalog,
    can_copy = canCopy,
    reason = reason,
    collection_id = collectionId,
    definition_revision = definitionRevision,
    evaluated_at_ms = evaluatedAtMs,
    unavailable_reason = unavailableReason,
    source = when (val source = source) {
        null -> null
        CoreRowSource.Operational -> HomeSource.Operational
        // Home has at most one Channels row; its authorized channels are the row list.
        is CoreRowSource.Channels -> HomeSource.Channels(source.version.toInt(), channels)
        is CoreRowSource.Catalog -> HomeSource.Catalog(source.definitionRevision)
        is CoreRowSource.Collection -> HomeSource.Collection(source.collectionId, source.definitionRevision.also {
            require(it <= Long.MAX_VALUE.toULong())
        }.toLong(), source.evaluatedAtMs, source.ruleHash, source.windowLimit?.toInt(), source.membershipFingerprint)
        CoreRowSource.Unsupported -> HomeSource.Unsupported
    },
)

private fun CoreItem.item() = HomeItem(
    id = id,
    media_id = CollectionMediaId(when (mediaKind) {
        CoreMediaKind.MOVIE -> "movie"
        CoreMediaKind.SERIES -> "series"
        CoreMediaKind.SEASON -> "season"
        CoreMediaKind.EPISODE -> "episode"
    }, mediaId),
    media_type = mediaKind.android(),
    title = title,
    subtitle = subtitle,
    poster_iid = posterIid,
    backdrop_iid = backdropIid,
    release_date = releaseDate,
    release_year = releaseYear?.toInt(),
    runtime_minutes = runtimeMinutes?.toLong(),
    ratings = HomeRatings(audienceRating, criticRating),
    watch = watch?.let {
        HomeWatch(when (it.status) {
            CoreWatchStatus.UNWATCHED -> HomeWatchState.Unwatched
            CoreWatchStatus.IN_PROGRESS -> HomeWatchState.InProgress
            CoreWatchStatus.COMPLETED -> HomeWatchState.Completed
        }, it.progress, it.positionSeconds?.toDouble(), it.durationSeconds?.toDouble(), it.lastWatchedEpochSeconds)
    },
    playback = playback?.let {
        HomePlayback(it.targetMediaId, it.targetMediaKind.android(), when (it.hint) {
            CorePlayHint.PLAY -> HomePlaybackHint.Play
            CorePlayHint.RESUME -> HomePlaybackHint.Resume
            CorePlayHint.NEXT_EPISODE -> HomePlaybackHint.NextEpisode
        })
    },
    reason = reason,
)

private fun CoreMediaKind.android() = when (this) {
    CoreMediaKind.MOVIE -> HomeMediaType.Movie
    CoreMediaKind.SERIES -> HomeMediaType.Series
    CoreMediaKind.SEASON -> HomeMediaType.Season
    CoreMediaKind.EPISODE -> HomeMediaType.Episode
}

private fun CoreEnrollment.android() = when (this) {
    CoreEnrollment.PENDING -> HomeEnrollment.Pending
    CoreEnrollment.SKIPPED -> HomeEnrollment.Skipped
    CoreEnrollment.CONFIGURED -> HomeEnrollment.Configured
}
