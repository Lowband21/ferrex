package com.ferrex.android.ui.companion

import com.ferrex.android.core.remote.RosterSnapshot
import com.ferrex.android.core.remote.deviceState
import com.ferrex.android.core.remote.session
import com.ferrex.remote.core.*
import org.junit.Assert.*
import org.junit.Test

class PhonePlaybackDevicesTest {
    private fun id() = java.util.UUID.randomUUID().toString()
    private val phone = DeviceKey(id(), id())
    private val tv = DeviceKey(phone.accountId, id())
    private val source = session(id(), 1u, Item(id(), Kind.VIDEO), Rendering.PLAYING,
        PlaybackTimeline(id(), 0u, 0u, 1_000_000))
    private val other = source.copy(id = id(), rendering = Rendering.PAUSED)
    private fun output(key: DeviceKey, playing: Session?) = Device(key, Presence.ONLINE, Caps(true, false),
        deviceState(key.clientDeviceId, true, false, 500_000u, playing), null,
        if (key == phone) "android-phone" else "android-tv", null, DeviceRouting(true, null))
    private val roster = RosterSnapshot(id(), 1u, listOf(output(phone, source), output(tv, other)))

    @Test fun localMoveRequiresMatchingNativeItemAndCurrentRosterLeaderEvenForTheSameVideo() {
        assertEquals(source, roster.localMoveSource(phone, source, source.item.id))
        assertNull(roster.localMoveSource(phone, other, source.item.id))
        assertNull(roster.localMoveSource(phone, source, "different"))
        assertNull(roster.localMoveSource(phone, source.copy(role = Role.FOLLOWER), source.item.id))
        assertNull(roster.localMoveSource(phone, source.copy(rendering = Rendering.LOADING), source.item.id))
        assertNull(roster.localMoveSource(phone, source.copy(ownerRev = 2u), source.item.id))
        val offline = roster.copy(devices = listOf(output(phone, source).copy(presence = Presence.OFFLINE)))
        assertNull(offline.localMoveSource(phone, source, source.item.id))
        val promoted = roster.copy(devices = listOf(output(phone, source), output(tv, source.copy(ownerRev = 2u))))
        assertNull(promoted.localMoveSource(phone, source, source.item.id))
        assertNull(promoted.sourceDevice(phone, null, true, source, source.item.id, other.id))
    }

    @Test fun aBusyDestinationCanReceiveAMoveButASecondOutputOfTheSameSessionCannot() {
        val rows = roster.outputs(phone, roster.devices.first())
        val self = rows.single { it.device.key == phone }.actions
        val target = rows.single { it.device.key == tv }.actions
        assertTrue(self.active)
        assertNull(self.transfer)
        assertNull(self.add)
        assertEquals(source.id, target.transfer)
        assertEquals(other.id, target.add?.replacing?.id)
        assertEquals(tv, target.add?.to)
        val follower = output(tv, source.copy(role = Role.FOLLOWER))
        val sharing = roster.copy(devices = listOf(output(phone, source), follower))
        val active = sharing.outputs(phone, sharing.devices.first())
        assertTrue(active.all { it.actions.active && it.actions.add == null && it.actions.transfer == null })
        // An independent Play on press can still target either device.
        assertEquals(listOf(phone, tv), sharing.playDestinations(phone, Kind.VIDEO) { null }.map { it.key })
    }

    @Test fun eligibilityIsRecheckedAgainstTheLatestDeviceFacts() {
        val target = output(tv, null)
        for (unavailable in listOf(target.copy(presence = Presence.RECONNECTING), target.copy(presence = Presence.OFFLINE),
            target.copy(caps = Caps(false, true)), target.copy(state = target.state.copy(acceptsRemoteStart = false)))) {
            val latest = roster.copy(devices = listOf(output(phone, source), unavailable))
            val actions = latest.outputs(phone, latest.devices.first()).single { it.device.key == tv }.actions
            assertNull(actions.add)
            assertNull(actions.transfer)
            assertNull(actions.moveGroup)
        }
    }
}
