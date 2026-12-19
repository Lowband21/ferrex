package com.ferrex.android.ui.home

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.*
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Real Compose read lifetime and ChannelController summary owner; no synthetic media launch. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneHomeContinueChannelsOwnerTest {
    @Test fun configuredViewportObservedWhileReadIsRejectedLoadsWhenAuthorityReturnsWithoutScrolling() = runTest {
        val rig = Rig(this)
        rig.configuredOnly()
        Runtime(this, rig).use { ui ->
            ui.drain()
            assertTrue(rig.transport.homeRequests.isEmpty())
            rig.authority = false; ui.drain()
            ui.rows.getValue("channels").onVisibleChannels(listOf(CH_CHANNEL)); ui.drain()
            assertTrue(rig.transport.homeRequests.isEmpty())
            assertNull(ui.rows.getValue("channels").presentation)
            rig.authority = true; ui.drain()
            // The viewport has emitted only once, while the read was forbidden.
            assertEquals(listOf(listOf(CH_CHANNEL)), rig.transport.homeRequests.map { it.second.channel_ids })
            assertEquals(CH_CHANNEL, ui.rows.getValue("channels").presentation!!.cards.single().channelId)
            assertTrue(rig.transport.mutations.isEmpty())
        }
    }

    @Test fun initialForegroundAndSourceRevisionReuseTheSameConfiguredViewportWithoutAnotherEmission() = runTest {
        val rig = Rig(this)
        rig.configuredOnly()
        rig.owner.registry.currentState = Lifecycle.State.STARTED
        Runtime(this, rig).use { ui ->
            ui.drain()
            ui.rows.getValue("channels").onVisibleChannels(listOf(CH_CHANNEL)); ui.drain()
            assertTrue(rig.transport.homeRequests.isEmpty())
            rig.owner.registry.currentState = Lifecycle.State.RESUMED; ui.drain()
            assertEquals(listOf(listOf(CH_CHANNEL)), rig.transport.homeRequests.map { it.second.channel_ids })
            val first = ui.rows.getValue("channels").presentation!!.key
            rig.home = rig.home.copy(home = rig.home.home!!.copy(layout_revision = 2, catalog_revision = "updated-catalog")); ui.drain()
            assertEquals(listOf(listOf(CH_CHANNEL), listOf(CH_CHANNEL)), rig.transport.homeRequests.map { it.second.channel_ids })
            assertNotEquals(first, ui.rows.getValue("channels").presentation!!.key)
            assertEquals(CH_CHANNEL, ui.rows.getValue("channels").presentation!!.cards.single().channelId)
            assertTrue(rig.transport.mutations.isEmpty())
        }
    }

    @Test fun channelResumeNeedsNoConfiguredShelfAndRetainedActionsLoseAuthorityWithTheVisit() = runTest {
        val rig = Rig(this)
        Runtime(this, rig).use { ui ->
            ui.drain()
            val row = ui.rows.getValue("continue_watching")
            assertEquals(setOf("continue_watching"), ui.rows.keys)
            assertEquals(listOf(CH_CHANNEL), row.channelIds)
            assertEquals(listOf(CH_CHANNEL), rig.transport.homeRequests.last().second.channel_ids)
            assertTrue(rig.transport.mutations.isEmpty()) // Summary facts never issue Resume.
            val play = row.actions.getValue(CH_CHANNEL).play!!
            assertTrue(play.enabled); play.onPlay()
            assertEquals(CH_CHANNEL, rig.played.single().second.channelId)
            assertEquals(CH_MEDIA, rig.played.single().second.current!!.mediaId.id)
            assertEquals(row.presentation!!.key, rig.played.single().first)
            rig.authority = false; ui.drain()
            assertNull(ui.rows.getValue("continue_watching").presentation)
            play.onPlay(); assertEquals(1, rig.played.size)
            rig.authority = true; ui.drain()
            val beforeLeave = ui.rows.getValue("continue_watching").actions.getValue(CH_CHANNEL).play!!
            rig.visible = false; ui.drain()
            assertTrue(ui.rows.isEmpty()); beforeLeave.onPlay(); assertEquals(1, rig.played.size)
        }
    }

    @Test fun resumeAndConfiguredViewportUseOneBoundedReadWithoutTruncatingConfiguredSelection() = runTest {
        val rig = Rig(this)
        val configured = (0 until 25).map { java.util.UUID.nameUUIDFromBytes("configured-$it".toByteArray()).toString() }
        rig.home = rig.home.copy(home = rig.home.home!!.copy(rows = rig.home.home!!.rows + HomeRow(
            "channels", HomeRowKind.Channels, "Channels", 1, false, false, HomeRowState.Ready, emptyList(), false,
            source = HomeSource.Channels(1, configured))))
        Runtime(this, rig).use { ui ->
            ui.drain()
            assertEquals(configured, ui.rows.getValue("channels").channelIds)
            val retired = ui.rows.getValue("channels")
            retired.onVisibleChannels(configured.take(3)); ui.drain()
            assertEquals(configured.take(3), rig.transport.homeRequests.last().second.channel_ids)
            val resume = ui.rows.getValue("continue_watching")
            assertEquals(CH_CHANNEL, resume.presentation!!.cards.single().channelId)
            assertTrue(resume.actions.getValue(CH_CHANNEL).play!!.enabled)
            assertTrue(rig.transport.homeRequests.all { it.second.channel_ids.size <= 20 })
            val count = rig.transport.homeRequests.size
            retired.onVisibleChannels(listOf("not-a-member")); ui.drain()
            assertEquals(count, rig.transport.homeRequests.size)
            val currentRow = ui.rows.getValue("channels")
            rig.home = rig.home.copy(home = rig.home.home!!.copy(layout_revision = 2)); ui.drain()
            val afterRevision = rig.transport.homeRequests.size
            assertEquals(count + 1, afterRevision)
            assertEquals(listOf(CH_CHANNEL) + configured.take(3), rig.transport.homeRequests.last().second.channel_ids)
            currentRow.onVisibleChannels(configured.takeLast(3)); ui.drain()
            assertEquals(afterRevision, rig.transport.homeRequests.size)
            assertEquals(configured, ui.rows.getValue("channels").channelIds)
        }
    }

    @Test fun pauseAndReplacementSummaryKeyFencePreviouslyRenderedResume() = runTest {
        val rig = Rig(this)
        Runtime(this, rig).use { ui ->
            ui.drain()
            val action = ui.rows.getValue("continue_watching").actions.getValue(CH_CHANNEL).play!!
            rig.owner.registry.currentState = Lifecycle.State.STARTED; ui.drain()
            action.onPlay(); assertTrue(rig.played.isEmpty())
            rig.owner.registry.currentState = Lifecycle.State.RESUMED; ui.drain()
            val fresh = ui.rows.getValue("continue_watching")
            val beforeRefresh = fresh.actions.getValue(CH_CHANNEL).play!!
            val reply = CompletableDeferred<Unit>()
            rig.transport.homeAnswer = { _, request -> reply.await(); ChannelResult.Success(homeSummaryFixture(request.channel_ids)) }
            fresh.onRetry!!.invoke(); ui.drain()
            beforeRefresh.onPlay(); assertTrue(rig.played.isEmpty())
            reply.complete(Unit); ui.drain()
            assertNotEquals(fresh.presentation!!.key, ui.rows.getValue("continue_watching").presentation!!.key)
            assertTrue(ui.rows.getValue("continue_watching").actions.getValue(CH_CHANNEL).play!!.enabled)
        }
    }

    private class Owner : LifecycleOwner {
        val registry = LifecycleRegistry.createUnsafe(this)
        override val lifecycle: Lifecycle get() = registry
        init { registry.currentState = Lifecycle.State.RESUMED }
    }
    private class Rig(scope: TestScope) {
        val owner = Owner()
        var authority by mutableStateOf(true)
        var visible by mutableStateOf(true)
        val binding = channelBinding()
        var home by mutableStateOf(HomeState(HomeStatus.Ready, homeFixture().copy(schema_version = 2,
            server_id = binding.route.identity.serverId, authority = HomeAuthority(binding.policyRevision, binding.corpusRevision),
            row_sources = HomeRowSources(1, 34, 16, true),
            channels_config_v1 = HomeChannelsConfigState.NotConfigured,
            continue_channel_ids = listOf(CH_CHANNEL, CH_CHANNEL))))
        val transport = FakeChannelTransport()
        val controller = ChannelController(transport, MemoryChannelStore(), scope.backgroundScope, { authority && it == binding }, RecordingChannelEffects())
        val feature = ChannelFeatureAdapter(controller, object : ChannelSourceReader {
            override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> = error("No source authoring")
        }, object : ChannelRuntimeFeaturePort {
            override val changes = emptyFlow<Unit>()
            override fun readState() = ChannelRuntimeReadState(false)
            override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> = error("No next")
            override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> = error("No switch")
            override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
        }, { _, _, _ -> null }, scope.backgroundScope, { 100 })
        val played = mutableListOf<Pair<ChannelHomeReadKey, ChannelHomeCardPresentation>>()
        fun configuredOnly() {
            home = home.copy(home = home.home!!.copy(continue_channel_ids = emptyList(), rows = listOf(HomeRow(
                "channels", HomeRowKind.Channels, "Channels", 0, false, false, HomeRowState.Ready, emptyList(), false,
                source = HomeSource.Channels(1, listOf(CH_CHANNEL))))))
        }
        init { controller.bind(binding) }
    }
    private class Runtime(private val scope: TestScope, rig: Rig) : AutoCloseable {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext)
        private val composition = Composition(NoNodes(), recomposer)
        private var frame = 0L
        var rows = emptyMap<String, PhoneHomeChannelsRowBinding>()
        init {
            scope.backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent {
                CompositionLocalProvider(LocalLifecycleOwner provides rig.owner) {
                    rows = rememberPhoneHomeChannelRows(rig.home, { rig.home }, rig.feature, rig.visible, 0,
                        { rig.authority }, { _, _ -> }, { key, card, current, viewCurrent ->
                            PhoneHomeChannelPlayAction("Resume channel", current()) {
                                if (current() && viewCurrent()) rig.played += key to card
                            }
                        }, {}, {})
                }
            }
        }
        fun drain() = repeat(8) {
            scope.runCurrent(); Snapshot.sendApplyNotifications(); scope.runCurrent()
            clock.sendFrame(++frame * 16_666_667L); scope.runCurrent()
        }
        override fun close() { composition.dispose(); recomposer.close(); scope.runCurrent() }
    }
    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
