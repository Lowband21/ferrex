package com.ferrex.android.core.playback.service

import android.content.Context
import android.content.Intent
import android.os.Looper
import android.os.Handler
import com.ferrex.android.core.playback.*
import com.ferrex.connectivity.FilmPlaybackHandle
import kotlinx.coroutines.flow.combine
import okhttp3.OkHttpClient

/** One process handle shared by Activity attachments, receiver transport and the service. */
internal object PlaybackServiceConnection {
    var isForeground: Boolean = false
        internal set
    private var appContext: Context? = null
    @Volatile private var dependencies: PlaybackSessionDependencies? = null
    @Volatile private var retained: PlaybackSessionHost? = null

    fun get(context: Context, dependencies: PlaybackSessionDependencies, streaming: OkHttpClient): PlaybackSessionHost {
        check(Looper.myLooper() == Looper.getMainLooper())
        retained?.let {
            check(this.dependencies === dependencies) { "Playback host belongs to another process graph" }
            return it
        }
        val app = context.applicationContext
        appContext = app
        this.dependencies = dependencies
        val device = AndroidFilmDevice(app)
        val limits = DecoderLimits()
        return PlaybackSessionHost(
            bind = dependencies::bind,
            changes = combine(dependencies.sessions, dependencies.authorities) { session, authority -> session to authority },
            makePlayer = {
                Media3SessionPlayer(app, streaming.newBuilder().followRedirects(false).followSslRedirects(false).build())
            },
            serviceReady = false,
            clock = android.os.SystemClock::elapsedRealtime,
            openFilm = { route, before ->
                runCatching {
                    before?.next(route.targetMediaId)
                        ?: FilmOpening(FilmPlaybackHandle(route.targetMediaId), android.os.SystemClock::elapsedRealtime,
                            limits, app::prefersAudioDescription, device::describe)
                }.getOrNull()
            },
            allowed = MobileDataLimit(app).allowed,
            networks = networks(app),
            requestService = {
                try {
                    app.startService(Intent(app, FerrexPlaybackService::class.java)) != null
                } catch (_: IllegalStateException) {
                    false // Background-start denial must be surfaced by the caller; never fall back to Activity ownership.
                } catch (_: SecurityException) {
                    false
                }
            },
        ).also {
            it.storyConnection = dependencies::story
            it.excerpts = dependencies::excerpt
            it.login = dependencies::login
            it.makeExcerptPlayer = {
                Media3SessionPlayer(app, streaming.newBuilder().followRedirects(false).followSslRedirects(false).build(), excerpt = true)
            }
            retained = it
        }
    }

    fun current(): PlaybackSessionHost? = retained

    /** Foundation supplies its ONE service-retained controller, monotonic clock and actual local receiver identity. */
    fun bindCompanion(
        controller: com.ferrex.android.core.companion.CompanionController,
        nowMillis: () -> Long,
        isLocalDestination: (com.ferrex.android.core.companion.ReceiverKey) -> Boolean,
    ): Boolean {
        check(Looper.myLooper() == Looper.getMainLooper())
        val host = retained ?: return false
        host.bindCompanion(controller, nowMillis, isLocalDestination)
        return true
    }

    /** Revoke predicates synchronously, then dispose Android objects on their owning looper. */
    fun close() {
        dependencies?.close()
        val captured = retained
        if (Looper.myLooper() == Looper.getMainLooper()) dispose(captured)
        else Handler(Looper.getMainLooper()).post { dispose(captured) }
    }

    private fun dispose(captured: PlaybackSessionHost?) {
        if (retained !== captured) return
        MusicOutput.stop()
        captured?.close()
        retained = null
        dependencies = null
        appContext?.stopService(Intent(appContext, FerrexPlaybackService::class.java))
        appContext = null
    }
}
