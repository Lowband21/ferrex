package com.ferrex.android.ui.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.image.ImageResolutionController
import com.ferrex.android.core.image.ImageResolutionControllerState
import com.ferrex.android.core.library.ServerCacheScope

class VisibleImageResolutionState internal constructor(
    internal val delivery: ImageDeliveryRetries?,
    val controllerState: ImageResolutionControllerState,
    val retryVisibleNow: () -> Unit,
) {
    val resolutions: Map<ImageRequestKey, ImageResolution> get() = controllerState.resolutions
    val resolving: Boolean get() = controllerState.resolving
    val scheduledRetryAtMillis: Long? get() = controllerState.scheduledRetryAtMillis
}

@Composable
fun rememberVisibleImageResolutionState(
    scope: ServerCacheScope,
    imageRepository: ImageRepository?,
    visibleKeys: Collection<ImageRequestKey>,
    maximumReadyEntries: Int = Int.MAX_VALUE,
): VisibleImageResolutionState {
    val controllerScope = rememberCoroutineScope()
    val controller = remember(scope, imageRepository, maximumReadyEntries) {
        imageRepository?.let { ImageResolutionController(it, controllerScope, maximumReadyEntries = maximumReadyEntries) }
    }
    val distinctKeys = visibleKeys.distinctBy { it.cacheKey }

    val delivery = remember(controller) {
        controller?.let { ImageDeliveryRetries(scope, it, controllerScope) }
    }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, controller) {
        // Registration on an already resumed screen delivers an initial ON_RESUME.
        // Only a real return should wake failed work.
        var paused = false
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE) paused = true
            if (event == Lifecycle.Event.ON_RESUME && paused) {
                paused = false
                delivery?.wake(restored = false)
                controller?.retryVisibleNow(restored = false)
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    DisposableEffect(controller) {
        onDispose {
            delivery?.close()
            controller?.close()
        }
    }

    // A renewed session can retain its disk namespace while changing admission epoch.
    LaunchedEffect(controller, scope, distinctKeys) {
        controller?.setVisibleImages(scope, distinctKeys)
    }

    val controllerState = if (controller != null) {
        key(controller) { controller.state.collectAsState().value }
    } else {
        ImageResolutionControllerState(
            scope = scope,
            visibleKeys = distinctKeys.toCollection(LinkedHashSet()),
        )
    }

    return VisibleImageResolutionState(
        controllerState = controllerState,
        delivery = delivery,
        retryVisibleNow = {
            delivery?.wake(restored = true)
            controller?.retryVisibleNow()
        },
    )
}
