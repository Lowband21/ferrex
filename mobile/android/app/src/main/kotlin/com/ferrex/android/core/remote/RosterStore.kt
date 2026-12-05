package com.ferrex.android.core.remote
import com.ferrex.remote.core.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** One whole roster revision, read from the connection's Rust store in bounded pages. */
internal data class RosterSnapshot(val bootId: Uuid, val revision: ULong, val devices: List<Device>)

internal class RosterStore {
    private val _roster=MutableStateFlow<RosterSnapshot?>(null)
    val roster=_roster.asStateFlow()
    fun replace(value: RosterSnapshot?) { _roster.value=value }
    fun eligible(device: Device,kind: Kind)=device.presence==Presence.ONLINE && device.state.acceptsRemoteStart && when(kind) { Kind.VIDEO -> device.caps.video; Kind.AUDIO -> device.caps.audio }
}

/** Current owner facts for the followed session, independent of the next Play target. */
internal fun RosterSnapshot.followedLeader(followed: SessionId?): Device? = devices
    .filter { it.state.session?.let { session -> session.id==followed && session.role==Role.LEADER }==true }
    .maxByOrNull { it.state.session!!.ownerRev }

internal fun List<Device>.sortedForChooser(you: DeviceKey?): List<Device> = sortedWith(
    compareBy<Device> { when {
        it.key==you -> 0
        it.presence==Presence.ONLINE && it.state.acceptsRemoteStart && it.caps.video -> 1
        it.presence==Presence.ONLINE -> 2
        it.presence==Presence.RECONNECTING -> 3
        else -> 4
    } }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.shownName })
