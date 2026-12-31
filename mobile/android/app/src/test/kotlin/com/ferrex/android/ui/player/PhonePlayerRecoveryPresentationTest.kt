package com.ferrex.android.ui.player

import com.ferrex.android.core.playback.PlaybackFailure
import com.ferrex.android.core.playback.PlaybackFailureKind
import com.ferrex.android.core.playback.PlaybackRecoveryActions
import com.ferrex.connectivity.FilmSource
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [28])
class PhonePlayerRecoveryPresentationTest {
    @Test fun decoderFailuresOfferAnotherTryWithoutTechnicalDetails() {
        val failed = androidx.media3.common.PlaybackException("MediaCodecVideoRenderer technical details", null,
            androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_FAILED).toPlaybackFailure()
        assertEquals(PlaybackFailureKind.Decoder, failed.kind)
        assertTrue(failed.userRetryable)
        assertFalse(failed.autoRetryable)
        assertFalse(failed.message.contains("MediaCodec"))
        val reclaimed = androidx.media3.common.PlaybackException("goldfish resource details", null,
            androidx.media3.common.PlaybackException.ERROR_CODE_DECODING_RESOURCES_RECLAIMED).toPlaybackFailure()
        assertTrue(reclaimed.userRetryable)
        assertFalse(reclaimed.autoRetryable)
        assertTrue(reclaimed.message.contains("Try playback again"))
    }

    @Test
    fun loadingOverlayUsesFlatInlineTreatmentAndKeepsRecoveryActions() {
        val presentation = PhonePlaybackRecoveryPresenter.loading(
            message = "Preparing cached stream",
            diagnosticsAvailable = true,
        )

        assertEquals(PhonePlaybackPanelTreatment.InlineFlat, presentation.treatment)
        assertTrue(presentation.contentDescription.contains("Preparing cached stream"))
        assertEquals(
            listOf(
                "Back",
                "Change server",
                "Sign out",
                "Diagnostics / Export diagnostics",
            ),
            presentation.actions.map { it.label },
        )
    }

    @Test
    fun errorOverlayKeepsRetryRecoveryAndAuthCopyWithoutRoundedPanelContract() {
        val failure = PlaybackFailure(
            kind = PlaybackFailureKind.Unauthorized,
            message = "Playback authorization expired.",
            httpStatusCode = 401,
        )

        val presentation = PhonePlaybackRecoveryPresenter.error(
            failure = failure,
            actions = PlaybackRecoveryActions.forFailure(failure),
            diagnosticsAvailable = true,
        )

        assertEquals(PhonePlaybackPanelTreatment.InlineFlat, presentation.treatment)
        assertFalse("Numbers are for the log", presentation.supportingText.contains("401"))
        assertTrue(presentation.supportingText.contains("Change server and Sign out remain available"))
        assertTrue(presentation.actions.any { it.label == "Retry playback" })
        assertTrue(presentation.actions.any { it.label == "Change server" })
        assertTrue(presentation.actions.any { it.label == "Sign out" })
        assertTrue(presentation.actions.any { it.label == "Diagnostics / Export diagnostics" })
    }

    @Test
    fun whatIsOfferedComesFirstAndNamesWhoHasIt() {
        val sentence = "Nothing comes from Aunt Olive right now. Uncle Bob has it in 720p."
        val failure = PlaybackFailure(PlaybackFailureKind.Unavailable, sentence, httpStatusCode = 422, userRetryable = false)
        fun shown(name: String?) = PhonePlaybackRecoveryPresenter.error(failure, PlaybackRecoveryActions.forFailure(failure),
            diagnosticsAvailable = false, offer = name?.let { FilmSource(file = "b3", name = it, about = "720p") })

        assertEquals("Media unavailable. $sentence. Recovery actions: Play from Uncle Bob, Back", shown("Uncle Bob").contentDescription)
        assertEquals(listOf("Play from this server", "Back"), shown("This server").actions.map { it.label })
        assertEquals(listOf("Back"), shown(null).actions.map { it.label })
    }

    @Test
    fun diagnosticsActionIsOmittedWhenUnavailableButCoreRecoveryStaysVisible() {
        val failure = PlaybackFailure(
            kind = PlaybackFailureKind.Network,
            message = "Network unavailable.",
        )

        val presentation = PhonePlaybackRecoveryPresenter.error(
            failure = failure,
            actions = PlaybackRecoveryActions.forFailure(failure),
            diagnosticsAvailable = false,
        )

        assertFalse(presentation.actions.any { it.label == "Diagnostics / Export diagnostics" })
        assertTrue(presentation.actions.any { it.label == "Retry playback" })
        assertTrue(presentation.actions.any { it.label == "Back" })
        assertTrue(presentation.actions.any { it.label == "Change server" })
        assertTrue(presentation.actions.any { it.label == "Sign out" })
    }
}
