package com.ferrex.android.qa

import androidx.compose.ui.graphics.Color
import com.ferrex.android.ui.theme.FerrexDesignPreviewTokens
import com.ferrex.android.ui.theme.FerrexDesignTokens
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class DesignPreviewBundleTest {
    private fun bundle(
        revision: String = "study-001",
        platform: String = "android_mobile",
        color: String = "#44668880",
        spacing: String = "18.5",
    ) = """{
      "schema_version":1,"revision":"$revision","platform":"$platform",
      "source":{"kind":"repo","reference":"design/tokens.json","revision":"$revision"},
      "colors":{"color.accent":"$color"},
      "dimensions":{"space.md":$spacing,"poster.width":184},
      "numbers":{},"durations_ms":{"motion.focus":135},
      "font_families":{"font.family.ui":"Inter"}
    }"""

    @Test fun resolvedRgbaAndUnitsReachActualComponentTokensAndResetToDefaults() {
        val originalColor = FerrexDesignTokens.Palette.SignalCyan
        val originalSpace = FerrexDesignTokens.Space.Md
        val first = DesignPreviewBundle.decode(bundle(), "android_mobile")
        try {
            FerrexDesignPreviewTokens.values = first.values
            assertEquals(Color(0x80446688), FerrexDesignTokens.Palette.SignalCyan)
            assertEquals(18.5f, FerrexDesignTokens.Space.Md.value)
            assertEquals(135, FerrexDesignTokens.Motion.FocusMillis)
            FerrexDesignPreviewTokens.values = DesignPreviewBundle.decode(bundle(revision = "study-002", spacing = "23"), "android_mobile").values
            assertEquals(23f, FerrexDesignTokens.Space.Md.value)
            assertEquals(23f, FerrexDesignTokens.DenseLibraryGrid.tv.horizontalSpacing.value)
        } finally {
            FerrexDesignPreviewTokens.values = null
        }
        assertEquals(originalColor, FerrexDesignTokens.Palette.SignalCyan)
        assertEquals(originalSpace, FerrexDesignTokens.Space.Md)
    }

    @Test fun failedReloadKeepsLastGoodRevisionAndValues() {
        val good = DesignPreviewLoadState().reload(bundle(), "android_mobile")
        assertNull(good.error)
        for (invalid in listOf(bundle(color = "{color.unknown}"), bundle(spacing = "-1"), bundle(platform = "android_tv"), "{")) {
            val failed = good.reload(invalid, "android_mobile")
            assertNotNull(failed.error)
            assertSame(good.bundle, failed.bundle)
            assertEquals("study-001", failed.bundle?.revision)
        }
    }

    @Test fun invalidSchemaRevisionPrimitiveAndSizeAreRejected() {
        val examples = listOf(
            bundle().replace("schema_version\":1", "schema_version\":2"),
            bundle().replace("schema_version\":1", "schema_version\":\"1\""),
            bundle(revision = ""),
            bundle(spacing = "1e100"),
            bundle(spacing = "\"18\""),
            " ".repeat(DesignPreviewBundle.MAX_BYTES + 1),
        )
        examples.forEach { raw -> assertNotNull(DesignPreviewLoadState().reload(raw, "android_mobile").error) }
    }

    @Test fun revisionsCannotSilentlyChangeAppliedUnsupportedOrProvenancePayload() {
        val good = DesignPreviewLoadState().reload(bundle(), "android_mobile")
        assertNull(good.reload(bundle(), "android_mobile").error)
        for (changed in listOf(bundle(spacing = "24"), bundle().replace("Inter", "Noto Sans"), bundle().replace("design/tokens.json", "design/other.json"))) {
            val rejected = good.reload(changed, "android_mobile")
            assertSame(good.bundle, rejected.bundle)
            assertNotNull(rejected.error)
        }
        assertNull(good.reload(bundle(revision = "study-002", spacing = "24"), "android_mobile").error)
    }

    @Test fun wrongTypeMapsDuplicateNamesAndMissingProvenanceAreRejected() {
        val invalid = listOf(
            bundle().replace("\"space.md\":18.5", "\"color.accent\":18.5"),
            bundle().replace("\"numbers\":{}", "\"numbers\":{\"space.md\":18.5}"),
            bundle().replace("\"source\"", "\"missing_source\""),
        )
        invalid.forEach { assertNotNull(DesignPreviewLoadState().reload(it, "android_mobile").error) }
        assertEquals("design/tokens.json", DesignPreviewBundle.decode(bundle(), "android_mobile").source.reference)
    }

    @Test fun unsupportedFontDoesNotClaimNativeApplication() {
        val result = DesignPreviewBundle.decode(bundle(), "android_mobile")
        assertTrue("font.family.ui" in result.unsupportedKeys)
        assertTrue("font.family.ui" !in result.appliedKeys)
        assertTrue("color.accent" in result.appliedKeys)
    }
}
