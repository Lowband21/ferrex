package com.ferrex.android.ui.handoff

import android.view.MotionEvent
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.motionEventSpy
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import com.ferrex.android.core.handoff.*

private class LiftCancellation { var cancelled = false }

/** Only use on a surface with an unambiguous selected work/session, not a whole poster grid. */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun Modifier.threeFingerLift(
    source: LiftRegion?,
    landings: List<LiftLanding>,
    enabled: Boolean,
    onFeedback: (LiftFeedback) -> Unit,
    onRelease: (String) -> Unit,
    cancellationKey: Any? = null,
): Modifier {
    val density = LocalDensity.current.density
    val latestFeedback = rememberUpdatedState(onFeedback)
    val latestRelease = rememberUpdatedState(onRelease)
    val cancellation = remember { LiftCancellation() }
    return this.motionEventSpy { if (it.actionMasked == MotionEvent.ACTION_CANCEL) cancellation.cancelled = true }
        .pointerInput(source, landings, enabled, density, cancellationKey) {
            if (!enabled || source == null) return@pointerInput
            awaitEachGesture {
                cancellation.cancelled = false
                val recognizer = ThreeFingerLiftRecognizer(source, landings, 12f * density, 80f * density)
                try {
                    do {
                        val event = awaitPointerEvent(PointerEventPass.Main)
                        val update = if (cancellation.cancelled) recognizer.cancel() else recognizer.frame(
                            LiftFrame(event.changes.firstOrNull()?.uptimeMillis ?: 0L,
                                event.changes.filter { it.pressed }.map { LiftPointer(it.id.value, LiftPoint(it.position.x, it.position.y)) },
                                event.changes.any { it.isConsumed }),
                        )
                        if (update.consume) event.changes.forEach { it.consume() }
                        latestFeedback.value(update.feedback)
                        update.releasedLanding?.let { latestRelease.value(it) }
                    } while (event.changes.any { it.pressed })
                } finally {
                    // Recomposition/navigation cancellation cannot commit an unfinished gesture.
                    if (recognizer.feedback.phase != LiftPhase.Released) latestFeedback.value(recognizer.cancel().feedback)
                }
            }
        }
}
