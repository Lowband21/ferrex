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

    @Test fun aPrivatePlayerIsStatusOnlyEvenWhenAnOrdinaryVideoHasTheSameId() {
        // The roster can describe ordinary and control-only sessions with
        // matching raw item IDs. Never resolve the latter as a local title.
        val restricted = other.copy(controlOnly = true)
        val mixed = roster.copy(devices = listOf(output(phone, source), output(tv, restricted)))
        val lookups = mutableListOf<Item>()
        val rows = mixed.playDestinations(phone, Kind.VIDEO) { lookups.add(it); "Movie" }
        assertEquals(listOf(source.item), lookups)
        assertTrue(rows.single { it.key == phone }.status.endsWith("Playing · Movie"))
        val privateScreen = rows.single { it.key == tv }
        assertEquals("TV · Paused", privateScreen.status)
        assertFalse(privateScreen.enabled)
        val actions = mixed.outputs(phone, mixed.devices.last())
        assertTrue(actions.all { it.actions.transfer == null && it.actions.add == null })
    }

    @Test fun playbackSelectionFollowsTheSessionAcrossAMoveAndExpiresWhenAPlayerIsReused() {
        val sources = roster.playbacks(phone)
        assertEquals(2, sources.size)
        assertEquals(phone, sources.first().source)
        val choice = sources.single { it.source == tv }
        val pin = PlaybackPin(roster.bootId, phone, choice.id, tv)
        assertEquals(tv, roster.pinned(phone, pin)?.key)
        val desk = DeviceKey(phone.accountId, id())
        val transferred = roster.copy(revision = 2u, devices = listOf(
            output(desk, other.copy(ownerRev = 3u)), output(tv, other), output(phone, source)))
        assertEquals(desk, transferred.pinned(phone, pin)?.key)
        val replaced = roster.copy(devices = listOf(output(tv, other.copy(id = id())), output(phone, source)))
        assertNull(replaced.pinned(phone, pin))
        val reopening = roster.copy(devices = listOf(output(tv, null), output(phone, source)))
        assertTrue(reopening.reopening(phone, pin))
        assertFalse(reopening.copy(bootId = id()).reopening(phone, pin))
        assertFalse(replaced.reopening(phone, pin))
        assertFalse(transferred.reopening(phone, pin))
        val resumed = roster.copy(devices = listOf(output(tv, other.copy(item = Item(id(), Kind.AUDIO))), output(phone, source)))
        assertEquals(tv, resumed.pinned(phone, pin)?.key)
        assertFalse(resumed.reopening(phone, pin))
        assertNull(roster.copy(bootId = id()).pinned(phone, pin))
        assertNull(roster.pinned(tv, pin))
        assertTrue(roster.copy(devices = listOf(output(DeviceKey(id(), id()), other))).playbacks(phone).isEmpty())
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
