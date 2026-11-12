package com.ferrex.android.core.remote
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
internal class RosterStore {
    private val _roster=MutableStateFlow<RosterPayload?>(null)
    val roster=_roster.asStateFlow()
    fun replace(value: RosterPayload?) { _roster.value=value }
    fun eligible(device: Device,kind: Kind)=device.presence==Presence.Online && device.state.accepts_remote_start && when(kind) { Kind.Video -> device.caps.video; Kind.Audio -> device.caps.audio }
}

/** Current owner facts for the followed session, independent of the next Play target. */
internal fun RosterPayload.followedLeader(followed: Id?): Device? = devices
    .filter { it.state.session?.let { session -> session.id==followed && session.role==Role.Leader }==true }
    .maxByOrNull { it.state.session!!.owner_rev.value }

internal fun List<Device>.sortedForChooser(you: DeviceKey?): List<Device> = sortedWith(
    compareBy<Device> { when {
        it.key==you -> 0
        it.presence==Presence.Online && it.state.accepts_remote_start && it.caps.video -> 1
        it.presence==Presence.Online -> 2
        it.presence==Presence.Reconnecting -> 3
        else -> 4
    } }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.displayName })
