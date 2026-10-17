package com.ferrex.android.tv.ui.channels

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.lifecycle.ViewModel
import com.ferrex.android.core.browse.CollectionLayoutRetention
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer

internal data class TvCollectionLayoutState(val focus: TvFocusRestorer, val grid: LazyGridState)

internal class TvCollectionViews(authority: CollectionAuthority?) {
    val layouts = CollectionLayoutRetention<TvCollectionLayoutState>(authority)
    val directoryFocus = TvFocusRestorer("collection-directory")
}

internal class TvChannelViews {
    val directory = LazyListState()
    private val scenes = linkedMapOf<String, TvFocusRestorer>()
    private val forecasts = linkedMapOf<String, LazyListState>()
    private val current = linkedMapOf<String, ScrollState>()
    fun focus(scene: String) = scenes.bounded(scene, 32) { TvFocusRestorer("channels:$scene") }
    fun forecast(id: String) = forecasts.bounded(id, 16) { LazyListState() }
    fun current(id: String) = current.bounded(id, 16) { ScrollState(0) }
}

private fun <V> LinkedHashMap<String, V>.bounded(key: String, limit: Int, create: () -> V): V {
    val value = remove(key) ?: create()
    put(key, value)
    while (size > limit) remove(keys.first())
    return value
}

/** View state only. Controllers, requests, route history and playback retain their existing owners. */
internal class TvCurationViewModel : ViewModel() {
    private var collectionAuthority: CollectionAuthority? = null
    private var collectionViews = TvCollectionViews(null)
    private var channelBinding: ChannelBinding? = null
    private var channelViews = TvChannelViews()
    fun collections(authority: CollectionAuthority?): TvCollectionViews {
        if (collectionAuthority != authority) {
            collectionAuthority = authority
            collectionViews = TvCollectionViews(authority)
        }
        return collectionViews
    }
    fun channels(binding: ChannelBinding?): TvChannelViews {
        if (channelBinding != binding) {
            channelBinding = binding
            channelViews = TvChannelViews()
        }
        return channelViews
    }
}
