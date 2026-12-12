package com.ferrex.android.ui.companion

import com.ferrex.android.core.remote.RosterSnapshot
import com.ferrex.android.core.remote.deviceState
import com.ferrex.android.core.remote.session
import com.ferrex.remote.core.*
import org.junit.Assert.*
import org.junit.Test

class PhonePlaybackDevicesTest {
    private val phone = DeviceKey("account", "phone")
    private val tv = DeviceKey("account", "tv")
    private val source = session("local", 1u, Item("episode", Kind.VIDEO), Rendering.PLAYING,
        PlaybackTimeline("boot", 0u, 0u, 1_000_000))
    private val other = source.copy(id = "elsewhere", rendering = Rendering.PAUSED)
    private fun output(key: DeviceKey, playing: Session?) = Device(key, Presence.ONLINE, Caps(true, false),
        deviceState(key.clientDeviceId, true, false, 500_000u, playing), null,
        if (key == phone) "android-phone" else "android-tv", null)
    private val roster = RosterSnapshot("boot", 1u, listOf(output(phone, source), output(tv, other)))

    @Test fun localMoveRequiresMatchingNativeItemAndCurrentRosterLeaderEvenForTheSameVideo() {
        assertEquals(source, roster.localMoveSource(phone, source, "episode"))
        assertNull(roster.localMoveSource(phone, other, "episode"))
        assertNull(roster.localMoveSource(phone, source, "different"))
        assertNull(roster.localMoveSource(phone, source.copy(role = Role.FOLLOWER), "episode"))
        assertNull(roster.localMoveSource(phone, source.copy(rendering = Rendering.LOADING), "episode"))
        assertNull(roster.localMoveSource(phone, source.copy(ownerRev = 2u), "episode"))
        val offline = roster.copy(devices = listOf(output(phone, source).copy(presence = Presence.OFFLINE)))
        assertNull(offline.localMoveSource(phone, source, "episode"))
        val promoted = roster.copy(devices = listOf(output(phone, source), output(tv, source.copy(ownerRev = 2u))))
        assertNull(promoted.localMoveSource(phone, source, "episode"))
        assertFalse(promoted.canMoveTo(source, tv))
    }

    @Test fun aBusyDestinationCanReceiveAMoveButASecondOutputOfTheSameSessionCannot() {
        val move = roster.playbackDevices(phone, DeviceAction.Move, source) { "Episode" }.single()
        assertEquals(tv, move.key)
        assertTrue(move.status.contains("Paused"))
        assertTrue(move.enabled)
        assertTrue(roster.canMoveTo(source, tv))
        assertFalse(roster.canMoveTo(source, phone))
        val follower = output(tv, source.copy(role = Role.FOLLOWER))
        val sharing = roster.copy(devices = listOf(output(phone, source), follower))
        assertTrue(sharing.playbackDevices(phone, DeviceAction.Move, source) { null }.isEmpty())
        assertFalse(sharing.canMoveTo(source, tv))
        // An independent Play on press can still target either device.
        assertEquals(listOf(phone, tv), sharing.playbackDevices(phone, DeviceAction.Play) { null }.map { it.key })
    }

    @Test fun eligibilityIsRecheckedAgainstTheLatestDeviceFacts() {
        val target = output(tv, null)
        for (unavailable in listOf(target.copy(presence = Presence.RECONNECTING), target.copy(presence = Presence.OFFLINE),
            target.copy(caps = Caps(false, true)), target.copy(state = target.state.copy(acceptsRemoteStart = false)))) {
            val latest = roster.copy(devices = listOf(output(phone, source), unavailable))
            assertFalse(latest.playbackDevices(phone, DeviceAction.Move, source) { null }.single().enabled)
            assertFalse(latest.canMoveTo(source, tv))
        }
    }
}
