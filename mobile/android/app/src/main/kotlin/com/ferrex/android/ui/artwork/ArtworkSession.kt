package com.ferrex.android.ui.artwork

import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import android.content.Context
import android.util.AtomicFile
import androidx.compose.runtime.*
import androidx.compose.material3.MaterialTheme
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import coil.ImageLoader
import com.ferrex.android.core.artwork.*
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.image.*
import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import java.io.File
import java.security.MessageDigest

internal class ArtworkViewModel : ViewModel() {
    var controller: ArtworkController? = null
    private var ownerScope: CoroutineScope? = null
    private var transport: ArtworkTransport? = null
    private var current: () -> Boolean = { false }
    private var changed: (ArtworkEntity) -> Unit = {}
    fun bind(context: Context, authority: CollectionAuthority?, transport: ArtworkTransport?, current: () -> Boolean, changed: (ArtworkEntity) -> Unit): ArtworkController? {
        this.current = current; this.changed = changed
        if(controller?.authority != authority || this.transport !== transport) {
            controller?.close(); ownerScope?.cancel(); controller = null; this.transport = transport
            if(authority != null && transport != null) {
                val name = MessageDigest.getInstance("SHA-256").digest((authority.serverUrl + ":" + authority.userId).toByteArray()).joinToString("") { "%02x".format(it) }
                val file = AtomicFile(File(context.filesDir, "artwork/$name.json").also { it.parentFile?.mkdirs() })
                val journal = object : ArtworkJournal {
                    override fun load() = if(file.baseFile.exists()) artworkJson.decodeFromString<ArtworkDraft>(file.readFully().decodeToString()) else null
                    override fun save(draft: ArtworkDraft?) {
                        if(draft == null) { file.delete(); return }
                        val stream = file.startWrite()
                        try { stream.write(artworkJson.encodeToString(draft.forJournal()).toByteArray()); file.finishWrite(stream) }
                        catch(e: Exception) { file.failWrite(stream); throw e }
                    }
                }
                val child = CoroutineScope(viewModelScope.coroutineContext + SupervisorJob(viewModelScope.coroutineContext[Job]))
                ownerScope = child
                controller = ArtworkController(authority, transport, child, journal, { this.current() }, { this.changed(it) })
            }
        }
        return controller
    }
    override fun onCleared() { controller?.close(); ownerScope?.cancel() }
}

@Composable internal fun rememberArtworkController(authority: CollectionAuthority?, transport: ArtworkTransport?, current: () -> Boolean,
    changed: (ArtworkEntity) -> Unit): ArtworkController? {
    val owner: ArtworkViewModel = viewModel()
    return owner.bind(LocalContext.current.applicationContext, authority, transport, current, changed)
}
internal class ArtworkUi(val controller: ArtworkController?, val resolutions: Map<ImageRequestKey, ImageResolution>, val loader: ImageLoader?,
    val demand: MutableMap<ImageRequestKey, Int>)
internal val LocalArtworkUi = staticCompositionLocalOf<ArtworkUi?> { null }

/** Visible images join the existing manifest scheduler. No direct IID/public-CDN or additional loader. */
@Composable internal fun ArtworkHost(controller: ArtworkController?, resolutions: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?,
    demand: MutableMap<ImageRequestKey, Int>, remote: Boolean = false, content: @Composable () -> Unit) {
    val ui = remember(controller, resolutions, loader, demand) { ArtworkUi(controller, resolutions, loader, demand) }
    CompositionLocalProvider(LocalArtworkUi provides ui) {
        content()
        controller?.let { owner ->
            val state by owner.state.collectAsState()
            if (state.draft == null) state.message?.let {
                // Recovery can fail on startup before any editing is possible.
                FerrexFeedback("Artwork", it, if (state.supported) FeedbackKind.Alert else FeedbackKind.WarningToast)
            }
            state.draft?.let { draft ->
                ModernBrowseTypography {
                    MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(
                        primary = ModernBrowseTheme.Teal, onPrimary = ModernBrowseTheme.Canvas,
                        secondary = ModernBrowseTheme.Teal, onSecondary = ModernBrowseTheme.Canvas,
                        secondaryContainer = ModernBrowseTheme.DetailsAction, onSecondaryContainer = ModernBrowseTheme.Text,
                        surface = ModernBrowseTheme.Drawer, onSurface = ModernBrowseTheme.Text,
                        surfaceVariant = ModernBrowseTheme.DetailsAction, onSurfaceVariant = ModernBrowseTheme.Muted,
                    )) { ArtworkEditor(owner, state, draft, remote = remote) }
                }
            }
        }
    }
}
