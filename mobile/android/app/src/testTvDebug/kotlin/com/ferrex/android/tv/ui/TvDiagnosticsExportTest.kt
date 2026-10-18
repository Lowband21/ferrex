package com.ferrex.android.tv.ui

import android.app.Application
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.saveable.SaverScope
import com.ferrex.android.core.diagnostics.DiagnosticsActionStatus
import com.ferrex.android.core.diagnostics.DiagnosticsExportShare
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28, 34])
class TvDiagnosticsExportTest {
    private val saveScope = object : SaverScope {
        override fun canBeSaved(value: Any): Boolean = value is String
    }

    private fun recreate(state: TvDiagnosticsExportState): TvDiagnosticsExportState {
        val saved = with(TvDiagnosticsExportSaver) { saveScope.save(state) }
        return requireNotNull(TvDiagnosticsExportSaver.restore(requireNotNull(saved)))
    }

    @Test
    fun activityResultLaunchRequiresAChoiceAndRetainsReadOnlyZipGrant() {
        val uri = Uri.parse("content://com.ferrex.android.tv.debug.diagnostics.fileprovider/exports/report.zip")
        val send = Intent(Intent.ACTION_SEND).apply {
            type = DiagnosticsExportShare.MIME_TYPE
            putExtra(Intent.EXTRA_STREAM, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            clipData = ClipData.newRawUri("report.zip", uri)
        }

        val launch = ActivityResultContracts.StartActivityForResult().createIntent(
            RuntimeEnvironment.getApplication(), tvDiagnosticsShareChooser(send),
        )
        @Suppress("DEPRECATION")
        val target = requireNotNull(launch.getParcelableExtra<Intent>(Intent.EXTRA_INTENT))

        assertEquals(Intent.ACTION_CHOOSER, launch.action)
        assertFalse(launch.getBooleanExtra(Intent.EXTRA_AUTO_LAUNCH_SINGLE_CHOICE, true))
        assertEquals(Intent.ACTION_SEND, target.action)
        assertEquals(DiagnosticsExportShare.MIME_TYPE, target.type)
        assertEquals(uri, target.clipData?.getItemAt(0)?.uri)
        assertEquals(uri, launch.clipData?.getItemAt(0)?.uri)
        assertTrue(launch.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)
        assertEquals(0, launch.flags and Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
        assertEquals(null, target.component)
    }

    @Test
    fun reportAndUnconfirmedOutcomeSurviveChooserRecreationAndReturn() {
        val requested = TvDiagnosticsExportState(TvDiagnosticsExportPhase.SharingRequested, "report.zip")

        val returned = recreate(requested).sharingReturned()
        val restored = recreate(returned)

        assertEquals(TvDiagnosticsExportPhase.SharingReturned, restored.phase)
        assertEquals("report.zip", restored.fileName)
        val feedback = (restored.status as DiagnosticsActionStatus.Success).message
        assertTrue(feedback.contains("Report saved on this TV: report.zip"))
        assertTrue(feedback.contains("Delivery is not confirmed"))
        assertFalse(feedback.contains("Choose an app"))
    }

    @Test
    fun recreatedPreparationDoesNotLeaveExportPermanentlyBusy() {
        val restored = recreate(TvDiagnosticsExportState(TvDiagnosticsExportPhase.Preparing))

        assertEquals(TvDiagnosticsExportPhase.Failed, restored.phase)
        assertTrue(restored.status is DiagnosticsActionStatus.Failure)
        assertEquals("", restored.fileName)
    }
}
