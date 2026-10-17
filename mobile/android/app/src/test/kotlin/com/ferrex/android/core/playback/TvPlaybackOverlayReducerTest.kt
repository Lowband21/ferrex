package com.ferrex.android.core.playback

import org.junit.Assert.assertEquals
import org.junit.Test

class TvPlaybackOverlayReducerTest {
    @Test
    fun backExitsWithVisibleOrAutoHiddenControls() {
        for (visible in listOf(true, false)) {
            val state = TvPlaybackOverlayUiState(controlsVisible = visible, isPlaying = true)
            val (_, effect) = TvPlaybackOverlayReducer.reduce(state, TvPlaybackOverlayEvent.Back)
            assertEquals(TvPlaybackOverlayEffect.ExitPlayback, effect)
        }
    }

    @Test
    fun backAfterPickerDismissalStillExitsIfAutoHideRunsBetweenPresses() {
        val picker = TvPlaybackOverlayUiState(picker = TvTrackPickerKind.Audio, isPlaying = true)
        val (dismissed, firstEffect) = TvPlaybackOverlayReducer.reduce(picker, TvPlaybackOverlayEvent.Back)
        val (hidden, _) = TvPlaybackOverlayReducer.reduce(dismissed, TvPlaybackOverlayEvent.AutoHideTimeout)
        val (_, finalEffect) = TvPlaybackOverlayReducer.reduce(hidden, TvPlaybackOverlayEvent.Back)
        assertEquals(TvPlaybackOverlayEffect.RestoreSafeFocus, firstEffect)
        assertEquals(TvPlaybackOverlayEffect.ExitPlayback, finalEffect)
    }

    @Test
    fun hiddenDpadCenterAndSeekKeysProducePlaybackEffectsAndShowControls() {
        val hidden = TvPlaybackOverlayUiState(controlsVisible = false, isPlaying = true)

        val (centerState, centerEffect) = TvPlaybackOverlayReducer.reduce(hidden, TvPlaybackOverlayEvent.DpadCenter)
        val (leftState, leftEffect) = TvPlaybackOverlayReducer.reduce(hidden, TvPlaybackOverlayEvent.DpadLeft)
        val (rightState, rightEffect) = TvPlaybackOverlayReducer.reduce(hidden, TvPlaybackOverlayEvent.DpadRight)

        assertEquals(true, centerState.controlsVisible)
        assertEquals(TvPlaybackOverlayEffect.TogglePlayPause, centerEffect)
        assertEquals(true, leftState.controlsVisible)
        assertEquals(TvPlaybackOverlayEffect.SeekBackward, leftEffect)
        assertEquals(true, rightState.controlsVisible)
        assertEquals(TvPlaybackOverlayEffect.SeekForward, rightEffect)
    }

    @Test
    fun verticalDpadShowsControlsAndRestoresSafeFocus() {
        val hidden = TvPlaybackOverlayUiState(controlsVisible = false, isPlaying = true)

        val (shown, effect) = TvPlaybackOverlayReducer.reduce(hidden, TvPlaybackOverlayEvent.DpadVertical)

        assertEquals(true, shown.controlsVisible)
        assertEquals(TvPlaybackOverlayEffect.RestoreSafeFocus, effect)
    }

    @Test
    fun pickerBackAndSelectionClosePickerAndRestoreFocus() {
        val pickerOpen = TvPlaybackOverlayUiState(
            controlsVisible = true,
            picker = TvTrackPickerKind.Subtitles,
            isPlaying = true,
        )

        val (dismissed, dismissEffect) = TvPlaybackOverlayReducer.reduce(pickerOpen, TvPlaybackOverlayEvent.Back)
        val (selected, selectEffect) = TvPlaybackOverlayReducer.reduce(pickerOpen, TvPlaybackOverlayEvent.PickerSelected)

        assertEquals(null, dismissed.picker)
        assertEquals(true, dismissed.controlsVisible)
        assertEquals(TvPlaybackOverlayEffect.RestoreSafeFocus, dismissEffect)
        assertEquals(null, selected.picker)
        assertEquals(TvPlaybackOverlayEffect.RestoreSafeFocus, selectEffect)
    }

    @Test
    fun playbackStoppedKeepsControlsVisibleAndClosesPickerForRecovery() {
        val pickerOpen = TvPlaybackOverlayUiState(
            controlsVisible = true,
            picker = TvTrackPickerKind.Audio,
            isPlaying = true,
        )

        val (stopped, effect) = TvPlaybackOverlayReducer.reduce(pickerOpen, TvPlaybackOverlayEvent.PlaybackStopped)

        assertEquals(false, stopped.isPlaying)
        assertEquals(true, stopped.controlsVisible)
        assertEquals(null, stopped.picker)
        assertEquals(TvPlaybackOverlayEffect.RestoreSafeFocus, effect)
    }

    @Test
    fun autoHideOnlyRunsWhilePlayingAndNoPickerIsOpen() {
        val playing = TvPlaybackOverlayUiState(controlsVisible = true, isPlaying = true)
        val paused = TvPlaybackOverlayUiState(controlsVisible = true, isPlaying = false)
        val picker = TvPlaybackOverlayUiState(controlsVisible = true, picker = TvTrackPickerKind.Audio, isPlaying = true)

        val (hidden, _) = TvPlaybackOverlayReducer.reduce(playing, TvPlaybackOverlayEvent.AutoHideTimeout)
        val (pausedAfter, _) = TvPlaybackOverlayReducer.reduce(paused, TvPlaybackOverlayEvent.AutoHideTimeout)
        val (pickerAfter, _) = TvPlaybackOverlayReducer.reduce(picker, TvPlaybackOverlayEvent.AutoHideTimeout)

        assertEquals(false, hidden.controlsVisible)
        assertEquals(true, pausedAfter.controlsVisible)
        assertEquals(true, pickerAfter.controlsVisible)
        assertEquals(TvTrackPickerKind.Audio, pickerAfter.picker)
    }
}
