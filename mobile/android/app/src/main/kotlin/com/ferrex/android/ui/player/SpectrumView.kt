package com.ferrex.android.ui.player

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import com.ferrex.android.core.playback.PlayingSpectrum
import com.ferrex.presentation.ffi.catalogSpectrum
import kotlinx.coroutines.*

@Composable
internal fun SpectrumView(meter: PlayingSpectrum, rendering: Boolean, modifier: Modifier) {
    var levels by remember(meter) { mutableStateOf(emptyList<Float>()) }
    var missing by remember(meter) { mutableStateOf(false) }
    DisposableEffect(meter, rendering) {
        meter.display(rendering)
        onDispose { meter.display(false) }
    }
    LaunchedEffect(meter, rendering) {
        missing = false
        var misses = 0
        while (rendering && isActive) {
            val next = withContext(Dispatchers.Default) {
                meter.window()?.let { (samples, rate) -> catalogSpectrum(samples, rate) }.orEmpty()
            }
            if (next.isEmpty()) {
                if (++misses > 45) { levels = emptyList(); missing = true }
            } else {
                missing = false
                misses = 0
                levels = next
            }
            delay(33)
        }
    }
    val accent = MaterialTheme.colorScheme.primary
    Box(modifier, contentAlignment = Alignment.Center) {
        when {
            missing -> Text("Spectrum unavailable for this audio output")
            levels.isEmpty() -> Text(if (rendering) "Waiting for audio…" else "Paused")
            else -> Canvas(Modifier.fillMaxSize().semantics { contentDescription = "Audio spectrum" }) {
                val step = size.width / levels.size
                levels.forEachIndexed { index, value ->
                    val height = size.height * (0.015f + 0.96f * value.coerceIn(0f, 1f))
                    drawRoundRect(accent, Offset((index + 0.12f) * step, size.height - height),
                        Size(step * 0.76f, height), CornerRadius(step * 0.24f))
                }
            }
        }
    }
}
