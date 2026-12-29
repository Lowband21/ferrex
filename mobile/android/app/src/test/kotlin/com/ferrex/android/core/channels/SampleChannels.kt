package com.ferrex.android.core.channels

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.emptyFlow

/** A guide with one channel, part way through a programme. Nothing on it plays. */
internal class SampleChannels : AutoCloseable {
    private val binding = channelBinding()
    private val running = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private val controller = ChannelController(FakeChannelTransport(), MemoryChannelStore(), running, { it == binding }, RecordingChannelEffects())

    val scope = ServerCacheScope.from(binding.origin, binding.route.identity.accountId)
    val feature = ChannelFeatureAdapter(controller, object : ChannelSourceReader {
        override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> =
            error("no catalog read")
    }, object : ChannelRuntimeFeaturePort {
        override val changes = emptyFlow<Unit>()
        override fun readState() = ChannelRuntimeReadState(true)
        override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> = error("no playback")
        override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> = error("no playback")
        override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
    }, { _, _, _ -> null }, running)

    init {
        controller.bind(binding)
    }

    /** From the guide to its channel. */
    fun open() {
        controller.open(CH_CHANNEL)
    }

    /** From the guide to a channel that nothing has been chosen for yet. */
    fun begin() {
        check(feature.beginNew(checkNotNull(feature.currentFence()), checkNotNull(newPersonalDraft(channelCapabilities()))))
    }

    override fun close() = running.cancel()
}
