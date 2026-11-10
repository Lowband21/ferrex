package com.ferrex.android.core.playback

import com.ferrex.presentation.core.LaunchGate
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.ffi.launchGate

/**
 * Launch gate shared by the phone and TV shells before handing a route to
 * [PlaybackController]; the rule and its copy live in Rust (`play_intent::launch_gate`).
 * The decision carries the original [PlaybackRouteContract] unchanged so the
 * controller receives the media-file target selected by detail route construction
 * rather than a logical movie/episode id.
 */
object PlaybackLaunchPolicy {
    /** Rust-owned copy (D5) shown when the playback transport is not configured. */
    val MISSING_SUBSTRATE_MESSAGE: String
        get() = (launchGate(Readiness(networkActions = true, networkMessage = null, substrate = false)) as LaunchGate.Blocked).copy.en

    fun phone(
        route: PlaybackRouteContract,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        ticketTransportReady: Boolean,
        streamUrlFactoryReady: Boolean,
        streamingHttpClientReady: Boolean,
    ): PlaybackLaunchDecision = decide(
        route = route,
        networkActionsEnabled = networkActionsEnabled,
        networkActionMessage = networkActionMessage,
        ticketTransportReady = ticketTransportReady,
        streamUrlFactoryReady = streamUrlFactoryReady,
        streamingHttpClientReady = streamingHttpClientReady,
    )

    fun tv(
        route: PlaybackRouteContract,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        ticketTransportReady: Boolean,
        streamUrlFactoryReady: Boolean,
        streamingHttpClientReady: Boolean,
    ): PlaybackLaunchDecision = decide(
        route = route,
        networkActionsEnabled = networkActionsEnabled,
        networkActionMessage = networkActionMessage,
        ticketTransportReady = ticketTransportReady,
        streamUrlFactoryReady = streamUrlFactoryReady,
        streamingHttpClientReady = streamingHttpClientReady,
    )

    /** The launch gate's inputs, from the host facts phone and TV share (D8). */
    fun readiness(
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        ticketTransportReady: Boolean,
        streamUrlFactoryReady: Boolean,
        streamingHttpClientReady: Boolean,
    ): Readiness = Readiness(
        networkActions = networkActionsEnabled,
        networkMessage = networkActionMessage,
        substrate = ticketTransportReady && streamUrlFactoryReady && streamingHttpClientReady,
    )

    private fun decide(
        route: PlaybackRouteContract,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        ticketTransportReady: Boolean,
        streamUrlFactoryReady: Boolean,
        streamingHttpClientReady: Boolean,
    ): PlaybackLaunchDecision {
        val readiness = readiness(
            networkActionsEnabled, networkActionMessage, ticketTransportReady, streamUrlFactoryReady, streamingHttpClientReady,
        )
        return when (val gate = launchGate(readiness)) {
            is LaunchGate.Open -> PlaybackLaunchDecision.Launch(route)
            is LaunchGate.Blocked -> PlaybackLaunchDecision.Blocked(gate.copy.en)
        }
    }
}

sealed interface PlaybackLaunchDecision {
    data class Launch(val route: PlaybackRouteContract) : PlaybackLaunchDecision
    data class Blocked(val message: String?) : PlaybackLaunchDecision
}
