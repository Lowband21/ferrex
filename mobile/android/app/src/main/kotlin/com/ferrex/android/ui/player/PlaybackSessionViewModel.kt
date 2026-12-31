package com.ferrex.android.ui.player

import android.content.Context
import androidx.lifecycle.ViewModel
import androidx.media3.common.Player
import com.ferrex.android.core.playback.*
import com.ferrex.android.core.playback.service.PlaybackServiceConnection
import com.ferrex.connectivity.FilmQuality
import okhttp3.OkHttpClient

/** Read-only screen lifetime around the service-owned runtime. */
class PlaybackSessionViewModel internal constructor(internal val host: PlaybackSessionHost) : ViewModel() {
    internal constructor(context: Context, dependencies: PlaybackSessionDependencies, streaming: OkHttpClient) :
        this(PlaybackServiceConnection.get(context, dependencies, streaming))

    val activeRoute get() = host.activeRoute
    internal val presentationVisit get() = host.presentationVisit.takeUnless { host.remoteControlSelected }
    /** A title has ended and its player is gone, but the viewer is still where it was. */
    internal val resting get() = host.cut.resting && !host.remoteControlSelected
    val returnSurface get() = host.returnSurface
    val launchId get() = host.launchId
    val state get() = host.state
    val feedback get() = host.feedback
    val bufferedPositionMs get() = host.bufferedPositionMs
    val audioWarning get() = host.audioWarning
    val controlProblem get() = host.controlProblem
    internal val note get() = host.note
    internal fun film() = host.film()
    internal fun chooseQuality(quality: FilmQuality) = host.chooseQuality(quality)
    internal fun pickSource(file: String) = host.pickSource(file)
    val updates get() = host.updates
    val queue get() = host.queue
    internal val queueReturnRequest get() = host.queueReturnRequest
    internal fun queueWindow(offset: Int) = host.queueBinding?.window(offset)
    internal fun queueJump(key: String, expectedPlayer: Player?) = (expectedPlayer as? FencedPlaybackPlayer)?.jumpToQueue(key) == true
    val player: Player? get() = host.screenPlayer

    fun launch(route: PlaybackRouteContract, caller: PlaybackReturnSurface? = null, expectedSessionKey: String? = null) =
        host.launch(route, caller, expectedSessionKey)
    fun retry(id: Long) = host.retry(id)
    fun attach(id: Long) = host.attach(id)
    fun detach(token: Long) = host.detach(token)
    internal fun attached(token: Long) = host.attached(token)
    internal fun surfaceCurrent(attachment: Long?, player: Player): () -> Boolean {
        val generation = host.nativeGeneration
        val intent = host.localMutationSequence
        val controls = host.controlGeneration
        return { attachment?.let(host::attached) == true && host.screenPlayer === player &&
            host.nativeGeneration == generation && host.localMutationSequence == intent && host.controlGeneration == controls }
    }
    fun finish(id: Long = launchId, authorized: Boolean = true) = host.finish(id, authorized)
    internal fun exitToCaller(id: Long, onBack: () -> Unit) {
        if (launchId != id || presentationVisit == null) return
        onBack()
        // Cold restore can render before navigation admits its player layer.
        if (presentationVisit != null && launchId == id) finish(id)
    }
    // onCleared deliberately does not dispose the service or its progress writer.
}

/** TV playback caller only; never a saved executable route. */
enum class PlaybackReturnSurface { Home, Search, Collections, Movies, Series }
