@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.Density
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import com.ferrex.android.core.companion.CompanionDisplay
import com.ferrex.android.ui.SheetWindows
import com.ferrex.android.ui.companion.*
import com.ferrex.android.ui.composeOwners
import com.ferrex.android.ui.preorder
import com.ferrex.android.ui.renderSheet
import com.ferrex.presentation.core.QueueFacts
import com.ferrex.presentation.core.QueueItem
import com.ferrex.presentation.core.QueueSource
import com.ferrex.presentation.ffi.queueWindow
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.remote.*
import com.ferrex.remote.core.Caps
import com.ferrex.remote.core.ChannelSession
import com.ferrex.remote.core.ChannelKind
import com.ferrex.remote.core.Device
import com.ferrex.remote.core.DeviceKey
import com.ferrex.remote.core.DeviceRouting
import com.ferrex.remote.core.ChannelLink
import com.ferrex.remote.core.ClientFrame
import com.ferrex.remote.core.DeviceGroup
import com.ferrex.remote.core.DeviceOperation
import com.ferrex.remote.core.DeviceSource
import com.ferrex.remote.core.PartyEvent
import com.ferrex.remote.core.PartyHealth
import com.ferrex.remote.core.PartyMedia
import com.ferrex.remote.core.PartyMember
import com.ferrex.remote.core.PartyProgramme
import com.ferrex.remote.core.PartyRequest
import com.ferrex.remote.core.PartySnapshot
import com.ferrex.remote.core.partyProtocol
import com.ferrex.remote.core.Intent
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Kind
import com.ferrex.remote.core.PlaybackTimeline
import com.ferrex.remote.core.Presence
import com.ferrex.remote.core.Status
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.emptyFlow
import com.ferrex.remote.core.Rendering
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Real Material sheet and Media3 events, with a synthetic queue and account-free roster. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w360dp-h760dp-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneNowPlayingTest {
    /** Supply the same live roster, native session and intent flows as both phone sheets. */
    private class Devices(val local: Boolean, channel: Boolean = false) : AutoCloseable {
        private fun id() = UUID.randomUUID().toString()
        private val boot = id()
        val phone = DeviceKey(id(), id())
        val tv = DeviceKey(phone.accountId, id())
        val offline = DeviceKey(phone.accountId, id())
        val laptop = DeviceKey(phone.accountId, id())
        private val active = session(id(), 1u, Item(id(), Kind.VIDEO), Rendering.PLAYING,
            PlaybackTimeline(boot, 0u, 0u, 1_000_000),
            channel = if (channel) ChannelSession(id(), ChannelKind.FINITE, "Late show") else null)
        private fun screen(key: DeviceKey, name: String, playing: Boolean) =
            Device(key, if (key == offline) Presence.OFFLINE else Presence.ONLINE, Caps(true, false),
                deviceState(name, true, false, 700_000u, active.takeIf { playing }), null,
                if (key == phone) "android-phone" else "android-tv", null, DeviceRouting(true, null))
        private val screens = listOf(screen(phone, "Pixel", local), screen(tv, "Living room", !local),
            screen(offline, "Bedroom", false))
        val roster = MutableStateFlow<RosterSnapshot?>(RosterSnapshot(boot, 1u, screens))
        private val scope = CoroutineScope(Dispatchers.Main.immediate)
        private val host = PlaybackSessionHost({ null }, emptyFlow<Unit>(), { error("Unexpected launch") }, scope)
        private val adapter = RemoteAdapter(host, scope, { null }, { null }, { boot }, { 0L },
            { error("Unexpected load") }, {}, { _, _ -> }, screens.first().state)
        private val sent = mutableListOf<ClientFrame.Intent>()
        // Hold the media resolver while the sheet observes a real admission.
        private val playback = PartyPlayback({ kotlinx.coroutines.awaitCancellation() }) { _, _, _ -> false }
        private val party = WatchParty(host, scope, { null }, { 0L }, playback,
            { sent.add(it as ClientFrame.Intent) }, adapter).apply { welcome(boot, partyProtocol()) }

        val sentCount get() = sent.size

        fun secondPlayback() {
            // Equal media, different session. A source change is a control
            // selection only and doesn't route or pause either player.
            val desk = screen(laptop, "Desk", false).copy(platform = "desktop",
                state = screens[1].state.copy(name = "Desk", session = active.copy(id = id())))
            roster.value = RosterSnapshot(boot, 2u, screens + desk)
        }

        fun privateChannel(withTv: Boolean): DeviceSource.Group {
            val channel = id()
            val room = id()
            val play = id()
            val here = DeviceGroup(room, id(), play, "Late show", true, PartyHealth.READY,
                true, if (withTv) 2u else 1u, withTv, partyProtocol(), null)
            val remote = here.copy(member = id(), host = false)
            val members = buildList {
                add(PartyMember(here.member, "Host", "Android", PartyHealth.READY, true, true, true))
                if (withTv) add(PartyMember(remote.member, "Viewer", "TV", PartyHealth.READY, false, true, false))
            }
            val programme = PartyProgramme(play, "Late show", 1u, emptyList(), false, ChannelLink(channel, false, true))
            val snapshot = PartySnapshot(room, PartyMedia(active.item.id, id(), false, "The Crossing", 60_000_000u),
                programme, null, members, true, false, PlaybackTimeline(boot, 0u, 0u, 1_000_000), 1u, 1u)
            assertTrue(party.tune(channel, false, { true }) { error("Unexpected solo start") })
            party.receive(PartyEvent.Joined(sent.last().id, snapshot))
            roster.value = RosterSnapshot(boot, 2u, listOf(
                screens[0].copy(routing = DeviceRouting(true, here, partyProtocol())),
                screens[1].copy(routing = DeviceRouting(true, remote.takeIf { withTv }, partyProtocol())),
                screen(laptop, "Desk", false).copy(routing = DeviceRouting(true, null, partyProtocol())),
            ))
            return DeviceSource.Group(room, here.member, play)
        }

        fun route() = ((sent.last().intent as Intent.Party).request as PartyRequest.Route).route
        private val pending = MutableStateFlow<IntentView?>(null)
        val moved get() = (pending.value?.intent as? Intent.Move)?.to
        val runtime = DeviceConnection(party, roster, MutableStateFlow(phone),
            MutableStateFlow(screens.first().state), MutableStateFlow(active.id), pending,
            { if (local) active.item.id else null }, { "The Crossing" },
            { error("Unexpected follow") }, { session, device ->
                assertEquals(active.id, session)
                pending.value = IntentView(id(), Intent.Move(session, device, false), Status.Accepted)
                true
            }, { _, _ -> error("Unexpected playback command") }, {}, { pending.value = null })
        override fun close() {
            party.close()
            host.close()
            scope.cancel()
        }
    }
    private val item = QueueItem("one", "00000000-0000-4000-8000-000000000001", "The Crossing", "North Shore · S02 E04", null,
        2_880_000uL, 952_000uL, false, false, true)
    private val next = item.copy(key = "two", mediaId = "00000000-0000-4000-8000-000000000002",
        title = "First Light", subtitle = "North Shore · S02 E05")
    private val queue = queueWindow(QueueFacts(QueueSource.SERIES, "North Shore", "one", 2u, null, next,
        false, null, false), 0u, listOf(item, next))

    private class NativePlayer : SimpleBasePlayer(Looper.getMainLooper()) {
        private var playing = true
        override fun getState(): State = State.Builder()
            .setAvailableCommands(Player.Commands.Builder().addAll(Player.COMMAND_GET_TIMELINE,
                Player.COMMAND_GET_CURRENT_MEDIA_ITEM, Player.COMMAND_PLAY_PAUSE,
                Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM, Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                Player.COMMAND_SEEK_BACK, Player.COMMAND_SEEK_FORWARD).build())
            .setSeekBackIncrementMs(15_000).setSeekForwardIncrementMs(30_000)
            .setPlaylist(listOf(MediaItemData.Builder("one").setMediaItem(MediaItem.fromUri("https://example.test/one"))
                .setDurationUs(2_880_000_000L).build()))
            .setContentPositionMs(952_000L)
            .setPlayWhenReady(playing, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
            .setPlaybackState(Player.STATE_READY).build()
        fun pauseExternally() { playing = false; invalidateState() }
    }

    @Test fun destinationIsVisibleOnOpeningAndRemainsInPlaceThroughPauseMoveAndCancel() = Devices(true).use { devices ->
        val player = NativePlayer()
        var dismissed = false
        var openedQueue = false
        render(360, 760, {
            LocalNowPlayingSheet(player, queue, null, null, { true }, { dismissed = true }, { openedQueue = true }) {
                PlaybackDevices(devices.runtime, local = true, originCurrent = it)
            }
        }) {
            capture("devices-phone")
            val add = tagged("remote-add:${devices.tv.clientDeviceId}")
            val destination = tagged("remote-device:${devices.tv.clientDeviceId}")
            assertTrue("add=${add.boundsInWindow}", add.boundsInWindow.height >= 48f)
            assertTrue(add.boundsInWindow.right <= destination.boundsInWindow.left)
            assertTrue("destination=${destination.boundsInWindow} root=${destination.boundsInRoot}", destination.boundsInWindow.height >= 48f)
            assertTrue(destination.boundsInWindow.top >= tagged("local-toggle").boundsInWindow.bottom)
            assertTrue(tagged("local-previous").config.contains(SemanticsProperties.Disabled))
            assertFalse(tagged("local-next").config.contains(SemanticsProperties.Disabled))
            player.pauseExternally()
            settle()
            assertEquals("Play", tagged("local-toggle").config[SemanticsProperties.ContentDescription].single())
            tagged("remote-device:${devices.tv.clientDeviceId}").click()
            settle()
            assertEquals(devices.tv, devices.moved)
            assertFalse(nodes().any { it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("remote-add:") == true })
            assertFalse(dismissed)
            assertFalse(openedQueue)
            capture("devices-moving")
            feedbackActions().single { it.text() == "Cancel" }.click()
            settle()
            assertNull(devices.moved)
            tagged("now-playing-queue").click()
            assertTrue(openedQueue)
        }
        player.release()
    }

    @Test
    @Config(qualifiers = "w740dp-h360dp-land-mdpi")
    fun landscapeHasSeparateReachableControlsAndDestinationsWithoutQueueData() = Devices(true).use { devices ->
        val player = NativePlayer()
        render(740, 360, {
            LocalNowPlayingSheet(player, null, CompanionDisplay("The Crossing", item.subtitle), null, { true }, {}, {}) {
                PlaybackDevices(devices.runtime, local = true, originCurrent = it)
            }
        }) {
            capture("devices-landscape")
            val control = tagged("local-toggle").boundsInWindow
            val target = tagged("remote-device:${devices.tv.clientDeviceId}").boundsInWindow
            assertTrue("control=$control, device=$target", control.height >= 48f && target.height >= 48f && target.left > control.right)
            assertEquals("Back 15 seconds", tagged("local-back").config[SemanticsProperties.ContentDescription].single())
            assertEquals("Forward 30 seconds", tagged("local-forward").config[SemanticsProperties.ContentDescription].single())
        }
        player.release()
    }

    @Test
    @Config(qualifiers = "w320dp-h640dp-mdpi")
    fun expandedRemoteOffersSeparateActionsAndRevealsOfflineDevicesAtLargeType() = Devices(false).use { devices ->
        val ui = RemotePlayerUi(RemotePlayingUi("The extraordinarily long title of a journey across the ocean",
            item.subtitle, "Living room", "tv", Rendering.PAUSED, 952_000_000L, 2_880_000_000L, .7f, true))
        render(320, 640, {
            CompositionLocalProvider(LocalDensity provides Density(1f, 1.6f)) {
                PhoneRemoteNowPlayingPanel(ui, RemotePlayerActions({}, {}, {}, {}, {}), {}, queue = queue, onOpenQueue = {},
                    deviceList = { PlaybackDevices(devices.runtime, local = false) })
            }
        }) {
            val add = "remote-add:${devices.phone.clientDeviceId}"
            val move = "remote-device:${devices.phone.clientDeviceId}"
            val scroll = nodes().single { it.config.contains(SemanticsProperties.VerticalScrollAxisRange) }
            scroll.config[SemanticsActions.ScrollBy].action!!.invoke(0f, tagged(add).positionInRoot.y - 140f)
            settle()
            capture("devices-large-type")
            assertTrue(tagged(add).boundsInWindow.height >= 48f)
            assertTrue(tagged(move).boundsInWindow.height >= 48f)
            assertFalse(tagged(move).boundsInWindow.overlaps(tagged(add).boundsInWindow))
            tagged(move).click()
            assertEquals(devices.phone, devices.moved)
            settle()
            feedbackActions().single { it.text() == "Cancel" }.click()
            settle()
            val disclosure = "remote-offline"
            assertTrue(tagged(disclosure).size.height >= 48)
            tagged(disclosure).click()
            settle()
            capture("devices-offline")
            assertEquals("Expanded", tagged(disclosure).config[SemanticsProperties.StateDescription])
            val offline = tagged("remote-screen:${devices.offline.clientDeviceId}")
            assertTrue("Expanded offline row at ${offline.boundsInRoot}", offline.boundsInWindow.height >= 48f)
            assertNull(offline.config.getOrNull(SemanticsActions.OnClick))
            assertNull(devices.moved)
        }
    }

    @Test fun privateChannelActionsUseTheLiveRoomFromTheNowPlayingSheet() {
        for ((operation, tag) in listOf(DeviceOperation.ADD to "add",
            DeviceOperation.REMOVE to "remove", DeviceOperation.MOVE to "device")) {
            Devices(true).use { devices ->
                val source = devices.privateChannel(withTv = operation != DeviceOperation.ADD)
                val target = if (operation == DeviceOperation.MOVE) devices.laptop else devices.tv
                val player = NativePlayer()
                render(360, 760, {
                    LocalNowPlayingSheet(player, null, null, null, { true }, {}, {}, channelTitle = "Late show") {
                        PlaybackDevices(devices.runtime, local = true, originCurrent = it)
                    }
                }) {
                    tagged("remote-$tag:${target.clientDeviceId}").click()
                    val route = devices.route()
                    assertEquals(operation, route.action)
                    assertEquals(target, route.to)
                    if (operation == DeviceOperation.REMOVE) {
                        assertEquals(devices.tv, route.from)
                        assertEquals(source.room, (route.source as DeviceSource.Group).room)
                    } else {
                        assertEquals(devices.phone, route.from)
                        assertEquals(source, route.source)
                    }
                    assertNull(devices.moved)
                }
                player.release()
            }
        }
    }

    @Test fun standaloneChannelMovesWithItsOwnNavigationOutsideAGroup() = Devices(true, channel = true).use { devices ->
        val player = NativePlayer()
        render(360, 760, {
            LocalNowPlayingSheet(player, null, null, null, { true }, {}, {}, channelTitle = "Late show") {
                PlaybackDevices(devices.runtime, local = true, originCurrent = it)
            }
        }) {
            val tags = nodes().mapNotNull { it.config.getOrNull(SemanticsProperties.TestTag) }
            assertFalse(tags.any { it.startsWith("remote-add:") || it == "local-next" || it == "watch-party-open" })
            val move = tagged("remote-device:${devices.tv.clientDeviceId}")
            assertTrue(move.boundsInWindow.height >= 48f)
            move.click()
            assertEquals(devices.tv, devices.moved)
        }
        player.release()
    }

    @Test fun nowPlayingChooserDirectsAddHereToTheSelectedSourceOnly() = Devices(false).use { devices ->
        render(360, 760, {
            PlaybackDevices(devices.runtime, local = false)
        }) {
            val picker = "remote-switch"
            assertFalse(nodes().any { it.config.getOrNull(SemanticsProperties.TestTag) == picker })
            devices.secondPlayback()
            settle()
            tagged(picker).click()
            settle()
            val choice = "playback-source:" + devices.laptop.clientDeviceId
            popup(choice).click()
            settle()
            assertEquals(devices.laptop, devices.runtime.pin?.screen)
            assertNull(devices.moved)
            assertEquals(0, devices.sentCount)
            val snapshot = requireNotNull(devices.roster.value)
            devices.roster.value = snapshot.copy(revision = 3u, devices = snapshot.devices.reversed())
            settle()
            assertEquals(devices.laptop, devices.runtime.pin?.screen)
            val add = tagged("remote-add:" + devices.phone.clientDeviceId)
            assertTrue(add.boundsInWindow.height >= 48f)
            add.click()
            settle()
            assertEquals(1, devices.sentCount)
            val route = devices.route()
            assertEquals(DeviceOperation.ADD, route.action)
            assertEquals(devices.laptop, route.from)
            assertEquals(devices.phone, route.to)
        }
    }

    @Test fun changedPlaybackRemovesReplacementConsentWithoutSendingAMove() {
        var title by mutableStateOf<String?>("Drift")
        var closed = false
        var replaced = false
        render(360, 760, {
            PlaybackReplacementDialog("Office", title, moving = true,
                onCancel = { closed = true }, onReplace = { replaced = true })
        }) {
            assertTrue(nodes().any { it.text().contains("Drift on Office") })
            assertTrue(nodes().any { it.text() == "Replace and move" })
            title = null
            settle()
            assertFalse(nodes().any { it.text() == "Replace and move" })
            nodes().single { it.text() == "Close" }.click()
            assertTrue(closed)
            assertFalse(replaced)
        }
    }

    private fun render(width: Int, height: Int, content: @Composable () -> Unit, inspect: Window.() -> Unit) =
        renderSheet(width, height, content) { sheet -> Window(sheet).apply { settle() }.inspect() }

    private fun SemanticsNode.text() = config.getOrNull(SemanticsProperties.Text)?.joinToString(" ") { it.text }.orEmpty()
    private fun SemanticsNode.click() = assertTrue(config[SemanticsActions.OnClick].action!!.invoke())

    private class Window(private val sheet: SheetWindows) {
        private val windows = sheet.roots
        // A transient feedback popup can sit above the sheet. Target the
        // actual Devices content after layout, or the standalone dialog.
        private val root by lazy {
            windows.asReversed().firstOrNull { window ->
                nodes(window).any { it.config.getOrNull(SemanticsProperties.TestTag) == "remote-devices" }
            } ?: windows.last()
        }
        private val surface = Bitmap.createBitmap(sheet.width, sheet.height, Bitmap.Config.ARGB_8888)

        // Dispatch draw also measures descendants subcomposed while scrolling.
        fun settle() = sheet.advance(24, 32) { root.draw(Canvas(surface)) }

        // The popup has its own scroll container. Keep layout assertions in the sheet.
        fun nodes(): List<SemanticsNode> = nodes(root)
        fun feedbackActions(): List<SemanticsNode> = windows.toList().flatMap { nodes(it) }.filter {
            it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("feedback.action.") == true
        }
        private fun nodes(window: View): List<SemanticsNode> =
            window.composeOwners().firstOrNull()?.rootSemanticsNode?.preorder().orEmpty()
        fun popup(tag: String) = windows.toList().flatMap { nodes(it) }
            .single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
        fun tagged(tag: String): SemanticsNode {
            val nodes = nodes()
            return nodes.singleOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
                ?: error("Expected $tag in ${nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.TestTag) }}")
        }

        fun capture(scene: String) {
            val directory = System.getenv("FERREX_NOW_PLAYING_CAPTURE_DIR")?.let(::File) ?: return
            directory.mkdirs()
            File(directory, "$scene.png").outputStream().use { surface.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
    }
}
