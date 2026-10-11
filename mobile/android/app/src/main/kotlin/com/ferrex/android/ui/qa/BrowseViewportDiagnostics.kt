package com.ferrex.android.ui.qa

import android.util.Log
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity

/** Read-only pixel/dp evidence without media, account, route or credential data. */
fun Modifier.browseViewportDiagnostics(surface: String): Modifier = composed {
    val density = LocalDensity.current
    val configuration = LocalConfiguration.current
    val insets = WindowInsets.safeDrawing
    val top = insets.getTop(density); val bottom = insets.getBottom(density)
    val left = insets.getLeft(density, androidx.compose.ui.unit.LayoutDirection.Ltr)
    val right = insets.getRight(density, androidx.compose.ui.unit.LayoutDirection.Ltr)
    LaunchedEffect(surface, density.density, density.fontScale, configuration.screenWidthDp, configuration.screenHeightDp, top, bottom, left, right) {
        Log.d("FerrexBrowseMetrics", "surface=$surface density=${density.density} fontScale=${density.fontScale} configDp=${configuration.screenWidthDp}x${configuration.screenHeightDp} safePx=$left,$top,$right,$bottom")
    }
    onSizeChanged { size ->
        Log.d("FerrexBrowseMetrics", "surface=$surface rootPx=${size.width}x${size.height} rootDp=${size.width/density.density}x${size.height/density.density}")
    }
}
