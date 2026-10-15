package com.ferrex.android.tv.ui.review

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.channels.*
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Existing debug-host opt-in, explicit authored read facts and inert owner callbacks only. */
@Composable
internal fun TvHomeChannelsReference(entries: List<TvPosterEntry>, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, scope: ServerCacheScope, channelPoster: ImageRequestKey?) {
    val focus = remember { TvFocusRestorer("home-channel-reference") }
    val list = androidx.compose.foundation.lazy.rememberLazyListState()
    fun item(title: String, code: String, poster: String?) = ChannelHomeItemPresentation(
        CollectionMediaId("episode", "40000000-0000-0000-0000-000000000001"), title, "Community", code, poster, null, null, null)
    val ready = ChannelHomeCardPresentation("following", HomeChannelKindV1.Personal, "Following", 1, "authored-session", 1,
        HomeChannelServerStateV1.Personal(PersonalSessionStatus.Paused), "following", 1, false,
        item("Anthropology 101", "S02 E01", channelPoster?.iid), item("Accounting for Lawyers", "S02 E02", null), "authored-preview", false)
    val missing = ready.copy(channelId = "reruns", title = "Favorite Reruns", current = item("Pilot", "S01 E01", null),
        nextPreview = item("Spanish 101", "S01 E02", null))
    val waiting = ready.copy(channelId = "waiting", title = "Waiting channel", acknowledgedState = HomeChannelServerStateV1.Personal(PersonalSessionStatus.Waiting),
        current = null, nextPreview = null, futureEmpty = true)
    val facts = ChannelHomePresentation(null, false, true, false, listOf(ready, missing, waiting), emptyList(), null, null)
    val binding = TvHomeChannelsRowBinding("authored-original-home", listOf("following", "reruns", "waiting"), facts, list,
        mapOf("following" to TvHomeChannelActions({}, TvHomeChannelPlayAction("Resume", true) {}),
            "reruns" to TvHomeChannelActions({}, TvHomeChannelPlayAction("Play", true) {}), "waiting" to TvHomeChannelActions({})),
        { true }, {})
    SelectedBackgroundHost(enabled = true) { ModernBrowseTypography {
        TvFullScreenSurface(paintBackground = false, allowCompactFocusOverflow = true) {
            Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                TvCompactText("Home", TvCompactTextRole.Heading)
                TvHomeChannelsRow("channels", "Channels", binding, images, loader, scope, focus, true)
                TvPosterRow("Strange arrivals", "", entries, images, loader, scope, focus, "reference-posters", false, {})
            }
        }
    } }
}
