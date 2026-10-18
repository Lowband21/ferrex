package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.runtime.saveable.SaverScope
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
class TvAccountFocusSaverTest {
    private val saveScope = object : SaverScope {
        override fun canBeSaved(value: Any): Boolean = value is String
    }

    private fun recreate(focus: TvFocusRestorer): TvFocusRestorer {
        val saved = with(TvAccountFocusSaver) { saveScope.save(focus) }
        return requireNotNull(TvAccountFocusSaver.restore(requireNotNull(saved)))
    }

    @Test
    fun accountOpenerAndToolsSelectionSurviveRestorerRecreation() {
        val original = TvFocusRestorer("account-server")
        original.record("account-actions", "tools")
        original.record("connection-tools", "reset")
        original.record("account-actions", "tools")

        val restored = recreate(original)

        assertNotSame(original, restored)
        assertEquals("tools", restored.restoreItem("account-actions", listOf("diagnostics", "tools", "back"), "diagnostics"))
        assertEquals("reset", restored.restoreItem("connection-tools", listOf("retry-connection", "reset", "back"), "retry-connection"))
        assertEquals(original.state.lastTarget("account-server"), restored.state.lastTarget("account-server"))
    }

    @Test
    fun restoredHistoryUsesCurrentAvailabilityWithoutDiscardingTheOtherPage() {
        val original = TvFocusRestorer("account-server")
        original.record("account-actions", "tools")
        original.record("connection-tools", "reset")

        val restored = recreate(original)

        assertEquals("retry-connection", restored.restoreItem("connection-tools", listOf("retry-connection", "back"), "retry-connection"))
        assertEquals("tools", restored.restoreItem("account-actions", listOf("diagnostics", "tools", "back"), "diagnostics"))
    }
}
