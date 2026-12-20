package com.ferrex.android.ui.home

import android.app.Application
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.Text
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.*
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.emptyFlow
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.annotation.*
import java.time.Duration

/** Actual LazyRow viewport delivery, retained read owner and channel controller on a cold visit. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneHomeChannelDeferredViewportTest {
    @Test fun unchangedLazyViewportReplaysToReplacementOwnerAfterAnOldDeliveryIsRetired() {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).create().start()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val binding = channelBinding()
        val transport = FakeChannelTransport()
        val controller = ChannelController(transport, MemoryChannelStore(), scope, { it == binding }, RecordingChannelEffects())
        controller.bind(binding)
        val feature = ChannelFeatureAdapter(controller, object : ChannelSourceReader {
            override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> = error("No authoring")
        }, object : ChannelRuntimeFeaturePort {
            override val changes = emptyFlow<Unit>()
            override fun readState() = ChannelRuntimeReadState(false)
            override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> = error("No playback")
            override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> = error("No playback")
            override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
        }, { _, _, _ -> null }, scope, { 100 })
        val readyHome = HomeState(HomeStatus.Ready, homeFixture().copy(schema_version = 2,
            server_id = binding.route.identity.serverId, authority = HomeAuthority(binding.policyRevision, binding.corpusRevision),
            row_sources = HomeRowSources(1, 34, 16, true),
            rows = listOf(HomeRow("channels", HomeRowKind.Channels, "Channels", 0, false, false,
                HomeRowState.Ready, emptyList(), false, source = HomeSource.Channels(1, listOf(CH_CHANNEL)))),
            continue_channel_ids = emptyList()))
        var home by mutableStateOf(HomeState(HomeStatus.Idle))
        var deferFirstDelivery = true
        var retiredDelivery: (() -> Unit)? = null
        var row: PhoneHomeChannelsRowBinding? = null
        // Drive frames independently of the activity's window clock. This
        // visit must really render before RESUMED, including across SDK resets.
        val frames = BroadcastFrameClock()
        val recomposer = Recomposer(scope.coroutineContext)
        var frameTime = 0L
        scope.launch(frames) { recomposer.runRecomposeAndApplyChanges() }
        activity.get().setContent(parent = recomposer) { FerrexTheme {
            row = rememberPhoneHomeChannelRows(home, { home }, feature, true, 0, { true }, { _, _ -> },
                { _, _, _, _ -> null }, {}, {})["channels"]
            val displayedRow = row
            // The real owner lives above a lazy subcomposition. Defer its first viewport
            // delivery across the parent visit change to make that scheduling gap deterministic.
            LazyColumn {
                item("continue_watching") { Text("Continue watching") }
                item("channels") { displayedRow?.let { displayed ->
                    PhoneHomeChannelsRow("channels", "Channels", displayed.copy(onVisibleChannels = { ids ->
                        if (deferFirstDelivery) {
                            deferFirstDelivery = false
                            retiredDelivery = { displayed.onVisibleChannels(ids) }
                        } else displayed.onVisibleChannels(ids)
                    }), emptyMap(), null)
                } }
            }
        } }
        activity.visible()
        fun frame() = repeat(8) {
            Snapshot.sendApplyNotifications()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(64))
            frames.sendFrame(++frameTime * 64_000_000L)
            val view = activity.get().window.decorView
            view.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY))
            view.layout(0, 0, 1080, 2400)
        }
        fun visibleText(): String {
            fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
                (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
            fun descendants(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::descendants)
            return views(activity.get().window.decorView).mapNotNull { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }.flatMap { descendants(it.rootSemanticsNode) }.flatMap {
                it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { text -> text.text }
            }.joinToString(" ")
        }
        try {
            frame()
            assertNull(row)
            home = readyHome; frame()
            assertNotNull("Cold Channels row", row)
            assertTrue(visibleText(), visibleText().contains("Loading channel"))
            assertNotNull("Actual LazyRow emitted its initial viewport", retiredDelivery)
            assertEquals(listOf(CH_CHANNEL), row!!.listState.layoutInfo.visibleItemsInfo.map { it.key })
            assertTrue(transport.homeRequests.isEmpty())
            activity.resume(); frame()
            retiredDelivery!!.invoke(); frame()
            assertTrue("Replacement owner must receive the unchanged visible viewport", transport.homeRequests.isNotEmpty())
            assertEquals(listOf(CH_CHANNEL), transport.homeRequests.single().second.channel_ids)
            assertEquals(CH_CHANNEL, row!!.presentation!!.cards.single().channelId)
            assertFalse(visibleText().contains("Loading channel"))
            val index = row!!.listState.firstVisibleItemIndex
            val offset = row!!.listState.firstVisibleItemScrollOffset
            activity.pause(); frame()
            home = home.copy(home = home.home!!.copy(layout_revision = 2, catalog_revision = "second")); frame()
            val reads = transport.homeRequests.size
            activity.resume(); frame()
            assertEquals(reads + 1, transport.homeRequests.size)
            assertEquals(CH_CHANNEL, row!!.presentation!!.cards.single().channelId)
            assertFalse(visibleText().contains("Loading channel"))
            assertEquals(index, row!!.listState.firstVisibleItemIndex)
            assertEquals(offset, row!!.listState.firstVisibleItemScrollOffset)
            assertTrue(transport.mutations.isEmpty())
        } finally {
            activity.pause().stop().destroy()
            recomposer.cancel()
            scope.cancel()
        }
    }
}
