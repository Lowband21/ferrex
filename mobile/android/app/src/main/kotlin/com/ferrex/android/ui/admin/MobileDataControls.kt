package com.ferrex.android.ui.admin

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.playback.MobileDataLimit
import com.ferrex.connectivity.filmDataLimits
import java.util.Locale

/** What playback on this phone may take of the viewer's mobile data. */
@Composable
internal fun MobileDataControls() {
    val context = LocalContext.current
    val limit = remember(context) { MobileDataLimit(context) }
    var chosen by remember(limit) { mutableStateOf(limit.read()) }
    @Composable fun choice(value: Long?, label: String) = TextButton(modifier = Modifier.fillMaxWidth(),
        onClick = { limit.write(value); chosen = value }) { Text(if (value == chosen) "$label · Selected" else label) }
    Column(Modifier.fillMaxWidth().padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("Mobile data", style = MaterialTheme.typography.titleMedium)
        Text("Videos play in their original quality. With a limit, your server makes those smaller that would take more.",
            style = MaterialTheme.typography.bodyMedium)
        choice(null, "No limit")
        for (one in remember { filmDataLimits() }) choice(one.bitsPerSecond.toLong(), dataLimitLabel(one.bitsPerSecond.toLong(), one.lines.toInt()))
    }
}

internal fun dataLimitLabel(bitsPerSecond: Long, lines: Int): String =
    String.format(Locale.getDefault(), "Up to %.1f GB an hour, for %dp", bitsPerSecond * 3_600 / 8e9, lines)
