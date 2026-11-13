package com.ferrex.android.ui.home

import android.app.Application
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.watch.*
import com.ferrex.android.ui.theme.FerrexTheme
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.*
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneHomeContinueChannelsRenderTest {
    @Test fun channelAndDirectPlaybackOfItsCurrentEpisodeCoexistWithIndependentPlayActions() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val route = MediaRouteArgs(BrowseMediaType.Episode, CH_MEDIA, CH_CHANNEL, BrowseSourceSurface.HomeContinueWatching)
        val media = LibraryMediaCard(CH_MEDIA, "Leap to Faith", "Derek", "", route, null, null, null)
        val item = HomeFeatureCard(media, route, ContinueWatchingCard(CH_MEDIA, media.title, media.subtitle, "70% watched", .7f,
            ContinueWatchingProgressState.InProgress, null, route), playRoute = route)
        val row = HomeFeatureRow("continue_watching", "Continue Watching", "", HomeRowKind.ContinueWatching, HomeRowState.Ready, listOf(item))
        val facts = channelHomePresentation(ChannelHomeReadState(ChannelHomeReadKey(channelBinding(), 1, listOf(CH_CHANNEL)),
            supported = true, fresh = true, summaries = homeSummaryFixture(listOf(CH_CHANNEL))), { _, _, _ -> null })
        var channelPlay = 0; var ordinaryPlay = 0
        activity.get().setContent { FerrexTheme {
            HomeContinueSection(row, emptyMap(), null, ServerCacheScope.from("https://fixture.test", CH_CHANNEL), {}, {},
                onPlay = { ordinaryPlay++ }, channels = PhoneHomeChannelsRowBinding(listOf(CH_CHANNEL, CH_CHANNEL), facts,
                    rememberLazyListState(), mapOf(CH_CHANNEL to PhoneHomeChannelActions({}, PhoneHomeChannelPlayAction("Resume", true) { channelPlay++ })), {}))
        } }
        activity.visible()
        try {
            repeat(8) {
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(64))
                val view = activity.get().window.decorView
                view.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY))
                view.layout(0, 0, 1080, 2400)
            }
            fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
                (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
            fun descendants(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::descendants)
            val nodes = views(activity.get().window.decorView).mapNotNull { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.let { it.invoke(view) as? SemanticsOwner }
            }.flatMap { descendants(it.rootSemanticsNode) }
            val channelTag = "home-continue.channel.$CH_CHANNEL"
            val ordinaryTag = "home-continue.continue_watching.${media.stableKey}"
            assertEquals(1, nodes.count { it.config.getOrNull(SemanticsProperties.TestTag) == channelTag })
            assertEquals(1, nodes.count { it.config.getOrNull(SemanticsProperties.TestTag) == ordinaryTag })
            nodes.single { it.config.getOrNull(SemanticsProperties.TestTag) == "$channelTag.play" }
                .config[SemanticsActions.OnClick].action!!.invoke()
            nodes.single { it.config.getOrNull(SemanticsProperties.TestTag) == "$ordinaryTag.play" }
                .config[SemanticsActions.OnClick].action!!.invoke()
            assertEquals(1, channelPlay); assertEquals(1, ordinaryPlay)
        } finally { activity.pause().stop().destroy() }
    }
}
