package com.ferrex.android.ui.companion

import android.app.Application
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.companion.*
import java.time.Duration
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Real production Play sheet: recovery clicks must keep unknown effects on their original ID. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneOperationRecoveryTest {
    private val authority = CompanionAuthority("https://fixture.test", "account", "login")
    private val selection = CompanionSelection(authority, CompanionTarget(ReceiverKey("device", "incarnation"),
        "Living room", CompanionPlatform.AndroidTv, 10_000), "grant", 1, 10_000, emptySet())
    private val operation = CompanionOperation("original-play", authority, 1, selection, null, 1, 1, 1,
        CompanionCommand.PlayItem(CompanionStartTarget.Movie("fixture-media", CompanionStartIntent.Resume), Placement.Now), null, 1)

    @Test fun readFailureHasRefreshWithoutInventingAPlaybackOperationOrReplayingAnything() {
        var refreshed = false
        render(null, check = { assertNull(it); refreshed = true }, choose = { error("Read recovery is not device replacement") },
            place = { error("Read recovery must never submit playback") }, readOnlyProblem = companionProblem("receiver_read_failed")) { nodes ->
            assertTrue(nodes.any { it.text().contains("Couldn't check playback") })
            assertFalse(nodes.any { it.text() in setOf("Sending", "Waiting for destination", "Request rejected") })
            nodes.single { it.text() == "Refresh playback" && it.config.getOrNull(SemanticsActions.OnClick) != null }
                .config[SemanticsActions.OnClick].action!!.invoke()
            assertTrue(refreshed)
        }
    }

    @Test fun uncertainEffectsKeepOriginalReadbackEvenForAKnownReadFailureReason() {
        val problem = companionProblem("receiver_read_failed", uncertain = true)
        assertEquals(CompanionRecoveryAction.CheckOriginal, problem.recovery)
        assertEquals("receiver_read_failed", problem.reasonCode)
    }

    @Test fun originalPlaySheetShowsTypedReasonAndReconcilesTheOriginalRequest() {
        var checked: String? = null
        var issued = false
        render(CompanionPendingOperation(operation, CompanionOperationStatus.Unknown,
            failure = CompanionProblem(CompanionProblemKind.DestinationStartUnknown, CompanionRecoveryAction.CheckOriginal)),
            check = { checked = it }, choose = {}, place = { issued = true }) { nodes ->
            assertTrue(nodes.any { it.text().contains("Destination start unconfirmed") })
            assertTrue(nodes.single { it.text() == "Check status" && it.config.getOrNull(SemanticsActions.OnClick) != null }
                .config[SemanticsActions.OnClick].action!!.invoke())
            assertEquals("original-play", checked)
            assertFalse(issued)
        }
    }

    @Test fun rejectedPlaySheetOffersDeviceSelectionAndNeverRepeatsTheFailedPlay() {
        var choose = false
        var issued = false
        render(CompanionPendingOperation(operation, CompanionOperationStatus.Rejected,
            failure = CompanionProblem(CompanionProblemKind.NotSupported, CompanionRecoveryAction.ChooseDevice)),
            check = { error("Device recovery must open the chooser") }, choose = { choose = true }, place = { issued = true }) { nodes ->
            assertTrue(nodes.any { it.text().contains("This action is unavailable") })
            nodes.single { it.text() == "Choose device" && it.config.getOrNull(SemanticsActions.OnClick) != null }
                .config[SemanticsActions.OnClick].action!!.invoke()
            assertTrue(choose)
            assertFalse(issued)
        }
    }

    @Test fun unresolvedPreviousPlaybackOffersConsentWithoutRepeatingOrCheckingItsHistoricalOperation() {
        val pending = CompanionPendingOperation(operation, CompanionOperationStatus.Rejected,
            failure = CompanionProblem(CompanionProblemKind.PreviousPlaybackUnresolved, CompanionRecoveryAction.StartSeparately))
        var consent: CompanionPendingOperation? = null
        render(pending, check = { error("Consent must not poll an older operation") }, choose = {},
            place = { error("The rejected Play must not be reissued") }, separate = { consent = it }) { nodes ->
            assertTrue(nodes.any { it.text().contains("may still be playing") })
            nodes.single { it.text() == "Start separately…" && it.config.getOrNull(SemanticsActions.OnClick) != null }
                .config[SemanticsActions.OnClick].action!!.invoke()
            assertSame(pending, consent)
        }
    }

    @Test fun bareBusyExplainsTheReservationAndRefreshesWithoutPollingAnInventedBlockerOrRepeatingPlay() {
        var refreshed = false
        render(CompanionPendingOperation(operation, CompanionOperationStatus.Rejected,
            failure = CompanionProblem(CompanionProblemKind.ReceiverBusy, CompanionRecoveryAction.Refresh, "receiver_busy")),
            check = { assertNull(it); refreshed = true }, choose = { error("Busy is not replacement consent") },
            place = { error("Refresh must not repeat Play") }) { nodes ->
            assertTrue(nodes.any { it.text().contains("still resolving another playback request") })
            assertFalse(nodes.any { it.text().contains("request was rejected: receiver busy") })
            nodes.single { it.text() == "Refresh playback" && it.config.getOrNull(SemanticsActions.OnClick) != null }
                .config[SemanticsActions.OnClick].action!!.invoke()
            assertTrue(refreshed)
        }
    }

    @Test fun playResultRetainsOriginalDestinationAndReadsOriginalRequestAfterReceiverRestart() {
        val target = selection.target.copy(label = "Desktop", platform = CompanionPlatform.Iced,
            capabilities = setOf(CompanionCapability.PlayNow))
        val submitted = mutableListOf<CompanionOperation>()
        val reads = mutableListOf<String>()
        val owner = CompanionController(object : CompanionOperationTransport {
            override fun submit(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
                submitted += operation
                complete(CompanionReceipt(operation.id, CompanionOperationStatus.Accepted, 1))
            }
            override fun readback(operation: CompanionOperation, complete: (CompanionReceipt) -> Unit) {
                reads += operation.id
                complete(if (reads.size == 1) CompanionReceipt(operation.id, CompanionOperationStatus.Unknown, 2,
                    failure = CompanionProblem(CompanionProblemKind.Unconfirmed, CompanionRecoveryAction.CheckOriginal))
                else CompanionReceipt(operation.id, CompanionOperationStatus.Superseded, 3,
                    failure = CompanionProblem(CompanionProblemKind.Unclassified, CompanionRecoveryAction.Refresh)))
            }
        }, { 100L }, { "original-play" })
        owner.bindAuthority(authority)
        fun observed(receiver: CompanionTarget) = CompanionObservation(receiver.key, 1, null, 0, 0, null, "",
            status = CompanionPlaybackStatus.Idle, positionMillis = null, durationMillis = null,
            observedAtMillis = 100, freshUntilMillis = 10_000, capabilities = receiver.capabilities,
            queueRevision = 1, contextKind = CompanionContextKind.OrdinaryMovie)
        owner.publishLive(listOf(target), target, "connection-one", observed(target))
        owner.request(operation.command)
        val original = submitted.single()
        val replacement = target.copy(key = target.key.copy(incarnation = "new-process"))
        owner.publishLive(listOf(replacement), replacement, "connection-two", observed(replacement))
        assertNull(owner.state.value.operation)
        val retained = owner.state.value.retainedPlayResult(original.id)!!
        assertEquals(original, retained.operation)
        render(retained, receiverChanged = true, check = { id ->
            assertEquals(original.id, id); assertTrue(owner.readback(id))
        }, choose = {}, place = { error("A retained result cannot issue playback") }) { nodes ->
            assertTrue(nodes.any { it.text() == "Play on Desktop" })
            assertTrue(nodes.any { it.text() == "Previous request awaiting confirmation" })
            nodes.single { it.text() == "Check status" && it.config.getOrNull(SemanticsActions.OnClick) != null }
                .config[SemanticsActions.OnClick].action!!.invoke()
        }
        val unconfirmed = owner.state.value.retainedPlayResult(original.id)!!
        render(unconfirmed, receiverChanged = true, check = { id -> assertTrue(owner.readback(id!!)) }, choose = {},
            place = { error("An uncertain result cannot replay playback") }) { nodes ->
            assertTrue(nodes.any { it.text() == "Previous playback outcome unconfirmed" })
            assertFalse(nodes.any { it.text() == "Checking previous request" || it.text().startsWith("Playback is unconfirmed.") })
            assertEquals(1, nodes.count { it.text().contains("The device selection changed.") })
            nodes.single { it.text() == "Check status" && it.config.getOrNull(SemanticsActions.OnClick) != null }
                .config[SemanticsActions.OnClick].action!!.invoke()
        }
        val retired = owner.state.value.retainedPlayResult(original.id)!!
        assertEquals(CompanionOperationStatus.Superseded, retired.status)
        assertNull(owner.state.value.operation)
        render(retired, receiverChanged = true, check = { error("Terminal history is not another request") },
            choose = {}, place = { error("Retirement must never replay the original playback") }) { nodes ->
            assertTrue(nodes.any { it.text() == "Play on Desktop" })
            assertTrue(nodes.any { it.text() == "Request no longer active" })
            assertTrue(nodes.any { it.text().contains("outcome was not confirmed") && it.text().contains("not retried") })
            assertFalse(nodes.any { it.text().contains("request was rejected") || it.text() == "Updated" })
        }
        assertEquals(listOf(original.id, original.id), reads)
        assertEquals(1, submitted.size)
        assertNull(owner.state.value.copy(authority = authority.copy(accountId = "other-account")).retainedPlayResult(original.id))
        assertNull(owner.state.value.retainedPlayResult("another-result"))
    }

    @Test fun observedStartsAndQueueAdditionsShowTheirSpecificConfirmedResult() {
        for ((placement, message) in listOf(Placement.Now to "Playback started on Living room", Placement.Next to "Added to queue on Living room")) {
            val pending = CompanionPendingOperation(operation.copy(command = (operation.command as CompanionCommand.PlayItem).copy(placement = placement)),
                CompanionOperationStatus.Observed)
            render(pending, check = { error("An observed result does not need another operation") }, choose = {},
                place = { error("A confirmed result cannot repeat playback") }) { nodes ->
                assertTrue(nodes.any { it.text() == message })
                assertFalse(nodes.any { it.text() == "Updated" })
            }
        }
    }

    private fun render(pending: CompanionPendingOperation?, check: (String?) -> Unit, choose: () -> Unit,
        place: () -> Unit, separate: (CompanionPendingOperation) -> Unit = {}, receiverChanged: Boolean = false,
        readOnlyProblem: CompanionProblem? = null, inspect: (List<SemanticsNode>) -> Unit) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.setContent {
            if (readOnlyProblem != null) CompanionTheme { CompanionOperationNotice(null, null, check, readOnlyProblem, choose) }
            else PhonePlayChoiceSheet(null, pending, false, false, { _, _ -> place() }, check, {}, choose, separate, receiverChanged)
        }
        controller.visible()
        try {
            repeat(8) {
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(64))
                val root = activity.window.decorView
                root.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY))
                root.layout(0, 0, 1080, 2400)
            }
            fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
                (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
            fun nodes(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::nodes)
            val globalClass = Class.forName("android.view.WindowManagerGlobal")
            val global = globalClass.getMethod("getInstance").invoke(null)
            @Suppress("UNCHECKED_CAST")
            val windows = globalClass.getDeclaredField("mViews").apply { isAccessible = true }.get(global) as List<View>
            val owners = windows.flatMap(::views).mapNotNull { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.let { it.invoke(view) as? SemanticsOwner }
            }
            inspect(owners.flatMap { nodes(it.rootSemanticsNode) })
        } finally { controller.pause().stop().destroy() }
    }
    private fun SemanticsNode.text() = config.getOrNull(SemanticsProperties.Text)?.joinToString(" ") { it.text }.orEmpty()
}
