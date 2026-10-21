package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Frozen session projection d97c3a9a; all clock and timeline values are integer microseconds. */
@Serializable data class PlaybackClockSample(@SerialName("clock_id") val clockId: WireUuid,
    @SerialName("received_at_us") val receivedAtUs: Long, @SerialName("sent_at_us") val sentAtUs: Long)

@Serializable data class PlaybackTimeline(val revision: Long, @SerialName("clock_id") val clockId: WireUuid,
    @SerialName("anchor_time_us") val anchorTimeUs: Long, @SerialName("position_us") val positionUs: Long,
    @SerialName("rate_ppm") val ratePpm: Int, @SerialName("uncertainty_us") val uncertaintyUs: Long?) {
    fun validate() {
        require(revision > 0 && anchorTimeUs >= 0 && positionUs >= 0 && ratePpm in 0..4_000_000 &&
            (uncertaintyUs == null || uncertaintyUs >= 0))
    }
    /** Pure checked math only; this projection never schedules a player or implies calibrated output. */
    fun positionAt(clockId: WireUuid, timeUs: Long): Long? = runCatching {
        validate(); require(this.clockId == clockId && timeUs >= anchorTimeUs)
        val elapsed = Math.subtractExact(timeUs, anchorTimeUs)
        val whole = Math.multiplyExact(elapsed / 1_000_000, ratePpm.toLong())
        val fraction = (elapsed % 1_000_000) * ratePpm / 1_000_000
        Math.addExact(positionUs, Math.addExact(whole, fraction))
    }.getOrNull()
}

@Serializable data class PlaybackOutputBinding(@SerialName("client_device_id") val clientDeviceId: WireUuid,
    val incarnation: WireUuid, @SerialName("executor_instance_id") val executorInstanceId: WireUuid?,
    val fence: ReceiverFence, @SerialName("ownership_revision") val ownershipRevision: Long?)

@Serializable data class SessionPlaybackProjection(val version: Int, val session: PlaybackSession?,
    val output: PlaybackOutputBinding, val observation: ReceiverSnapshot, val timeline: PlaybackTimeline?,
    val blocker: PlaybackBlocker?, @SerialName("server_clock") val serverClock: PlaybackClockSample) {
    fun validate() {
        require(version == 1); observation.validate()
        require(output.incarnation == observation.fence.incarnation && output.fence == observation.fence &&
            (output.ownershipRevision == null || output.ownershipRevision > 0))
        require(serverClock.receivedAtUs >= 0 && serverClock.sentAtUs >= serverClock.receivedAtUs)
        session?.let {
            it.validate()
            require(it.ownerIncarnation == output.incarnation && it.ownerClientDeviceId == output.clientDeviceId &&
                it.ownershipRevision == output.ownershipRevision)
        }
        timeline?.let {
            it.validate(); require(it.clockId == serverClock.clockId && it.anchorTimeUs <= serverClock.sentAtUs)
        }
    }
    fun authority() = ReceiverPlaybackAuthority(output.incarnation, observation.fence.controlEpoch, session?.fence(), session?.context)
}
