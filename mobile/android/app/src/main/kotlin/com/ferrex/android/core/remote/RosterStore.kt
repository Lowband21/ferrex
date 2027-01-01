package com.ferrex.android.core.remote
import com.ferrex.remote.core.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

/** One whole roster revision, read from the connection's Rust store in bounded pages. */
internal data class RosterSnapshot(val bootId: Uuid, val revision: ULong, val devices: List<Device>) {
    // Every update is an immutable snapshot. Share a single native projection
    // between the runtime, Now Playing and its device sheet for this revision.
    @Volatile private var projection: Pair<DeviceKey, List<PlaybackChoice>>? = null
    fun playbacks(you: DeviceKey): List<PlaybackChoice> {
        projection?.takeIf { it.first == you }?.let { return it.second }
        return playbackSources(you, devices).also { projection = you to it }
    }
}

internal class RosterStore {
    private val _roster=MutableStateFlow<RosterSnapshot?>(null)
    val roster=_roster.asStateFlow()
    fun replace(value: RosterSnapshot?) { _roster.value=value }
}

internal fun Device.eligibleFor(kind: Kind) = presence == Presence.ONLINE && state.acceptsRemoteStart && routing?.group == null && state.session?.controlOnly != true &&
    when (kind) { Kind.VIDEO -> caps.video; Kind.AUDIO -> caps.audio }

/** Current owner facts for the followed session, independent of the next Play target. */
internal fun RosterSnapshot.followedLeader(followed: SessionId?): Device? = devices
    .filter { it.state.session?.let { session -> session.id==followed && session.role==Role.LEADER }==true }
    .maxByOrNull { it.state.session!!.ownerRev }

internal fun List<Device>.sortedForChooser(you: DeviceKey?): List<Device> = sortedWith(
    compareBy<Device> { when {
        it.key==you -> 0
        it.eligibleFor(Kind.VIDEO) -> 1
        it.presence==Presence.ONLINE -> 2
        it.presence==Presence.RECONNECTING -> 3
        else -> 4
    } }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.shownName })
