package com.ferrex.android.ui.companion

import android.app.Application
import android.app.Dialog
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.ComponentDialog
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.remote.RemoteAdapter
import com.ferrex.android.core.remote.WatchParty
import com.ferrex.android.core.remote.deviceState
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.remote.core.ClientFrame
import com.ferrex.remote.core.Intent
import com.ferrex.remote.core.PartyRequest
import com.ferrex.remote.core.PartyHealth
import com.ferrex.remote.core.PartyMedia
import com.ferrex.remote.core.PartyMember
import com.ferrex.remote.core.PartyProgramme
import com.ferrex.remote.core.PartyEdit
import com.ferrex.remote.core.PartyEntry
import com.ferrex.remote.core.PartyEvent
import com.ferrex.remote.core.PartySnapshot
import com.ferrex.remote.core.PlaybackTimeline
import java.io.File
import java.time.Duration
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.MutableStateFlow
import com.ferrex.android.core.remote.RosterSnapshot
import com.ferrex.android.core.remote.session
import com.ferrex.remote.core.Device
import com.ferrex.remote.core.DeviceOperation
import com.ferrex.remote.core.DeviceKey
import com.ferrex.remote.core.DeviceRouting
import com.ferrex.remote.core.DeviceSource
import com.ferrex.remote.core.DeviceGroup
import com.ferrex.remote.core.Caps
import com.ferrex.remote.core.Kind
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Rendering
import com.ferrex.remote.core.Presence
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import org.robolectric.shadows.ShadowDialog

/** Drive the actual Compose modal through its window. Stop at the outbound party request. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class WatchPartyInputTest {
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun tvCanEnterACodeAndCancelTheExactAdmissionWithOnlyTheRemote() = withParty(tv = true) {
        capture("tv-lobby")
        assertTrue("Initial TV focus: ${focused()}", node("party-key-A").config[SemanticsProperties.Focused])
        repeat(6) { index ->
            if (index != 0) key(KeyEvent.KEYCODE_DPAD_RIGHT)
            key(KeyEvent.KEYCODE_DPAD_CENTER)
        }
        capture("tv-join")
        assertTrue("Focus after code: ${focused()}", node("party-join").config[SemanticsProperties.Focused])
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        val admission = sent.single { it.request() == PartyRequest.Join("ABCDEF") }
        assertTrue(party.state.value.joining)
        back()
        assertFalse(party.panel.value)
        assertEquals(PartyRequest.Cancel(admission.id), sent.last().request())
    }

    @Test
    @Config(qualifiers = "w360dp-h740dp-port-mdpi")
    fun formattedPhonePasteRequiresExplicitReplacementAndBackPreservesTheCode() = withParty(tv = false, playing = true) {
        assertTrue(node("party-code").config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("abc 234")))
        frame()
        capture("phone-lobby")
        assertEquals("ABC234", node("party-code").config[SemanticsProperties.EditableText].text)
        click("party-join")
        capture("phone-replace")
        back()
        assertTrue(party.panel.value)
        assertTrue(sent.none { it.request() is PartyRequest.Join })
        click("party-join")
        click("party-confirm")
        assertEquals(PartyRequest.Join("ABC234"), sent.last().request())
        assertTrue(party.state.value.joining)
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun tvCanInspectTheLastScreenAndCancelTransferWithoutLosingItsPlace() {
        for (hosting in listOf(false, true)) {
            val members = (1..10).map { n ->
                PartyMember(UUID.randomUUID().toString(), "Viewer $n", "TV",
                    if (n == 10) PartyHealth.BEST_EFFORT else PartyHealth.READY,
                    if (hosting) n == 1 else n == 2, hosting, n == 1)
            }
            val room = PartySnapshot(UUID.randomUUID().toString(),
                PartyMedia(UUID.randomUUID().toString(), UUID.randomUUID().toString(), false, "Movie night", null),
                com.ferrex.remote.core.PartyProgramme(UUID.randomUUID().toString(), null, 1u, emptyList(), false),
                if (hosting) "ABC234" else null, members, false, false,
                PlaybackTimeline(UUID.randomUUID().toString(), 0u, 0u, 0), 1u, 1u)
            withParty(tv = true, playing = true, roster = room) {
                val last = (if (hosting) "party-host-" else "party-screen-") + members.last().id
                val count = sent.size
                if (hosting) {
                    capture("tv-host")
                    assertFullyVisible("party-toggle")
                    assertFullyVisible("party-stop")
                }
                for (step in 0..18) {
                    if (node(last).config.getOrNull(SemanticsProperties.Focused) == true) break
                    key(KeyEvent.KEYCODE_DPAD_DOWN)
                }
                capture(if (hosting) "tv-last-host" else "tv-last-guest")
                assertTrue("TV could not reach the last screen (host=$hosting, focus=${focused()})", node(last).config[SemanticsProperties.Focused])
                assertFullyVisible(last)
                val rowHeight = node(last).size.height
                key(KeyEvent.KEYCODE_DPAD_CENTER)
                if (hosting) {
                    capture("tv-transfer")
                    assertTrue(node("party-close").config[SemanticsProperties.Focused])
                    back()
                    assertTrue(node(last).config[SemanticsProperties.Focused])
                } else {
                    capture("tv-guest")
                    assertTrue("Expanded status", node(last).size.height > rowHeight)
                }
                assertFullyVisible(last)
                assertEquals(count, sent.size)
            }
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun tvIdleHostCanReachAndReorderTheLastQueuedItem() = withParty(tv = true) {
        click("party-start")
        val admission = sent.single { it.request() == PartyRequest.Open(true) }
        val entries = (1..12).map { PartyEntry(UUID.randomUUID().toString(), "Episode $it", false) }
        val room = PartySnapshot(UUID.randomUUID().toString(), null, PartyProgramme(null, null, 8u, entries, false),
            "ABC234", listOf(PartyMember(UUID.randomUUID().toString(), "Host", "TV", PartyHealth.BROWSING, true, true, true)),
            true, false, PlaybackTimeline(boot, 0u, 0u, 0), 3u, 5u)
        party.receive(PartyEvent.Joined(admission.id, room))
        frame()
        capture("tv-idle")
        click("party-queue")
        capture("tv-queue")
        val last = "party-entry-${entries.last().id}"
        for (index in 0..16) {
            if (node(last).config.getOrNull(SemanticsProperties.Focused) == true) break
            key(KeyEvent.KEYCODE_DPAD_DOWN)
        }
        assertTrue("Focus on final entry: ${focused()}", node(last).config[SemanticsProperties.Focused])
        assertFullyVisible(last)
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        assertFullyVisible("party-play-now")
        click("party-earlier")
        assertEquals(PartyRequest.Edit(room.room, 8u, entries.last().id, PartyEdit.EARLIER), sent.last().request())
        assertTrue(node(last).config[SemanticsProperties.Focused])
        assertFullyVisible(last)
        back()
        assertTrue(party.active && party.panel.value)
    }

    @Test
    @Config(qualifiers = "w360dp-h740dp-port-mdpi")
    fun phoneViewerCanQueueWithoutBeingOfferedHostActions() = withParty(tv = false) {
        val roomId = UUID.randomUUID().toString()
        party.joinOwn(roomId)
        val admission = sent.last()
        val room = PartySnapshot(roomId, null, PartyProgramme(null, null, 1u, emptyList(), false), null,
            listOf(PartyMember(UUID.randomUUID().toString(), "Host", "TV", PartyHealth.BROWSING, true, false, false),
                PartyMember(UUID.randomUUID().toString(), "Viewer", "Android", PartyHealth.BROWSING, false, false, true)),
            false, false, PlaybackTimeline(boot, 0u, 0u, 0), 2u, 2u)
        party.receive(PartyEvent.Joined(admission.id, room))
        frame()
        click("party-queue")
        click("party-channels")
        val choice = com.ferrex.remote.core.PartyChoice.Channel(UUID.randomUUID().toString(), 4u)
        val channels = com.ferrex.remote.core.PartyCatalog.Channels
        assertEquals(PartyRequest.Find(roomId, channels, 0u), sent.last().request())
        party.receive(PartyEvent.Results(sent.last().id, com.ferrex.remote.core.PartyPage(channels, 0u, false,
            listOf(com.ferrex.remote.core.PartyResult(choice, "Friday night")))))
        frame()
        click("party-result-0")
        capture("phone-channel")
        assertFalse(has("party-play-now"))
        click("party-add")
        assertEquals(PartyRequest.Choose(roomId, 2u, choice, false), sent.last().request())
    }

    private fun ClientFrame.Intent.request() = (intent as Intent.Party).request

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun tvCanMoveOrAddFromTheSameRowWithoutTouchingGuestControls() {
        fun id() = UUID.randomUUID().toString()
        val here = DeviceKey(id(), id())
        val phone = DeviceKey(here.accountId, id())
        val active = session(id(), 1u, Item(id(), Kind.VIDEO), Rendering.PLAYING,
            PlaybackTimeline(id(), 0u, 0u, 1_000_000))
        val rows = listOf(
            Device(phone, Presence.ONLINE, Caps(true, false), deviceState("Pixel", true, false, 800_000u, active),
                null, "android-phone", null, DeviceRouting(true, null)),
            Device(here, Presence.ONLINE, Caps(true, false), deviceState("Living room", true, false, 800_000u, null),
                null, "android-tv", null, DeviceRouting(true, null)),
        )
        var moved: DeviceKey? = null
        val roster = MutableStateFlow<RosterSnapshot?>(null)
        withParty(tv = true, devices = { party, boot ->
            roster.value = RosterSnapshot(boot, 1u, rows)
            DeviceConnection(party, roster, MutableStateFlow(here),
                MutableStateFlow(rows[1].state), MutableStateFlow(active.id), MutableStateFlow(null),
                { null }, { "The Last Observatory" }, { fail("unexpected follow") }, { session, target ->
                    assertEquals(active.id, session)
                    moved = target
                    true
                }, { _, _ -> fail("unexpected playback command") }, {}, {})
        }) {
            val add = "remote-add:" + here.clientDeviceId
            val move = "remote-device:" + here.clientDeviceId
            assertTrue(node("devices-close").config[SemanticsProperties.Focused])
            val online = requireNotNull(roster.value)
            assertTrue(has("feedback.toast"))
            // Lose the roster before the one-time tip has been dismissed.
            repeat(2) {
                roster.value = null
                frame()
                assertFalse(has("feedback.toast"))
                roster.value = online
                frame()
                assertFalse(has("feedback.toast"))
                assertTrue(node("devices-close").config[SemanticsProperties.Focused])
            }
            capture("tv-devices")
            for (i in 0..8) {
                if (node(move).config.getOrNull(SemanticsProperties.Focused) == true) break
                key(KeyEvent.KEYCODE_DPAD_DOWN)
            }
            assertTrue("Expected Move, got " + focused(), node(move).config[SemanticsProperties.Focused])
            assertFullyVisible(move)
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(here, moved)
            assertTrue(sent.isEmpty())
            key(KeyEvent.KEYCODE_DPAD_LEFT)
            assertTrue("Expected Add, got " + focused(), node(add).config[SemanticsProperties.Focused])
            assertFullyVisible(add)
            capture("tv-devices-add")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            val request = sent.single().request() as PartyRequest.Route
            assertEquals(DeviceOperation.ADD, request.route.action)
            assertEquals(phone, request.route.from)
            assertEquals(here, request.route.to)
            assertEquals(request.route, party.state.value.routing)
            party.receive(PartyEvent.Routed(sent.single().id, null))
            frame()
            assertNull(party.state.value.routing)

            val room = id()
            val group = DeviceGroup(room, id(), room, "The Last Observatory", true,
                PartyHealth.READY, true, 2u, true)
            val guest = DeviceKey(here.accountId, id())
            val offline = DeviceKey(here.accountId, id())
            val grouped = listOf(
                rows[0].copy(routing = DeviceRouting(true, group)), rows[1],
                rows[1].copy(key = guest, displayName = "Studio", platform = "desktop",
                    routing = DeviceRouting(true, group.copy(member = id(), host = false))),
                rows[1].copy(key = offline, displayName = "Bedroom", presence = Presence.OFFLINE),
            )
            roster.value = RosterSnapshot(boot, 2u, grouped)
            frame()
            val other = "remote-follow:" + guest.clientDeviceId
            val remove = "remote-remove:" + guest.clientDeviceId
            assertTrue(has(other) && has(remove))
            assertFalse(has("remote-info:" + offline.clientDeviceId))
            click(other)
            capture("tv-devices-group")
            // The destination starts below the fold on a 540dp TV. An OK
            // press must refer to the fully revealed row, including its name.
            for (step in 0..8) {
                if (node(move).config.getOrNull(SemanticsProperties.Focused) == true) break
                key(KeyEvent.KEYCODE_DPAD_DOWN)
            }
            assertTrue("Move from Studio, got " + focused(), node(move).config[SemanticsProperties.Focused])
            assertFullyVisible("remote-screen:" + here.clientDeviceId)
            capture("tv-devices-target")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            val chosen = sent.last().request() as PartyRequest.Route
            assertEquals(guest, chosen.route.from)
            assertEquals(here, chosen.route.to)
            assertEquals(DeviceOperation.MOVE, chosen.route.action)
            party.receive(PartyEvent.Refused(sent.last().id, com.ferrex.remote.core.PartyProblem.CHANGED))
            frame()
            click(remove)
            val leave = sent.last().request() as PartyRequest.Route
            assertEquals(DeviceOperation.REMOVE, leave.route.action)
            assertEquals(guest, leave.route.to)
            party.receive(PartyEvent.Routed(sent.last().id, null))
            frame()
            click("remote-offline")
            assertTrue(has("remote-info:" + offline.clientDeviceId))
            assertFalse(has("remote-device:" + offline.clientDeviceId))
            back()
            assertFalse(party.panel.value)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-mdpi")
    fun aJoinedScreenCanControlAnotherRoomWithoutJoiningOrReplacingMembers() {
        fun id() = UUID.randomUUID().toString()
        val here = DeviceKey(id(), id())
        val guest = DeviceKey(here.accountId, id())
        val other = DeviceKey(here.accountId, id())
        val target = DeviceKey(here.accountId, id())
        val room = id()
        val group = DeviceGroup(room, id(), null, null, false, PartyHealth.BROWSING, true, 2u, true)
        val member = group.copy(member = id(), host = false)
        val output = deviceState("Cinema room", true, false, 800_000u, null)
        fun screen(key: DeviceKey, name: String, route: DeviceGroup?) =
            Device(key, Presence.ONLINE, Caps(true, false), output, name, "android-tv", null, DeviceRouting(true, route))
        val rows = listOf(
            screen(here, "Cinema room", group),
            screen(guest, "Bedroom", member),
            screen(target, "Studio", null),
            screen(other, "Office", group.copy(room = id(), member = id())),
        )
        val roster = MutableStateFlow<RosterSnapshot?>(null)
        withParty(tv = true, devices = { party, boot ->
            roster.value = RosterSnapshot(boot, 1u, rows)
            DeviceConnection(party, roster, MutableStateFlow(here),
                MutableStateFlow(output), MutableStateFlow(null), MutableStateFlow(null), { null }, { null },
                { fail("Do not switch the bound player") }, { _, _ -> false },
                { _, _ -> fail("Do not change playback") }, {}, {})
        }) {
            party.start()
            val admission = sent.single { it.request() == PartyRequest.Open(true) }
            val state = PartySnapshot(room, null, PartyProgramme(null, null, 1u, emptyList(), false),
                "ABC234", listOf(
                    PartyMember(group.member, "Host", "TV", PartyHealth.BROWSING, true, true, true),
                    PartyMember(member.member, "Viewer", "TV", PartyHealth.BROWSING, false, true, false)
                ), true, false, PlaybackTimeline(boot, 0u, 0u, 0), 1u, 1u)
            party.receive(PartyEvent.Joined(admission.id, state))
            frame()
            assertFalse(has("remote-follow:" + other.clientDeviceId))
            click("remote-follow:" + guest.clientDeviceId)
            click("remote-device:" + target.clientDeviceId)
            val action = (sent.last().request() as PartyRequest.Route).route
            assertEquals(DeviceOperation.MOVE, action.action)
            assertEquals(guest, action.from)
            assertEquals(target, action.to)
            party.receive(PartyEvent.Routed(sent.last().id, room))
            // The destination reports a different room before its move arrives.
            roster.value = RosterSnapshot(boot, 2u, listOf(rows[0], rows[1],
                screen(target, "Studio", group.copy(room = id(), member = id())), rows[3]))
            frame()
            assertTrue(has("remote-follow:" + here.clientDeviceId))
            assertEquals(room, party.state.value.current?.room)
            roster.value = RosterSnapshot(boot, 3u, listOf(rows[0], screen(guest, "Bedroom", null),
                screen(target, "Studio", member.copy(member = id())), rows[3]))
            frame()
            assertTrue(has("remote-follow:" + here.clientDeviceId))
            assertFalse(has("remote-follow:" + target.clientDeviceId))
            assertFalse(has("remote-follow:" + other.clientDeviceId))
            assertEquals(room, party.state.value.current?.room)
            val before = sent.size
            assertTrue(has("remote-switch"))
            click("remote-switch")
            click("playback-source:" + other.clientDeviceId)
            assertEquals(before, sent.size)
            assertEquals(room, party.state.value.current?.room)
            assertFalse(has("remote-add:" + here.clientDeviceId))
            assertFalse(has("remote-remove:" + here.clientDeviceId))
            assertFalse(has("remote-device:" + target.clientDeviceId))
            click("remote-add:" + guest.clientDeviceId)
            val otherAdd = (sent.last().request() as PartyRequest.Route).route
            assertEquals(DeviceOperation.ADD, otherAdd.action)
            assertEquals(other, otherAdd.from)
            assertEquals(guest, otherAdd.to)
            assertEquals(rows[3].routing?.group?.room, (otherAdd.source as DeviceSource.Group).room)
            assertEquals(room, party.state.value.current?.room)
            party.receive(PartyEvent.Routed(sent.last().id, null))
            roster.value = RosterSnapshot(boot, 4u, rows.take(3))
            frame()
            assertFalse(has("remote-switch"))
        }
    }

    internal fun playlistConfirmation(tv: Boolean) =
        withParty(tv = tv, holdPlayback = true, music = true) {
            fun id() = UUID.randomUUID().toString()
            val roomId = id()
            val station = id()
            val occurrence = id()
            val music = com.ferrex.remote.core.PlaylistLink(id(), id(), id(), false, true)
            val link = com.ferrex.remote.core.ChannelLink(station, false, true, playlist = music)
            val scene = PartyProgramme(occurrence, "Shared mix", 1u, emptyList(), false, link)
            val room = PartySnapshot(roomId, PartyMedia(id(), id(), false, "Opening", null), scene, null,
                listOf(PartyMember(id(), "Host", "Desktop", PartyHealth.READY, true, false, false),
                    PartyMember(id(), "Listener", "Android", PartyHealth.LOADING, false, false, true)),
                true, false, PlaybackTimeline(boot, 0u, 0u, 0), 4u, 4u)
            assertTrue(party.tunePlaylist(station) { true })
            assertTrue(party.connectingMusic?.contains("playlist") == true)
            party.receive(PartyEvent.Joined(sent.last().id, room))
            assertEquals(roomId, party.state.value.current?.room)
            val before = sent.size
            assertTrue(party.channelStep(false))
            val stale = requireNotNull(party.trackChoice.value)
            assertEquals(before, sent.size)
            party.receive(PartyEvent.Changed(room.copy(revision = 5u, sequence = 5u)))
            party.confirmTrackChange(stale)
            assertEquals(before, sent.size)
            assertTrue(party.channelStep(false))
            frame()
            back()
            assertNull(party.trackChoice.value)
            assertEquals(before, sent.size)
            assertTrue(party.channelStep(false))
            val current = requireNotNull(party.trackChoice.value)
            assertTrue(party.channelStep(false))
            assertSame(current, party.trackChoice.value)
            party.confirmTrackChange(stale)
            assertSame(current, party.trackChoice.value)
            frame()
            click("party-confirm")
            party.confirmTrackChange(current)
            assertEquals(before + 1, sent.size)
            assertEquals(PartyRequest.ChannelStep(roomId, occurrence, 5u, false), sent.last().request())
        }

    private fun withParty(tv: Boolean, playing: Boolean = false, roster: PartySnapshot? = null,
                          holdPlayback: Boolean = false,
        devices: ((WatchParty, String) -> DeviceConnection)? = null, music: Boolean = false, run: Window.() -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val scope = CoroutineScope(Dispatchers.Main.immediate + SupervisorJob())
        val frames = BroadcastFrameClock()
        val recomposer = Recomposer(scope.coroutineContext)
        val host = PlaybackSessionHost({ null }, emptyFlow<Unit>(), { error("No local playback") }, scope)
        val boot = UUID.randomUUID().toString()
        val adapter = RemoteAdapter(host, scope, { null }, { null }, { boot }, { 0L },
            { error("No handoff") }, {}, { _, _ -> }, deviceState("fixture", true, false, 1_000_000u, null))
        val sent = mutableListOf<ClientFrame.Intent>()
        // Hold the renderer at admission while driving the real controls and socket reducer.
        val renderer = if (holdPlayback) CoroutineScope(scope.coroutineContext + kotlinx.coroutines.test.StandardTestDispatcher()) else scope
        val party = WatchParty(host, renderer, { null }, { 0L }, null,
            { sent.add(it as ClientFrame.Intent) }, adapter)
        try {
            val connection = devices?.invoke(party, boot)
            party.welcome(boot, if (music) 7u else if (holdPlayback) 4u else if (connection != null) 3u else 2u)
            if (connection != null) party.openDevices() else party.open()
            scope.launch(frames) { recomposer.runRecomposeAndApplyChanges() }
            val shown = roster?.let { party.state.value.copy(current = it) }
            controller.get().setContent(parent = recomposer) {
                FerrexTheme {
                    if (shown == null) WatchPartyHost(party, playing, tv, connection)
                    else WatchPartyDialog(party, shown, playing, tv)
                }
            }
            controller.visible()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(250))
            val dialog = requireNotNull(ShadowDialog.getLatestDialog())
            val activity = controller.get().window.decorView
            activity.dispatchWindowFocusChanged(false)
            requireNotNull(dialog.window).decorView.dispatchWindowFocusChanged(true)
            val window = Window(dialog, party, sent, boot, frames, activity, if (tv) 960 else 360, if (tv) 540 else 740)
            try { window.frame(); window.run() } finally { window.close() }
        } finally {
            controller.pause().stop().destroy()
            recomposer.cancel()
            party.close()
            host.close()
            scope.cancel()
        }
    }

    private class Window(val dialog: Dialog, val party: WatchParty, val sent: List<ClientFrame.Intent>,
        val boot: String, val frames: BroadcastFrameClock, val activity: View, val width: Int, val height: Int) {
        private val root = requireNotNull(dialog.window).decorView
        private val surface = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        private var time = 0L
        fun close() = surface.recycle()

        // The activity and its secondary Compose window share a frame clock.
        // Advance both, including scrolling and focus changes, before inspecting.
        fun frame() {
            repeat(18) {
                Snapshot.sendApplyNotifications()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
                frames.sendFrame(++time * 32_000_000L)
                for (view in listOf(activity, root)) {
                    if (!view.isAttachedToWindow) continue
                    view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                    view.layout(0, 0, width, height)
                }
                if (root.isAttachedToWindow) {
                    surface.eraseColor(0)
                    root.draw(Canvas(surface))
                }
            }
        }
        fun has(tag: String) = nodes().any { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
        fun node(tag: String) = nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
        fun focused(): String {
            val focused = nodes().filter { it.config.getOrNull(SemanticsProperties.Focused) == true }
                .map { it.config.getOrNull(SemanticsProperties.TestTag) ?: it.config.getOrNull(SemanticsProperties.Text) }
            return "$focused in ${root.findFocus()?.javaClass?.simpleName}, window=${root.hasWindowFocus()}, touch=${root.isInTouchMode}"
        }
        private fun nodes(): List<SemanticsNode> {
            fun views(v: View): List<View> = listOf(v) +
                if (v is ViewGroup) (0 until v.childCount).flatMap { views(v.getChildAt(it)) } else emptyList()
            fun nodes(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::nodes)
            return views(root).mapNotNull { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }.flatMap { nodes(it.rootSemanticsNode) }
        }
        fun assertFullyVisible(tag: String) {
            val row = node(tag)
            val bounds = row.boundsInRoot
            assertTrue("Clipped $tag at $bounds, measured ${row.size}",
                row.size.height > 0 && bounds.height >= row.size.height - 1 && bounds.width >= row.size.width - 1)
        }
        fun key(code: Int) {
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
            dialog.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
            frame()
        }
        fun click(tag: String) {
            assertTrue(node(tag).config[SemanticsActions.OnClick].action!!.invoke())
            frame()
        }
        fun back() {
            (dialog as ComponentDialog).onBackPressedDispatcher.onBackPressed()
            frame()
        }
        fun capture(name: String) {
            val dir = System.getenv("FERREX_PARTY_CAPTURE_DIR")?.let(::File) ?: return
            File(dir, "party-$name.png").outputStream().use { surface.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
    }
}
