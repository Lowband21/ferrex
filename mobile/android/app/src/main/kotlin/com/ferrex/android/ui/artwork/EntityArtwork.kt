package com.ferrex.android.ui.artwork

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.ScaleFactor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import coil.compose.AsyncImage
import coil.request.ImageRequest
import com.ferrex.android.core.artwork.*
import com.ferrex.android.core.image.*
import com.ferrex.android.ui.components.FerrexAsyncImage
import com.ferrex.android.ui.components.FerrexMissingArtPlaceholder
import com.ferrex.android.ui.theme.FerrexDesignTokens
import kotlin.math.max
import kotlin.math.roundToInt

@Composable internal fun EntityArtwork(entity: ArtworkEntity, title: String, modifier: Modifier = Modifier,
    slot: ArtworkSlot = ArtworkSlot.Backdrop, fallback: ArtworkPresentation? = null,
    missing: (@Composable () -> Unit)? = null) {
    val ui = LocalArtworkUi.current
    val state = ui?.controller?.state?.collectAsState()?.value
    LaunchedEffect(ui?.controller, entity, state?.supported) { ui?.controller?.refresh(entity) }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, ui?.controller, entity) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            if(event == androidx.lifecycle.Lifecycle.Event.ON_RESUME) ui?.controller?.refresh(entity)
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    val presentation = state?.presentations?.get(entity) ?: fallback
    val source = presentation?.imageSource(slot)
    if (source == null && missing != null) {
        missing()
    } else if (source == null && entity.kind == "channel") {
        ChannelCover(title, modifier)
    } else ArtworkImage(source?.variant, source?.sourceSlot ?: slot, title, modifier, compactStatus = true,
        channelCover = entity.kind == "channel")
}

@Composable internal fun ArtworkImage(variant: ArtworkVariant?, slot: ArtworkSlot, title: String, modifier: Modifier = Modifier, localPath: String? = null,
    compactStatus: Boolean = false, sourceKey: ImageRequestKey? = null, channelCover: Boolean = false) {
    val ui = LocalArtworkUi.current
    val context = LocalContext.current
    val state = ui?.controller?.state?.collectAsState()?.value
    val key = variant?.imageKey(slot, sourceKey, state?.sourceMetadataVersion)
    DisposableEffect(ui?.demand, key, localPath) {
        if(key != null && localPath == null && ui != null) ui.demand[key] = (ui.demand[key] ?: 0) + 1
        onDispose { if(key != null && ui != null) { val count = (ui.demand[key] ?: 1) - 1; if(count <= 0) ui.demand.remove(key) else ui.demand[key] = count } }
    }
    val resolution = key?.let { ui?.resolutions?.get(it) }
    val crop = variant?.crop ?: ArtworkCrop()
    Box(modifier.clip(RoundedCornerShape(4.dp)).background(com.ferrex.android.ui.theme.ModernBrowseTheme.DetailsAction), contentAlignment = Alignment.Center) {
        if(ui?.loader != null && (localPath != null || resolution is ImageResolution.Ready)) {
            val source = localPath?.let { java.io.File(it) } ?: (resolution as ImageResolution.Ready).url
            val request = remember(context, source) {
                // Coil 2.7's CrossfadePainter rescales with the load-time ContentScale.
                // Keep the normalized artwork crop in the single outer draw pass.
                ImageRequest.Builder(context).data(source).crossfade(false).build()
            }
            var failed by remember(request, ui.loader) { mutableStateOf(false) }
            AsyncImage(model = request,
                imageLoader = ui.loader, contentDescription = if (channelCover) null else title,
                modifier = Modifier.fillMaxSize(),
                onError = { failed = true }, onSuccess = { failed = false },
                contentScale = remember(crop) { ArtworkCropScale(crop) }, alignment = remember(crop) { ArtworkCropAlignment(crop) })
            if (channelCover && failed) ChannelCover(title, Modifier.fillMaxSize(), "Artwork unavailable")
        } else if (channelCover) {
            val loading = ui?.loader != null && key != null && (resolution == null || resolution is ImageResolution.Pending)
            ChannelCover(title, Modifier.fillMaxSize(), if (loading) "Loading artwork…" else "Artwork unavailable")
        } else if(ui?.loader != null && resolution != null) FerrexAsyncImage(resolution, ui.loader, title, Modifier.fillMaxSize(), category = key?.category ?: slot.category,
            placeholderRole = if (compactStatus) com.ferrex.android.ui.components.MediaArtPlaceholderRole.CompactStatus else com.ferrex.android.ui.components.MediaArtPlaceholderRole.Default)
        else if (variant != null) {
            val unavailableLabel = if (key != null && ui?.loader != null) "Loading artwork…" else "Artwork unavailable"
            Text(
                text = unavailableLabel,
                modifier = if (compactStatus) Modifier.fillMaxWidth().padding(FerrexDesignTokens.Space.Xs).semantics {
                    stateDescription = unavailableLabel
                    contentDescription = "$title. $unavailableLabel"
                } else Modifier,
                style = if (compactStatus) MaterialTheme.typography.bodySmall else MaterialTheme.typography.labelSmall,
                color = com.ferrex.android.ui.theme.ModernBrowseTheme.Muted,
                maxLines = if (compactStatus) 1 else Int.MAX_VALUE,
                overflow = if (compactStatus) TextOverflow.Ellipsis else TextOverflow.Clip,
                textAlign = if (compactStatus) TextAlign.Center else null,
            )
        } else FerrexMissingArtPlaceholder(
            label = "No artwork", modifier = Modifier.fillMaxSize(), contentDescription = "$title. No artwork")
    }
}
internal class ArtworkCropScale(private val crop: ArtworkCrop) : ContentScale {
    override fun computeScaleFactor(srcSize: Size, dstSize: Size): ScaleFactor {
        val factor = max(dstSize.width / (srcSize.width * crop.width / 10000f), dstSize.height / (srcSize.height * crop.height / 10000f))
        return ScaleFactor(factor, factor)
    }
}
internal class ArtworkCropAlignment(private val crop: ArtworkCrop) : Alignment {
    override fun align(size: IntSize, space: IntSize, layoutDirection: LayoutDirection) = IntOffset(
        ((space.width - size.width * crop.width / 10000f) / 2 - size.width * crop.x / 10000f).roundToInt(),
        ((space.height - size.height * crop.height / 10000f) / 2 - size.height * crop.y / 10000f).roundToInt())
}
@Composable internal fun EditArtworkButton(entity: ArtworkEntity, title: String, enabled: Boolean = true,
    openIfCurrent: ((() -> Unit) -> Unit)? = null) {
    val owner = LocalArtworkUi.current?.controller ?: return
    val state by owner.state.collectAsState()
    if(state.supported) Column {
        TextButton({
            val open = { owner.open(entity, title) }
            if (openIfCurrent == null) open() else openIfCurrent(open)
        }, enabled = enabled && !state.busy) { Text(if(state.busy && state.draft == null) "Opening artwork…" else "Artwork") }
        if(state.draft == null) state.message?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
    }
}
