package com.ferrex.android.ui.home

import androidx.compose.runtime.Composable
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.HomeState
import com.ferrex.android.core.image.ImageRequestKey

internal data class PhoneHomeChannelPlayerRequest(val fence: ChannelFeatureFence, val current: () -> Boolean)

@Composable
internal fun rememberPhoneHomeChannelRows(rendered: HomeState, currentHome: () -> HomeState?,
    feature: ChannelFeatureAdapter?, visible: Boolean, refresh: Long, authorityCurrent: () -> Boolean,
    onOpen: (ChannelFeatureFence, String) -> Unit,
    play: (ChannelHomeReadKey, ChannelHomeCardPresentation, () -> Boolean, () -> Boolean) -> PhoneHomeChannelPlayAction?,
    onChoose: () -> Unit, onImageDemand: (Set<ImageRequestKey>) -> Unit, onReloadHome: () -> Unit = {}): Map<String, PhoneHomeChannelsRowBinding> {
    val read = rememberHomeChannelRowRead(rendered, currentHome, feature, visible, refresh, authorityCurrent, onImageDemand, onReloadHome)
        ?: return emptyMap()
    val cards = read.presentation?.cards.orEmpty().associateBy { it.channelId }
    val actions = read.channelIds.associateWith { id ->
        val card = cards[id]?.takeIf(read.cardCurrent)
        fun cardCurrent() = card != null && read.cardCurrent(card)
        PhoneHomeChannelActions(onOpen = card?.let { { if (cardCurrent()) feature?.snapshot()?.fence?.let { onOpen(it, id) } } },
            play = card?.let { play(requireNotNull(read.presentation?.key), it, ::cardCurrent, read.current) })
    }
    return mapOf(read.row.row_key to PhoneHomeChannelsRowBinding(read.channelIds, read.presentation, read.listState, actions,
        read.onVisibleChannels, onChooseChannels = { if (read.current()) onChoose() }, onRetry = read.onRetry))
}
