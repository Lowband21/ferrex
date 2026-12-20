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
                if (hosting) capture("tv-host")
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

    private fun withParty(tv: Boolean, playing: Boolean = false, roster: PartySnapshot? = null, run: Window.() -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val scope = CoroutineScope(Dispatchers.Main.immediate + SupervisorJob())
        val frames = BroadcastFrameClock()
        val recomposer = Recomposer(scope.coroutineContext)
        val host = PlaybackSessionHost({ null }, emptyFlow<Unit>(), { error("No local playback") }, scope)
        val boot = UUID.randomUUID().toString()
        val adapter = RemoteAdapter(host, scope, { null }, { null }, { boot }, { 0L },
            { error("No handoff") }, {}, { _, _ -> }, deviceState("fixture", true, false, 1_000_000u, null))
        val sent = mutableListOf<ClientFrame.Intent>()
        val party = WatchParty(host, scope, { null }, { 0L }, null,
            { sent.add(it as ClientFrame.Intent) }, adapter)
        try {
            party.welcome(boot, 2u)
            party.open()
            scope.launch(frames) { recomposer.runRecomposeAndApplyChanges() }
            controller.get().setContent(parent = recomposer) {
                FerrexTheme {
                    if (roster == null) WatchPartyHost(party, playing, tv)
                    else WatchPartyDialog(party, party.state.value.copy(current = roster), playing, tv)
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
