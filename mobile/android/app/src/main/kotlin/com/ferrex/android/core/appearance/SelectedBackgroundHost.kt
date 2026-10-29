package com.ferrex.android.core.appearance

import android.graphics.Bitmap
import android.util.Log
import com.ferrex.android.BuildConfig
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import com.ferrex.android.core.diagnostics.FerrexDiagnosticsApplication
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/** Scoped only to eligible browsing roots; other surfaces keep their own backgrounds. */
internal val LocalSelectedBackground = staticCompositionLocalOf { false }

/**
 * A read-only view of the Application-owned published handle. Route, viewport and
 * configuration changes never start a worker, generate pixels or mutate preferences.
 * Keep the handle/Bitmap alive through Compose; the adapter owns retirement.
 */
@Composable
internal fun SelectedBackgroundHost(
    enabled: Boolean,
    modifier: Modifier = Modifier,
    content: @Composable BoxScope.() -> Unit,
) {
    Box(modifier.fillMaxSize()) {
        if (enabled) {
            val application = LocalContext.current.applicationContext as FerrexDiagnosticsApplication
            val repository = remember(application) { application.backgroundRepository }
            if (BuildConfig.DEBUG) LaunchedEffect(repository) {
                repository.state.map { state ->
                    "owner=${System.identityHashCode(repository)} initialized=${state.initialized} hue=${state.hue} " +
                        "image=${state.selectedImage?.identity} rendered=${state.selectedRenderedHue} fallback=${state.selectedFallback} " +
                        "selection=${state.selected?.selectionRevision} save=${state.patternSave?.status} issue=${state.issue}"
                }.distinctUntilChanged().collect {
                    Log.d("FerrexBackgroundHost", it)
                    // Bounded debug observation only; never a preference, publisher or restore input.
                    withContext(Dispatchers.IO) {
                        val snapshot = repository.state.value
                        val record = buildJsonObject {
                            put("schema", 1)
                            put("observed_at_millis", System.currentTimeMillis())
                            put("pid", android.os.Process.myPid())
                            put("owner", System.identityHashCode(repository))
                            put("initialized", snapshot.initialized)
                            put("initialization_retry_available", snapshot.initializationRetryAvailable)
                            put("hue", snapshot.hue)
                            put("image_identity", snapshot.selectedImage?.identity?.let(::JsonPrimitive) ?: JsonNull)
                            put("rendered_hue", snapshot.selectedRenderedHue?.let(::JsonPrimitive) ?: JsonNull)
                            put("selected_fallback", snapshot.selectedFallback)
                            put("selection_revision", snapshot.selected?.selectionRevision?.let(::JsonPrimitive) ?: JsonNull)
                            put("pattern_save", snapshot.patternSave?.status?.name?.let(::JsonPrimitive) ?: JsonNull)
                            put("issue", snapshot.issue?.take(1024)?.let(::JsonPrimitive) ?: JsonNull)
                        }.toString()
                        runCatching {
                            val target = application.cacheDir.toPath().resolve("selected-background-qa-state.json")
                            val temporary = target.resolveSibling("selected-background-qa-state.json.next")
                            Files.write(temporary, record.toByteArray(Charsets.UTF_8))
                            Files.move(temporary, target, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
                        }.onFailure { failure -> Log.w("FerrexBackgroundHost", "Could not record debug publication state", failure) }
                    }
                }
            }
            val displayed = remember(repository) { repository.state.map { it.selectedImage }.distinctUntilChanged() }
            val initialImage = remember(repository) { repository.state.value.selectedImage }
            val handle by displayed.collectAsState(initial = initialImage)
            // This opaque base is visible only before the worker publishes its verified
            // saved image/fallback. The saved material already includes its ink blend.
            Box(Modifier.matchParentSize().background(Color(0xFF0A1117)))
            handle?.let { published ->
                val bitmap = remember(published) { (published.image as Bitmap).asImageBitmap() }
                Image(
                    bitmap = bitmap,
                    contentDescription = null,
                    modifier = Modifier.matchParentSize().clipToBounds(),
                    alignment = Alignment.Center,
                    contentScale = ContentScale.Crop,
                    alpha = 1f,
                )
            }
        }
        CompositionLocalProvider(LocalSelectedBackground provides enabled) { content() }
    }
}
