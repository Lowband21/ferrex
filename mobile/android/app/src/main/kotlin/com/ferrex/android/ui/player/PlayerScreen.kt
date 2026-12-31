@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)


package com.ferrex.android.ui.player

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.focusable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsIgnoringVisibility
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.TrackGroup
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.common.TrackSelectionParameters
import androidx.media3.common.Tracks
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import com.ferrex.android.core.playback.FilmView
import com.ferrex.android.core.playback.PlaybackDiagnosticLog
import com.ferrex.android.core.playback.PlaybackFailure
import com.ferrex.android.core.playback.PlaybackFailureKind
import com.ferrex.android.core.playback.PlaybackFailureMapper
import com.ferrex.android.core.playback.PlaybackPlayerState
import com.ferrex.android.core.playback.PhonePlaybackOrientation
import com.ferrex.android.core.playback.PhonePlaybackOrientationPreference
import com.ferrex.android.core.playback.PhonePlaybackOrientationStore
import com.ferrex.android.core.playback.PlaybackOrientationRequest
import com.ferrex.android.core.playback.PlaybackRecoveryActions
import com.ferrex.android.core.playback.PlaybackSurfaceKind
import com.ferrex.android.core.playback.PlaybackTrackOption
import com.ferrex.android.core.playback.PlaybackTrackOptions
import com.ferrex.android.core.playback.PlaybackWindowPolicy
import com.ferrex.android.core.playback.PlaybackWindowPolicyDecision
import com.ferrex.android.core.playback.TvPlaybackOverlayEffect
import com.ferrex.android.core.playback.TvPlaybackOverlayEvent
import com.ferrex.android.core.playback.TvPlaybackOverlayReducer
import com.ferrex.android.core.playback.TvPlaybackOverlayUiState
import com.ferrex.android.core.playback.TvTrackPickerKind
import com.ferrex.android.core.playback.toPlaybackTrackGroupSnapshots
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.colors
import com.ferrex.android.ui.components.statusTone
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.player.cut.CutChipButton
import com.ferrex.android.ui.player.cut.CutLayer
import com.ferrex.android.ui.player.cut.WatchForCut
import com.ferrex.android.ui.player.cut.cutChip
import com.ferrex.android.ui.player.cut.cutInsets
import com.ferrex.android.ui.player.cut.cutSurface
import com.ferrex.android.ui.player.cut.press
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import com.ferrex.connectivity.FilmSource
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import com.ferrex.android.core.playback.PlaybackFeedback
import com.ferrex.android.core.playback.PlaybackFeedbackKind
import com.ferrex.android.core.playback.mediaFailure

private const val PLAYER_TAG = "PlayerScreen"
private const val TV_PLAYER_TAG = "TvPlayerOverlay"
private const val SEEK_BACK_MS = 10_000L
private const val SEEK_FORWARD_MS = 30_000L
private const val TV_AUTO_HIDE_MS = 5_000L
private const val PHONE_AUTO_HIDE_MS = 3_000

/** So far into an episode, one step back leads out of it. */
private const val CUT_LEFT_MS = 3_000L

private enum class AspectRatioMode(
    val label: String,
    @androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
    val resizeMode: Int,
) {
    @androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
    Fit("Fit", AspectRatioFrameLayout.RESIZE_MODE_FIT),

    @androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
    Fill("Fill", AspectRatioFrameLayout.RESIZE_MODE_FILL),

    @androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
    Zoom("Zoom", AspectRatioFrameLayout.RESIZE_MODE_ZOOM),
}

enum class PlayerChrome {
    Phone,
    Tv,
}

internal enum class PhonePlaybackPanelTreatment {
    InlineFlat,
}

internal data class PhonePlaybackRecoveryActionPresentation(
    val key: String,
    val label: String,
    val role: FerrexActionRole,
    val contentDescription: String,
)

internal data class PhonePlaybackRecoveryPresentation(
    val title: String,
    val supportingText: String,
    val tone: FerrexStatusTone,
    val actions: List<PhonePlaybackRecoveryActionPresentation>,
    val treatment: PhonePlaybackPanelTreatment = PhonePlaybackPanelTreatment.InlineFlat,
) {
    val testTag: String = FerrexQaTags.namespaced("phone", "player", "recovery", title)
    val contentDescription: String = buildString {
        append(title)
        append(". ")
        append(supportingText)
        if (actions.isNotEmpty()) {
            append(". Recovery actions: ")
            append(actions.joinToString(", ") { it.label })
        }
    }
}

internal object PhonePlaybackRecoveryPresenter {
    const val OfferKey = "offer"
    const val RetryKey = "retry"
    const val BackKey = "back"
    const val ChangeServerKey = "change-server"
    const val SignOutKey = "sign-out"
    const val DiagnosticsKey = "diagnostics"

    fun loading(message: String, diagnosticsAvailable: Boolean): PhonePlaybackRecoveryPresentation = PhonePlaybackRecoveryPresentation(
        title = "Preparing playback",
        supportingText = message,
        tone = FerrexStatusTone.Secondary,
        actions = listOfNotNull(
            action(
                key = BackKey,
                label = "Back",
                role = FerrexActionRole.Secondary,
                contentDescription = "Return to the previous screen while playback is loading",
            ),
            action(
                key = ChangeServerKey,
                label = "Change server",
                role = FerrexActionRole.Secondary,
                contentDescription = "Change Ferrex server while playback is loading",
            ),
            action(
                key = SignOutKey,
                label = "Sign out",
                role = FerrexActionRole.Secondary,
                contentDescription = "Sign out while playback is loading",
            ),
            action(
                key = DiagnosticsKey,
                label = "Diagnostics / Export diagnostics",
                role = FerrexActionRole.Secondary,
                contentDescription = "Open diagnostics while playback is loading",
            ).takeIf { diagnosticsAvailable },
        ),
    )

    fun error(
        failure: PlaybackFailure,
        actions: PlaybackRecoveryActions,
        diagnosticsAvailable: Boolean,
        offer: FilmSource? = null,
    ): PhonePlaybackRecoveryPresentation = PhonePlaybackRecoveryPresentation(
        title = failure.tvPanelTitle(),
        supportingText = buildString {
            append(failure.message)
            failure.httpStatusCode?.let { append("\nHTTP $it") }
            if (failure.isAuthFailure) {
                append("\nChange server and Sign out remain available if session recovery cannot refresh credentials.")
            }
        },
        tone = FerrexStatusTone.Error,
        actions = buildList {
            if (offer != null) {
                add(
                    action(
                        key = OfferKey,
                        label = offer.playLabel,
                        role = FerrexActionRole.Primary,
                        contentDescription = offer.playLabel,
                    ),
                )
            }
            if (actions.retry) {
                add(
                    action(
                        key = RetryKey,
                        label = "Retry playback",
                        role = FerrexActionRole.Retry,
                        contentDescription = "Retry playback after ${failure.kind}",
                    ),
                )
            }
            add(
                action(
                    key = BackKey,
                    label = "Back",
                    role = FerrexActionRole.Secondary,
                    contentDescription = "Return to the previous screen after playback failed",
                ),
            )
            if (actions.changeServer && failure.accountRecoveryRelevant()) {
                add(
                    action(
                        key = ChangeServerKey,
                        label = "Change server",
                        role = FerrexActionRole.Secondary,
                        contentDescription = "Change Ferrex server after playback failed",
                    ),
                )
            }
            if (actions.signOut && failure.accountRecoveryRelevant()) {
                add(
                    action(
                        key = SignOutKey,
                        label = "Sign out",
                        role = FerrexActionRole.Secondary,
                        contentDescription = "Sign out after playback failed",
                    ),
                )
            }
            if (actions.diagnostics && diagnosticsAvailable) {
                add(
                    action(
                        key = DiagnosticsKey,
                        label = "Diagnostics / Export diagnostics",
                        role = FerrexActionRole.Secondary,
                        contentDescription = "Open diagnostics after playback failed",
                    ),
                )
            }
        },
    )

    private fun action(
        key: String,
        label: String,
        role: FerrexActionRole,
        contentDescription: String,
    ): PhonePlaybackRecoveryActionPresentation = PhonePlaybackRecoveryActionPresentation(
        key = key,
        label = label,
        role = role,
        contentDescription = contentDescription,
    )
}

/**
 * TV supplies rendering only; this overlay retains attachment, input, pickers and effects.
 * Compose takes at most 18 parameters here. With one more everything compiles, and the app ends when a film opens.
 */
typealias TvPlayerControlsContent = @Composable (
    positionMs: Long, durationMs: Long, bufferedPositionMs: Long, isPlaying: Boolean, audioSummary: String, subtitleSummary: String,
    safeFocus: FocusRequester, onBack: () -> Unit, onSeekBack: () -> Unit, onPlayPause: () -> Unit,
    onSeekForward: () -> Unit, onAudio: () -> Unit, onSubtitle: () -> Unit,
    guardedAction: (() -> Unit) -> Unit, queue: FilmQueueActions, panels: FilmPanelActions,
) -> Unit

/** Leaves the film for another one of its queue. */
class FilmQueueActions(
    val queue: com.ferrex.presentation.core.Queue?, val previous: () -> Unit, val next: () -> Unit, val open: () -> Unit)

/** Opens what there is to choose or to know about the film. Null where there is nothing. */
class FilmPanelActions(
    val quality: (() -> Unit)?, val details: (() -> Unit)?,
    val story: (() -> Unit)? = null, val exchange: (() -> Unit)? = null,
    /** What [quality] opens, in words. */
    val choices: String = "Quality",
)

@Composable
fun PlayerScreen(
    session: PlaybackSessionViewModel,
    onBack: () -> Unit,
    onChangeServer: () -> Unit,
    onSignOut: () -> Unit,
    chrome: PlayerChrome = PlayerChrome.Phone,
    onOpenDiagnostics: (() -> Unit)? = null,
    tvControlsContent: TvPlayerControlsContent? = null,
    tvDialogVisible: Boolean = false,
    localDevices: (@Composable (current: () -> Boolean) -> Unit)? = null,
    placeReturn: StoryReturnAction? = null,
) {
    val visit = session.presentationVisit ?: return
    val picture = LocalPhonePictureInPicture.current.takeIf { chrome == PlayerChrome.Phone }
    val videoOnly = picture?.videoOnly == true
    val launchId = session.launchId
    val playerState by session.state.collectAsState()
    val channelStatus by session.host.channelStatus.collectAsState()
    // Keep one decision and one focus owner. Authentication recovery always
    // takes precedence over an old delivery's channel notification.
    val recovery = channelStatus?.takeIf { !videoOnly && it.problem != null &&
        playerState !is PlaybackPlayerState.SessionInvalidated }
    val feedback by session.feedback.collectAsState()
    val attachment = remember(session, launchId) { session.attach(launchId) }
    DisposableEffect(session, attachment) { onDispose { attachment?.let(session::detach) } }
    fun attachedAction(action: () -> Unit) { if (attachment?.let(session::attached) == true) action() }
    fun exitPlayback() {
        if (session.launchId == launchId && session.host.returnFromSeriesQueue()) return
        session.exitToCaller(launchId, onBack)
    }
    val cut = session.host.cut
    val context = LocalContext.current
    val activity = remember(context) { context.findActivity() }
    val orientationStore = remember(context, chrome) {
        if (chrome == PlayerChrome.Phone) PhonePlaybackOrientationStore(context) else null
    }
    // Device preference survives visits and process restarts. MainActivity handles configuration
    // changes without recreation; presentation changes never touch the retained player.
    var phoneOrientation by remember(visit, orientationStore) {
        mutableStateOf(orientationStore?.read() ?: PhonePlaybackOrientationPreference())
    }
    val phoneOrientationLocked = phoneOrientation.locked
    val windowPolicy = PlaybackWindowPolicy.forPlayback(
        surface = chrome.surfaceKind(),
        phoneOrientationLocked = phoneOrientationLocked,
        phoneLockedOrientation = phoneOrientation.orientation,
    )

    if (!videoOnly) PlaybackWindowPolicyEffect(windowPolicy, chrome)

    BackHandler(enabled = !videoOnly && (chrome == PlayerChrome.Phone || playerState !is PlaybackPlayerState.Ready)) {
        exitPlayback()

    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color.Black),
        contentAlignment = Alignment.Center,
    ) {
        when (val state = playerState) {
            PlaybackPlayerState.Idle -> if (!videoOnly && session.activeRoute == null && !cut.covers) {
                // An accepted next item is resolving its route. Retain only this UI visit,
                // orientation and exit action; no outgoing ticket/player is kept executable.
                CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
            }
            is PlaybackPlayerState.Loading -> if (!videoOnly && recovery == null && !cut.covers) PlaybackStatus(
                feedback = feedback.takeUnless { it.kind == PlaybackFeedbackKind.None }
                    ?: PlaybackFeedback(PlaybackFeedbackKind.Preparing, "Preparing playback", spinner = true),
                chrome = chrome, fullScreen = true, onBack = ::exitPlayback,
                onRetry = { session.retry(launchId) }, onSignOut = onSignOut,

            )
            is PlaybackPlayerState.Ready -> PlayerContent(
                session = session,
                attachment = attachment,
                chrome = chrome,
                windowPolicy = windowPolicy,
                phoneOrientationLocked = phoneOrientationLocked,
                onPhoneOrientationLockChange = { locked ->
                    val portrait = context.resources.configuration.orientation == Configuration.ORIENTATION_PORTRAIT
                    val rotation = activity?.windowManager?.defaultDisplay?.rotation ?: 0
                    phoneOrientation = phoneOrientation.withLock(locked, PhonePlaybackOrientation.fromDisplay(portrait, rotation))
                    orientationStore?.write(phoneOrientation)
                },
                onBack = ::exitPlayback,

                tvControlsContent = tvControlsContent,
                tvDialogVisible = tvDialogVisible,
                localDevices = localDevices,
                placeReturn = placeReturn,
            )
            is PlaybackPlayerState.Error -> if (!videoOnly && recovery == null && !cut.covers) PlaybackErrorPanel(
                failure = state.failure,
                actions = state.actions,
                chrome = chrome,
                offer = state.offer?.takeIf { isAlone(session) },
                onOffer = { file -> attachedAction { session.pickSource(file) } },
                onRetry = { attachedAction { session.retry(launchId) } },
                onBack = ::exitPlayback,
                onChangeServer = onChangeServer,
                onSignOut = onSignOut,

                onOpenDiagnostics = onOpenDiagnostics?.let { action -> { attachedAction(action) } },
            )
            is PlaybackPlayerState.SessionInvalidated -> if (!videoOnly && !cut.covers) PlaybackErrorPanel(
                failure = state.failure.copy(message = "Playback authorization could not be recovered. Sign in again to continue."),
                actions = PlaybackRecoveryActions.sessionInvalidated(),
                chrome = chrome,
                onRetry = { attachedAction { session.retry(launchId) } },
                onBack = ::exitPlayback,
                onChangeServer = onChangeServer,
                onSignOut = onSignOut,

                onOpenDiagnostics = onOpenDiagnostics?.let { action -> { attachedAction(action) } },
            )
        }
        if (recovery != null) {
            val error = playerState as? PlaybackPlayerState.Error
            val account = error?.failure?.accountRecoveryRelevant() == true
            ChannelPlayerChrome(session, recovery, ::exitPlayback, tv = chrome == PlayerChrome.Tv,
                onChangeServer = onChangeServer.takeIf { account && error?.actions?.changeServer == true },
                onSignOut = onSignOut.takeIf { account && error?.actions?.signOut == true },
                onDiagnostics = onOpenDiagnostics?.takeIf { error?.actions?.diagnostics == true }
                    ?.let { action -> { attachedAction(action) } })
        } else if (!videoOnly && playerState is PlaybackPlayerState.Ready && feedback.kind != PlaybackFeedbackKind.None && !cut.covers) {
            PlaybackStatus(feedback, chrome, onBack = ::exitPlayback, onRetry = { session.retry(launchId) }, onSignOut = onSignOut)
        }
        // Above whatever the player is at: the next episode can still be opening, stand still, or not be there at all.
        if (!videoOnly && cut.covers) CutLayer(cut, chrome == PlayerChrome.Tv,
            leave = { if (cut.ending?.about?.returnTarget == null || !session.host.leaveCut()) exitPlayback() },
            surfaceHeld = playerState is PlaybackPlayerState.Ready, insets = cutInsets(chrome == PlayerChrome.Tv))
    }
}

/** The same reducer state is rendered over the phone and TV picture without opening controls. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PlaybackStatus(feedback: PlaybackFeedback, chrome: PlayerChrome, fullScreen: Boolean = false,
    onBack: () -> Unit, onRetry: () -> Unit, onSignOut: () -> Unit) {
    val recoverableStall = !fullScreen && !feedback.panel && !feedback.retry && !feedback.signOut &&
        feedback.kind in setOf(PlaybackFeedbackKind.Buffering, PlaybackFeedbackKind.ConnectionProblem)
    if (recoverableStall) {
        // The phone's native spinner is centered over the picture. A brief text label is
        // independent of transport visibility and never opens an empty recovery surface.
        if (feedback.text.isBlank() && (chrome == PlayerChrome.Phone || !feedback.spinner)) return
        Box(Modifier.fillMaxSize(), contentAlignment = if (feedback.text.isBlank()) Alignment.Center else Alignment.TopCenter) {
            if (feedback.text.isBlank()) {
                CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
            } else {
                Surface(Modifier.padding(horizontal = 24.dp, vertical = 48.dp).widthIn(max = 640.dp),
                    color = MaterialTheme.colorScheme.surface.copy(alpha = .9f),
                    contentColor = MaterialTheme.colorScheme.onSurface,
                    shape = FerrexDesignTokens.Shapes.Button) {
                    Row(Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (chrome == PlayerChrome.Tv && feedback.spinner)
                            CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                        Text(feedback.text, style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.semantics { liveRegion = androidx.compose.ui.semantics.LiveRegionMode.Polite })
                    }
                }
            }
        }
        return
    }
    Box(Modifier.fillMaxSize(), contentAlignment = if (fullScreen) Alignment.Center else Alignment.TopCenter) {
        Surface(Modifier.padding(horizontal = 24.dp, vertical = 48.dp).widthIn(max = 640.dp),
            color = MaterialTheme.colorScheme.surface.copy(alpha = .96f), contentColor = MaterialTheme.colorScheme.onSurface,
            shape = FerrexDesignTokens.Shapes.Button) {
            Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (feedback.spinner && (chrome == PlayerChrome.Tv || feedback.kind != PlaybackFeedbackKind.Buffering))
                        CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                    Text(feedback.text, style = MaterialTheme.typography.bodyLarge,
                        modifier = Modifier.weight(1f).semantics { liveRegion = androidx.compose.ui.semantics.LiveRegionMode.Polite })
                }
                if (fullScreen || feedback.panel || feedback.retry || feedback.signOut) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (feedback.retry) Button(onClick = onRetry) { Text("Retry") }
                        Button(onClick = onBack) { Text("Back") }
                        if (feedback.signOut) Button(onClick = onSignOut) { Text("Sign out") }
                    }
                }
            }
        }

    }
}

@Composable
private fun PlaybackWindowPolicyEffect(policy: PlaybackWindowPolicyDecision, chrome: PlayerChrome) {
    val context = LocalContext.current
    val activity = remember(context) { context.findActivity() }
    val restoresOrientation = policy.orientationRequest != PlaybackOrientationRequest.None

    DisposableEffect(activity, policy.immersiveFullscreen, policy.transientSystemBarsBySwipe, restoresOrientation, chrome) {
        if (activity == null || !policy.immersiveFullscreen) {
            onDispose { }
        } else {
            val window = activity.window
            val previousOrientation = activity.requestedOrientation
            val previousShape = activity.resources.configuration.orientation
            val controller = WindowInsetsControllerCompat(window, window.decorView)
            WindowCompat.setDecorFitsSystemWindows(window, false)
            if (policy.transientSystemBarsBySwipe) {
                controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            }
            controller.hide(WindowInsetsCompat.Type.systemBars())

            onDispose {
                controller.show(WindowInsetsCompat.Type.systemBars())
                // Phone MainActivity owns edge-to-edge for the whole shell. TV retains its fitted host policy.
                WindowCompat.setDecorFitsSystemWindows(window, chrome == PlayerChrome.Tv)
                if (restoresOrientation) {
                    activity.restoreOrientation(previousOrientation, previousShape)
                }
            }
        }
    }

    LaunchedEffect(activity, policy.orientationRequest) {
        if (activity == null) return@LaunchedEffect
        when (policy.orientationRequest) {
            PlaybackOrientationRequest.LockedPortrait -> activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            PlaybackOrientationRequest.LockedLandscape -> activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            PlaybackOrientationRequest.LockedReversePortrait -> activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT
            PlaybackOrientationRequest.LockedReverseLandscape -> activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
            PlaybackOrientationRequest.UserControlled -> {
                activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_USER
            }
            PlaybackOrientationRequest.None -> Unit
        }
    }
}

/**
 * Hands the orientation back to what the shell requested before playback. With auto-rotate on,
 * Android keeps the current rotation until the sensor proposes another, so a phone held still
 * would stay in the player's landscape: the shape the shell had before playback is requested
 * once, then the shell's own request returns and auto-rotate takes over from there.
 */
private fun Activity.restoreOrientation(requested: Int, shape: Int) {
    val nudge = when (shape) {
        Configuration.ORIENTATION_PORTRAIT -> ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        Configuration.ORIENTATION_LANDSCAPE -> ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
        else -> null
    }
    if (nudge == null || resources.configuration.orientation == shape) {
        requestedOrientation = requested
        return
    }
    requestedOrientation = nudge
    val view = window.decorView
    var waited = 0L
    fun release() {
        // A new request (another player) since the nudge keeps its own orientation.
        if (isFinishing || isDestroyed || requestedOrientation != nudge) return
        if (resources.configuration.orientation == shape || waited >= ORIENTATION_NUDGE_MAX_MS) {
            requestedOrientation = requested
        } else {
            waited += ORIENTATION_NUDGE_POLL_MS
            view.postDelayed(::release, ORIENTATION_NUDGE_POLL_MS)
        }
    }
    view.postDelayed(::release, ORIENTATION_NUDGE_POLL_MS)
}

private const val ORIENTATION_NUDGE_POLL_MS = 50L
private const val ORIENTATION_NUDGE_MAX_MS = 2_000L

private fun PlayerChrome.surfaceKind(): PlaybackSurfaceKind = when (this) {
    PlayerChrome.Phone -> PlaybackSurfaceKind.Phone
    PlayerChrome.Tv -> PlaybackSurfaceKind.Tv
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

@Composable
private fun PlaybackLoading(
    message: String,
    chrome: PlayerChrome,
    onBack: () -> Unit,
    onChangeServer: () -> Unit,
    onSignOut: () -> Unit,
    onOpenDiagnostics: (() -> Unit)?,
) {
    if (chrome == PlayerChrome.Tv) {
        TvPlaybackActionPanel(
            title = "Preparing playback",
            supportingText = message,
            tone = FerrexStatusTone.Secondary,
            actions = buildList {
                add(
                    TvPlaybackPanelAction(
                        key = "back",
                        label = "Back",
                        role = FerrexActionRole.Secondary,
                        contentDescription = "Return to the previous screen while playback is loading",
                        onSelect = onBack,
                    ),
                )
                add(
                    TvPlaybackPanelAction(
                        key = "change-server",
                        label = "Change server",
                        role = FerrexActionRole.Secondary,
                        contentDescription = "Change Ferrex server while playback is loading",
                        onSelect = onChangeServer,
                    ),
                )
                add(
                    TvPlaybackPanelAction(
                        key = "sign-out",
                        label = "Sign out",
                        role = FerrexActionRole.Secondary,
                        contentDescription = "Sign out while playback is loading",
                        onSelect = onSignOut,
                    ),
                )
                onOpenDiagnostics?.let {
                    add(
                        TvPlaybackPanelAction(
                            key = "diagnostics",
                            label = "Diagnostics / Export diagnostics",
                            role = FerrexActionRole.Cache,
                            contentDescription = "Open diagnostics while playback is loading",
                            onSelect = it,
                        ),
                    )
                }
            },
            leading = {
                CircularProgressIndicator(
                    color = MaterialTheme.colorScheme.primary,
                    strokeWidth = FerrexDesignTokens.Focus.TvRestingBorder,
                )
            },
        )
        return
    }

    PhonePlaybackRecoveryContent(
        presentation = PhonePlaybackRecoveryPresenter.loading(
            message = message,
            diagnosticsAvailable = onOpenDiagnostics != null,
        ),
        leading = { CircularProgressIndicator() },
        onAction = { key ->
            when (key) {
                PhonePlaybackRecoveryPresenter.BackKey -> onBack()
                PhonePlaybackRecoveryPresenter.ChangeServerKey -> onChangeServer()
                PhonePlaybackRecoveryPresenter.SignOutKey -> onSignOut()
                PhonePlaybackRecoveryPresenter.DiagnosticsKey -> onOpenDiagnostics?.invoke()
            }
        },
    )
}

@Composable
private fun PlaybackErrorPanel(
    failure: PlaybackFailure,
    actions: PlaybackRecoveryActions,
    chrome: PlayerChrome,
    onRetry: () -> Unit,
    onBack: () -> Unit,
    onChangeServer: () -> Unit,
    onSignOut: () -> Unit,
    onOpenDiagnostics: (() -> Unit)?,
    offer: FilmSource? = null,
    onOffer: (String) -> Unit = {},
) {
    if (chrome == PlayerChrome.Tv) {
        TvPlaybackActionPanel(
            title = failure.tvPanelTitle(),
            supportingText = buildString {
                append(failure.message)
                failure.httpStatusCode?.let { append("\nHTTP $it") }
            },
            tone = FerrexStatusTone.Error,
            actions = buildList {
                if (offer != null) {
                    add(
                        TvPlaybackPanelAction(
                            key = "offer",
                            label = offer.playLabel,
                            role = FerrexActionRole.Primary,
                            onSelect = { onOffer(offer.file) },
                        ),
                    )
                }
                if (actions.retry) {
                    add(
                        TvPlaybackPanelAction(
                            key = "retry",
                            label = "Retry playback",
                            role = FerrexActionRole.Retry,
                            contentDescription = "Retry playback after ${failure.kind}",
                            onSelect = onRetry,
                        ),
                    )
                }
                add(
                    TvPlaybackPanelAction(
                        key = "back",
                        label = "Back",
                        role = FerrexActionRole.Secondary,
                        contentDescription = "Back to the previous TV screen",
                        onSelect = onBack,
                    ),
                )
                if (actions.changeServer && failure.accountRecoveryRelevant()) {
                    add(
                        TvPlaybackPanelAction(
                            key = "change-server",
                            label = "Change server",
                            role = FerrexActionRole.Secondary,
                            contentDescription = "Change Ferrex server after playback failed",
                            onSelect = onChangeServer,
                        ),
                    )
                }
                if (actions.signOut && failure.accountRecoveryRelevant()) {
                    add(
                        TvPlaybackPanelAction(
                            key = "sign-out",
                            label = "Sign out",
                            role = FerrexActionRole.Secondary,
                            contentDescription = "Sign out after playback failed",
                            onSelect = onSignOut,
                        ),
                    )
                }
                if (actions.diagnostics) {
                    onOpenDiagnostics?.let {
                        add(
                            TvPlaybackPanelAction(
                                key = "diagnostics",
                                label = "Diagnostics / Export diagnostics",
                                role = FerrexActionRole.Cache,
                                contentDescription = "Open diagnostics after playback failed",
                                onSelect = it,
                            ),
                        )
                    }
                }
            },
        )
        return
    }

    PhonePlaybackRecoveryContent(
        presentation = PhonePlaybackRecoveryPresenter.error(
            failure = failure,
            actions = actions,
            diagnosticsAvailable = onOpenDiagnostics != null,
            offer = offer,
        ),
        onAction = { key ->
            when (key) {
                PhonePlaybackRecoveryPresenter.OfferKey -> offer?.let { onOffer(it.file) }
                PhonePlaybackRecoveryPresenter.RetryKey -> onRetry()
                PhonePlaybackRecoveryPresenter.BackKey -> onBack()
                PhonePlaybackRecoveryPresenter.ChangeServerKey -> onChangeServer()
                PhonePlaybackRecoveryPresenter.SignOutKey -> onSignOut()
                PhonePlaybackRecoveryPresenter.DiagnosticsKey -> onOpenDiagnostics?.invoke()
            }
        },
    )
}

@Composable
private fun PhonePlaybackRecoveryContent(
    presentation: PhonePlaybackRecoveryPresentation,
    onAction: (String) -> Unit,
    leading: (@Composable () -> Unit)? = null,
) {
    val colors = presentation.tone.colors()
    Column(
        modifier = Modifier
            .widthIn(max = 640.dp)
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 16.dp)
            .testTag(presentation.testTag)
            .semantics(mergeDescendants = true) { contentDescription = presentation.contentDescription },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Lg),
    ) {
        leading?.invoke()
        Text(
            text = presentation.title,
            style = MaterialTheme.typography.headlineSmall,
            color = colors.accent,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
        )
        Text(
            text = presentation.supportingText,
            style = MaterialTheme.typography.bodyLarge,
            color = colors.content,
            textAlign = TextAlign.Center,
        )
        presentation.actions.forEach { action ->
            FerrexActionButton(
                label = action.label,
                role = action.role,
                onClick = { onAction(action.key) },
                contentDescription = action.contentDescription,
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

private data class TvPlaybackPanelAction(
    val key: String,
    val label: String,
    val role: FerrexActionRole = FerrexActionRole.Secondary,
    val contentDescription: String = label,
    val enabled: Boolean = true,
    val onSelect: () -> Unit,
)

@Composable
private fun TvPlaybackActionPanel(
    title: String,
    supportingText: String,
    actions: List<TvPlaybackPanelAction>,
    tone: FerrexStatusTone = FerrexStatusTone.Secondary,
    leading: (@Composable () -> Unit)? = null,
) {
    val keys = actions.map { it.key }
    val requesters = remember(keys) { actions.associate { it.key to FocusRequester() } }
    val firstEnabledKey = actions.firstOrNull { it.enabled }?.key

    LaunchedEffect(keys, firstEnabledKey) {
        firstEnabledKey?.let { key -> runCatching { requesters[key]?.requestFocus() } }
    }

    ModernBrowseTypography {
        MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(
            primary = T.Teal, onPrimary = T.Canvas, primaryContainer = T.Drawer,
            secondary = T.Teal, secondaryContainer = T.Drawer,
            background = T.Canvas, surface = T.Drawer, surfaceVariant = T.Drawer,
            onSurface = T.Text, onSurfaceVariant = T.Muted, outline = T.Muted,
        )) {
            val panelColors = tone.colors()
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(
                        Brush.verticalGradient(
                            colors = listOf(
                                FerrexDesignTokens.Palette.SlateBlack.copy(alpha = 0.90f),
                                FerrexDesignTokens.Palette.SlateCanvas.copy(alpha = 0.74f),
                                FerrexDesignTokens.Palette.SlateBlack.copy(alpha = 0.90f),
                            ),
                        ),
                    )
                    .padding(FerrexDesignTokens.Space.ScreenTvVertical),
                contentAlignment = Alignment.Center,
            ) {
                Column(
                    modifier = Modifier
                        .widthIn(max = FerrexDesignTokens.Tv.PlayerPanelMaxWidth)
                        .fillMaxWidth()
                        .focusGroup()
                        .padding(FerrexDesignTokens.Space.Xxxl),
                    verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xl),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    leading?.invoke()
                    Text(
                        text = title,
                        style = MaterialTheme.typography.headlineSmall,
                        color = panelColors.accent,
                        fontWeight = FontWeight.SemiBold,
                        textAlign = TextAlign.Center,
                    )
                    Text(
                        text = supportingText,
                        style = MaterialTheme.typography.titleMedium,
                        color = panelColors.content,
                        textAlign = TextAlign.Center,
                    )
                    actions.forEach { action ->
                        TvControlButton(
                            onClick = action.onSelect,
                            enabled = action.enabled,
                            role = action.role,
                            modifier = Modifier
                                .widthIn(max = FerrexDesignTokens.Tv.PlayerActionMaxWidth)
                                .fillMaxWidth()
                                .focusRequester(requesters.getValue(action.key))
                                .semantics { contentDescription = action.contentDescription },
                        ) {
                            Text(action.label, fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
            }
        }
    }
}

private fun PlaybackFailure.accountRecoveryRelevant() = kind in setOf(
    PlaybackFailureKind.Unauthorized, PlaybackFailureKind.Forbidden, PlaybackFailureKind.NotAllowed, PlaybackFailureKind.Network,
    PlaybackFailureKind.Timeout, PlaybackFailureKind.Server, PlaybackFailureKind.LibraryOffline)

private fun PlaybackFailure.tvPanelTitle(): String = when (kind) {
    PlaybackFailureKind.UnsupportedVideo, PlaybackFailureKind.VideoDecoder -> "No picture"
    PlaybackFailureKind.UnsupportedAudio, PlaybackFailureKind.AudioDecoder -> "No audio"
    PlaybackFailureKind.Output -> "Playback output unavailable"
    PlaybackFailureKind.UnsupportedContainer, PlaybackFailureKind.UnsupportedFormat,
    PlaybackFailureKind.Decoder -> "Unsupported media"
    PlaybackFailureKind.Network,
    PlaybackFailureKind.Timeout,
    PlaybackFailureKind.Server,
    PlaybackFailureKind.LibraryOffline -> "Playback interrupted"
    PlaybackFailureKind.Unauthorized,
    PlaybackFailureKind.Forbidden -> "Playback authorization required"
    PlaybackFailureKind.NotAllowed -> "Playback not allowed"
    PlaybackFailureKind.MissingFile, PlaybackFailureKind.InaccessibleFile,
    PlaybackFailureKind.Unavailable -> "Media unavailable"
    PlaybackFailureKind.Unknown -> "Playback unavailable"
}

@Composable
@OptIn(ExperimentalLayoutApi::class)
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
private fun PlayerContent(
    session: PlaybackSessionViewModel,
    attachment: Long?,
    chrome: PlayerChrome,
    windowPolicy: PlaybackWindowPolicyDecision,
    phoneOrientationLocked: Boolean,
    onPhoneOrientationLockChange: (Boolean) -> Unit,
    onBack: () -> Unit,
    tvControlsContent: TvPlayerControlsContent? = null,
    tvDialogVisible: Boolean = false,
    localDevices: (@Composable (current: () -> Boolean) -> Unit)? = null,
    placeReturn: StoryReturnAction? = null,
) {
    val picture = LocalPhonePictureInPicture.current.takeIf { chrome == PlayerChrome.Phone }
    val videoOnly = picture?.videoOnly == true
    val cut = session.host.cut
    // Nothing of the player's own over the picture, and no way to press it.
    val bare = videoOnly || cut.covers
    val queue by session.queue.collectAsState()
    val channelStatus by session.host.channelStatus.collectAsState()
    val portraitPhone = chrome == PlayerChrome.Phone &&
        LocalConfiguration.current.orientation == Configuration.ORIENTATION_PORTRAIT
    var queueOpen by remember(session.launchId) { mutableStateOf(false) }
    var localNowPlayingOpen by remember(session.launchId) { mutableStateOf(false) }
    val channel = channelStatus
    val channelAvailable = channel == null || (channel.problem == null && !channel.sending &&
        !channel.pending && !channel.moved && channel.recovery == null)
    val hasNowPlaying = channelAvailable && (localDevices != null || (queue != null && channel == null))
    // On a phone. The TV has its own controls.
    var controlsVisible by remember { mutableStateOf(false) }
    var barHeight by remember { mutableIntStateOf(0) }
    var filmPanel by remember(session.launchId) { mutableStateOf<FilmPanel?>(null) }
    val film = filmView(session, controlsVisible || filmPanel != null)
    val note by session.note.collectAsState()
    LaunchedEffect(hasNowPlaying) { if (!hasNowPlaying) localNowPlayingOpen = false }
    LaunchedEffect(controlsVisible) { if (controlsVisible) cut.loud() }
    LaunchedEffect(bare) {
        if (bare) {
            queueOpen = false
            localNowPlayingOpen = false
            filmPanel = null
        }
    }
    // The line belongs to the time bar, and nothing else holds that.
    LaunchedEffect(controlsVisible) { if (!controlsVisible && filmPanel == FilmPanel.Quality) filmPanel = null }
    BackHandler(filmPanel != null) { filmPanel = null }
    val exoPlayer = session.player ?: return
    val outputDiagnostics = remember { PlayerOutputDiagnostics() }
    val phoneBuffering = remember { PhoneBufferingIndicator() }
    var aspectRatioMode by rememberSaveable(session.launchId) { mutableStateOf(AspectRatioMode.Fit) }
    val audioTrackWarning by session.audioWarning.collectAsState()
    val controlProblem by session.controlProblem.collectAsState()
    val feedback by session.feedback.collectAsState()
    val nativeUpdate by session.updates.collectAsState()
    val attached = remember(session, attachment, nativeUpdate) { attachment?.let(session::attached) == true }
    val story = rememberStory(session, attachment, exoPlayer, videoOnly)
    val onStory: (() -> Unit)? = if (story?.available == true && !tvDialogVisible) {
        { filmPanel = null; story.show() }
    } else null
    val context = LocalContext.current
    val activity = remember(context) { context.findActivity() }
    DisposableEffect(activity, exoPlayer, session, attachment, videoOnly) {
        val window = activity?.window
        val flag = android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
        val previouslyKeptOn = window?.attributes?.flags?.and(flag) != 0 && window != null
        var keptOn: Boolean? = null
        fun updateScreenOn() {
            val playing = !videoOnly && attachment?.let(session::attached) == true && exoPlayer.playWhenReady &&
                exoPlayer.playbackState in setOf(Player.STATE_BUFFERING, Player.STATE_READY) && exoPlayer.playerError == null
            val keep = previouslyKeptOn || playing
            // Android lays the whole window out again for each of these, even where nothing changes.
            if (keep == keptOn) return
            keptOn = keep
            if (keep) window?.addFlags(flag) else window?.clearFlags(flag)
        }
        val listener = object : Player.Listener {
            override fun onEvents(player: Player, events: Player.Events) = updateScreenOn()
        }
        exoPlayer.addListener(listener)
        updateScreenOn()
        onDispose {
            exoPlayer.removeListener(listener)
            if (!previouslyKeptOn) window?.clearFlags(flag)
        }
    }

    var surface by remember { mutableStateOf<PlayerView?>(null) }
    WatchForCut(session.host, session.launchId, attachment, pinned = videoOnly) { surface }
    val stopHere: ((Boolean) -> Unit)? = if (!bare && cut.canStopHere) cut::stopHere else null

    Box(modifier = Modifier.fillMaxSize()) {
        AndroidView(
            factory = { ctx ->
                (if (chrome == PlayerChrome.Phone) PhonePlayerView(ctx) else PlayerView(ctx)).apply {
                    surface = this
                    // Android 14 shows a picture in its old shape after its place has changed.
                    setEnableComposeSurfaceSyncWorkaround(true)
                    setBackgroundColor(android.graphics.Color.BLACK)
                    setShutterBackgroundColor(android.graphics.Color.BLACK)
                    useController = chrome == PlayerChrome.Phone
                    controllerAutoShow = true
                    controllerShowTimeoutMs = PHONE_AUTO_HIDE_MS
                    setShowSubtitleButton(true)
                    if (this is PhonePlayerView) {
                        setControllerVisibilityListener(PlayerView.ControllerVisibilityListener { controlsVisible = it == android.view.View.VISIBLE })
                        onBarHeight = { barHeight = it }
                    }
                }
            },
            update = { view ->
                if (attached) {
                    val current = session.surfaceCurrent(attachment, exoPlayer)
                    outputDiagnostics.bind(view, exoPlayer, session.host.nativeGeneration, current) { ready ->
                        session.host.surfaceAttached(session.launchId, ready)
                    }
                    view.bindPlaybackPlayer(exoPlayer, current)
                    picture?.bind(view, exoPlayer, session.host) {
                        attachment?.let(session::attached) == true && session.player === exoPlayer
                    }
                } else picture?.unbind(view)
                if (chrome == PlayerChrome.Phone) phoneBuffering.bind(view, exoPlayer,
                    !bare && feedback.kind in setOf(PlaybackFeedbackKind.Buffering, PlaybackFeedbackKind.ConnectionProblem) && feedback.spinner)
                else view.setShowBuffering(PlayerView.SHOW_BUFFERING_NEVER)
                // What comes out of a cut comes without controls. They wait for a tap.
                view.controllerAutoShow = !cut.quiet
                // Beside another picture this is one as well, and no sentence hangs in the middle of it.
                view.subtitleView?.visibility = if (cut.covers) android.view.View.INVISIBLE else android.view.View.VISIBLE
                view.useController = chrome == PlayerChrome.Phone && !bare
                view.resizeMode = if (portraitPhone || bare) AspectRatioFrameLayout.RESIZE_MODE_FIT else aspectRatioMode.resizeMode
                // Setting it starts it over.
                val hideAfterMs = if (filmPanel == FilmPanel.Quality) 0 else PHONE_AUTO_HIDE_MS
                if (view.controllerShowTimeoutMs != hideAfterMs) view.controllerShowTimeoutMs = hideAfterMs
                (view as? PhonePlayerView)?.updateActions(
                    queue = queue,
                    onOpenQueue = { session.host.queueBinding?.opened(); queueOpen = true },
                    onPictureInPicture = picture?.takeIf { it.canEnter }?.let { it::enter },
                    onOpenNowPlaying = if (!hasNowPlaying) null
                        else ({ if (attachment?.let(session::attached) == true) localNowPlayingOpen = true }),
                    showsOrientationLock = windowPolicy.showsOrientationLockControl,
                    orientationLocked = phoneOrientationLocked,
                    onToggleOrientation = { onPhoneOrientationLockChange(!phoneOrientationLocked) },
                    displayMode = aspectRatioMode.label,
                    showsDisplayMode = !portraitPhone,
                    onCycleDisplayMode = {
                        val modes = AspectRatioMode.entries
                        aspectRatioMode = modes[(aspectRatioMode.ordinal + 1) % modes.size]
                    },
                    onQuality = film?.choices?.let { { filmPanel = FilmPanel.Quality.takeIf { filmPanel != it } } },
                    choices = film?.choices ?: "Quality",
                    onDetails = film?.details?.ifEmpty { null }?.let { { filmPanel = FilmPanel.Details.takeIf { filmPanel != it } } },
                    open = filmPanel,
                    covered = filmPanel == FilmPanel.Quality && film?.sources?.isNotEmpty() == true,
                    onStory = onStory,
                    onExchange = if (story?.exchangeAvailable == true && !tvDialogVisible) ({
                        filmPanel = null
                        story.exchange()
                    }) else null,
                )
            },
            onRelease = { view ->
                picture?.unbind(view)
                phoneBuffering.unbind(view)
                outputDiagnostics.unbind(view)
                view.player = null
                if (surface === view) surface = null
            },
            modifier = Modifier.fillMaxSize().cutSurface(cut, cutInsets(chrome == PlayerChrome.Tv)),
        )

        if (chrome == PlayerChrome.Tv) {
            if (!cut.covers) TvPlayerOverlay(
                session = session,
                attached = { attachment?.let(session::attached) == true },
                player = exoPlayer,
                onBack = onBack,
                tvControlsContent = tvControlsContent,
                tvDialogVisible = tvDialogVisible || story?.open == true,
                onOpenStory = onStory,
                story = story.takeUnless { queueOpen || localNowPlayingOpen },
                placeReturn = placeReturn.takeUnless { queueOpen || localNowPlayingOpen },
                onOpenQueue = { session.host.queueBinding?.opened(); queueOpen = true },
                note = note,
                modifier = Modifier.fillMaxSize(),
                cut = cut,
            )
        } else if (!bare) {
            val safe = WindowInsets.systemBarsIgnoringVisibility.union(WindowInsets.displayCutout)
            // What the player itself has to say is at the top as well, and matters more.
            val told = feedback.text.isNotBlank() || controlProblem != null || audioTrackWarning != null
            val chip = cutChip(cut, session.host, exoPlayer, controlsVisible)
                .takeIf { filmPanel == null && !queueOpen && !localNowPlayingOpen && story?.open != true && attached && !told }
            val overBar = Modifier.padding(bottom = with(LocalDensity.current) { barHeight.toDp() })
                .windowInsetsPadding(safe.only(WindowInsetsSides.Horizontal))
            val storyCard = story.takeIf { controlsVisible && filmPanel == null && note == null && !queueOpen && !localNowPlayingOpen }
            // At the top, where neither captions nor the bar with the time ever are. A phone on its side has room for it
            // beside everything else, and one that is held upright below each other.
            if (chip != null && !portraitPhone) CutChipButton(chip, cut, Modifier.align(Alignment.TopEnd).windowInsetsPadding(safe).padding(12.dp)) {
                if (attachment?.let(session::attached) == true) cut.press(chip)
            }
            if (placeReturn != null && (controlsVisible || placeReturn.ticket.pending) && filmPanel == null && !queueOpen &&
                !localNowPlayingOpen && story?.open != true && attached) {
                Column(Modifier.align(Alignment.TopStart).windowInsetsPadding(safe).padding(8.dp)) {
                    StoryReturnButton(placeReturn, tv = false)
                    FilmNote(note, controlsVisible)
                }
            } else if (chip != null && portraitPhone) {
                Column(Modifier.align(Alignment.TopStart).windowInsetsPadding(safe).padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    CutChipButton(chip, cut) { if (attachment?.let(session::attached) == true) cut.press(chip) }
                    FilmNote(note, controlsVisible)
                    storyCard?.let { StoryPauseCard(it, tv = false) }
                }
            } else {
                FilmNote(note, controlsVisible, Modifier.align(Alignment.TopStart).windowInsetsPadding(safe).padding(top = 8.dp, start = 8.dp))
                storyCard?.let { StoryPauseCard(it, tv = false, Modifier.align(Alignment.TopStart).windowInsetsPadding(safe).padding(8.dp)) }
            }
            when (filmPanel) {
                FilmPanel.Quality -> Column(Modifier.align(Alignment.BottomCenter).then(overBar)
                    .windowInsetsPadding(safe.only(WindowInsetsSides.Top)).padding(horizontal = 24.dp)) {
                    film?.sources?.ifEmpty { null }?.let { sources ->
                        FilmSources(sources, { file ->
                            filmPanel = null
                            if (attachment?.let(session::attached) == true) session.pickSource(file)
                        }, Modifier.weight(1f, fill = false).align(Alignment.End))
                    }
                    film?.scale?.let { scale ->
                        QualityScale(scale, { quality ->
                            filmPanel = null
                            if (attachment?.let(session::attached) == true) session.chooseQuality(quality)
                        })
                    }
                }
                FilmPanel.Details -> FilmDetails(film?.details.orEmpty(), Modifier.align(Alignment.BottomEnd).then(overBar).padding(horizontal = 16.dp)) {
                    Box(Modifier.size(48.dp).clickable(role = Role.Button) { filmPanel = null }.semantics { contentDescription = "Close" },
                        contentAlignment = Alignment.Center) { BrowseIcon("close", size = 16.dp) }
                }
                null -> Unit
            }
        }

        if (story?.open == true && !cut.covers) StoryPanel(story, chrome == PlayerChrome.Tv, exoPlayer)

        if (!bare && localNowPlayingOpen && hasNowPlaying) {
            LocalNowPlayingSheet(
                player = exoPlayer,
                queue = queue,
                display = session.host.notificationDisplay(),
                artwork = session.host.queueBinding?.artwork(),
                current = { attachment?.let(session::attached) == true && session.player === exoPlayer },
                onDismiss = { localNowPlayingOpen = false },
                onOpenQueue = {
                    session.host.queueBinding?.opened()
                    localNowPlayingOpen = false
                    queueOpen = true
                },
                channelTitle = channel?.title,
                devices = localDevices,
            )
        }
        val route = session.host.activeRoute
        if (route != null && attached && !bare && !tvDialogVisible && !queueOpen && !localNowPlayingOpen &&
            channel == null && story?.open != true && filmPanel == null && !session.host.remoteControlSelected) {
            val markers = session.host.episodeSequence(route)?.markers.orEmpty()
            if (markers.size in 1..64) {
                val launch = session.launchId
                fun currentMarker(): com.ferrex.android.core.playback.EpisodeMarker? {
                    if (session.launchId != launch || session.host.activeRoute != route ||
                        session.host.episodeSequence(route)?.markers != markers || session.host.remoteControlSelected ||
                        attachment?.let(session::attached) != true || session.player !== exoPlayer ||
                        exoPlayer.playbackState != Player.STATE_READY || !exoPlayer.isCurrentMediaItemSeekable ||
                        !exoPlayer.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)) return null
                    return markers.firstOrNull { it.active(exoPlayer.currentPosition, exoPlayer.duration) }
                }
                var marker by remember(exoPlayer, launch, markers) { mutableStateOf(currentMarker()) }
                LaunchedEffect(exoPlayer, launch, markers, attachment) {
                    while (true) {
                        marker = currentMarker()
                        delay(250L)
                    }
                }
                marker?.let { expected ->
                    val label = when (expected.kind) {
                        "opening" -> "Skip opening"
                        "ending" -> "Skip ending"
                        else -> "Skip recap"
                    }
                    Button(onClick = {
                        if (currentMarker() == expected) exoPlayer.seekTo(expected.endMs)
                    }, modifier = Modifier.align(Alignment.BottomEnd)
                        .padding(end = 24.dp, bottom = if (controlsVisible || chrome == PlayerChrome.Tv) 128.dp else 36.dp)) {
                        Text(label)
                    }
                }
            }
        }
        if (!bare && queueOpen) queue?.let { currentQueue ->
            PlaybackQueueSheet(currentQueue, chrome == PlayerChrome.Tv,
                onDismiss = { queueOpen = false },
                onJump = { key -> if (session.queueJump(key, exoPlayer)) queueOpen = false },
                onPage = { session.queueWindow(it) }, artwork = session.host.queueBinding?.artwork(),
                channelStatus = channelStatus,
                stopsHere = cut.stopsHere, onStopHere = stopHere,
                onAdvance = channelStatus?.lineupAction?.takeIf {
                    session.host.queueBinding?.admitsChannelAction(it.key) == true
                }?.let { captured ->
                    { requested ->
                        requested == captured && attachment?.let(session::attached) == true &&
                            session.player === exoPlayer && session.host.advanceChannelLineup(captured)
                    }
                })
        }

        if (!bare) (controlProblem ?: audioTrackWarning)?.let { warning ->
            Surface(
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(
                        top = FerrexDesignTokens.Space.Lg,
                        start = FerrexDesignTokens.Space.Xxl,
                        end = FerrexDesignTokens.Space.Xxl,
                    ),
                shape = FerrexDesignTokens.Shapes.Button,
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.9f),
                contentColor = MaterialTheme.colorScheme.onSurface,
                border = BorderStroke(FerrexDesignTokens.Focus.TvRestingBorder, MaterialTheme.colorScheme.outline.copy(alpha = 0.58f)),
            ) {
                Text(
                    warning,
                    modifier = Modifier.padding(
                        horizontal = FerrexDesignTokens.Space.Md,
                        vertical = FerrexDesignTokens.Space.Sm,
                    ),
                )
            }
        }

    }
}

/** Whether nobody watches along any more. They can still be there when a film fails, and gone a moment later. */
@Composable
private fun isAlone(session: PlaybackSessionViewModel): Boolean =
    produceState(!session.host.sharedPlayback(), session.launchId) {
        while (true) {
            delay(500)
            value = !session.host.sharedPlayback()
        }
    }.value

/** How the film plays, kept up to date while somebody looks. */
@Composable
private fun filmView(session: PlaybackSessionViewModel, watched: Boolean): FilmView? {
    var film by remember(session.launchId) { mutableStateOf<FilmView?>(null) }
    LaunchedEffect(session.launchId, watched) {
        while (watched) {
            film = session.film()
            delay(500)
        }
    }
    return film
}

@Composable
internal fun TvPlayerOverlay(
    session: PlaybackSessionViewModel,
    attached: () -> Boolean,
    player: Player,
    onBack: () -> Unit,
    tvControlsContent: TvPlayerControlsContent? = null,
    tvDialogVisible: Boolean = false,
    note: String? = null,
    modifier: Modifier = Modifier,
    onOpenStory: (() -> Unit)? = null,
    onOpenQueue: () -> Unit = {},
    story: com.ferrex.android.core.playback.StorySession? = null,
    placeReturn: StoryReturnAction? = null,
    cut: com.ferrex.android.core.playback.cut.PlaybackCut? = null,
) {
    var overlayState by remember(player) {
        mutableStateOf(
            TvPlaybackOverlayUiState(
                controlsVisible = cut?.quiet != true,
                picker = null,
                isPlaying = player.playWhenReady,
            ),
        )
    }
    var position by remember(player) { mutableLongStateOf(player.currentPosition.coerceAtLeast(0L)) }
    var duration by remember(player) { mutableLongStateOf(player.duration.safeDurationMs()) }
    var buffered by remember(player) { mutableLongStateOf(player.bufferedPosition.coerceAtLeast(0)) }
    var currentTracks by remember(player) { mutableStateOf(player.currentTracks) }
    var trackSelectionParameters by remember(player) { mutableStateOf(player.trackSelectionParameters) }
    var interactionTick by remember(player) { mutableIntStateOf(0) }

    val queue by session.queue.collectAsState()
    val rootFocusRequester = remember(player) { FocusRequester() }
    val safeControlFocusRequester = remember(player) { FocusRequester() }
    val returnFocus = remember(player) { FocusRequester() }
    var returningFocused by remember(player) { mutableStateOf(false) }
    val returnAction = placeReturn?.takeIf {
        (overlayState.controlsVisible || it.ticket.pending) &&
            overlayState.picker == null && !tvDialogVisible && attached()
    }
    val returnEnabled = returnAction?.ticket?.pending == false
    // Above the controls, and there without them for a moment.
    val chipFocus = remember(player) { FocusRequester() }
    var chipFocused by remember(player) { mutableStateOf(false) }
    var focusWithin by remember(player) { mutableStateOf(false) }
    val chip = cut?.let { cutChip(it, session.host, player, overlayState.controlsVisible, chipFocused) }
        ?.takeIf { overlayState.picker == null && !tvDialogVisible && attached() }
    // Focus moves to Play/Pause during the OK press that shows the controls.
    // Consume the rest of that press so the newly focused button stays idle.
    val consumedActivationKey = remember(player) { arrayOfNulls<Key>(1) }
    // Whether Back went down here, and not in something that has closed since.
    val backIsDown = remember(player) { booleanArrayOf(false) }

    val audioOptions = remember(currentTracks, trackSelectionParameters) {
        buildMedia3TrackOptions(currentTracks, C.TRACK_TYPE_AUDIO, trackSelectionParameters)
    }
    val subtitleOptions = remember(currentTracks, trackSelectionParameters) {
        buildMedia3TrackOptions(currentTracks, C.TRACK_TYPE_TEXT, trackSelectionParameters)
    }
    val selectedAudioSummary = audioOptions.firstOrNull { it.option.selected }?.option?.title ?: "Default"
    val selectedSubtitleSummary = subtitleOptions.firstOrNull { it.option.selected }?.option?.title ?: "Off"

    val seekScope = androidx.compose.runtime.rememberCoroutineScope()
    var pendingSeek by remember(player) { mutableStateOf<Long?>(null) }
    var seekJob by remember(player) { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    fun queueSeek(delta: Long) {
        pendingSeek = ((pendingSeek ?: player.currentPosition) + delta).coerceIn(0, player.duration.safeDurationMs())
        seekJob?.cancel()
        seekJob = seekScope.launch {
            delay(300)
            val target = pendingSeek; pendingSeek = null
            if (target != null && attached()) player.seekTo(target)
        }
    }
    DisposableEffect(player) { onDispose { seekJob?.cancel() } }
    fun applyEffect(effect: TvPlaybackOverlayEffect) {
        if (effect == TvPlaybackOverlayEffect.ExitPlayback) { onBack(); return }
        if (!attached()) return
        when (effect) {
            TvPlaybackOverlayEffect.None -> Unit
            TvPlaybackOverlayEffect.ExitPlayback -> onBack()
            TvPlaybackOverlayEffect.TogglePlayPause -> {
                if (player.playWhenReady) player.pause() else player.play()
            }
            TvPlaybackOverlayEffect.SeekBackward -> queueSeek(-SEEK_BACK_MS)
            TvPlaybackOverlayEffect.SeekForward -> queueSeek(SEEK_FORWARD_MS)
            TvPlaybackOverlayEffect.RestoreSafeFocus -> Unit
        }
    }

    fun dispatch(event: TvPlaybackOverlayEvent) {
        val (nextState, effect) = TvPlaybackOverlayReducer.reduce(overlayState, event)
        overlayState = nextState
        if (event != TvPlaybackOverlayEvent.AutoHideTimeout) interactionTick += 1
        applyEffect(effect)
    }
    val currentDispatch by rememberUpdatedState(newValue = { event: TvPlaybackOverlayEvent -> dispatch(event) })

    BackHandler {
        dispatch(TvPlaybackOverlayEvent.Back)
    }

    LaunchedEffect(player) {
        runCatching { rootFocusRequester.requestFocus() }
    }

    LaunchedEffect(overlayState.controlsVisible, overlayState.picker, returnEnabled) {
        if (!returnEnabled) returningFocused = false
        if (overlayState.picker == null && !returningFocused && !chipFocused) {
            if (overlayState.controlsVisible) {
                runCatching { safeControlFocusRequester.requestFocus() }
            } else {
                runCatching { rootFocusRequester.requestFocus() }
            }
        }
    }

    // It can come while somebody is on another button, and go while they are on it.
    LaunchedEffect(chip == null) {
        if (chip != null) return@LaunchedEffect
        chipFocused = false
        withFrameNanos { }
        if (!focusWithin && overlayState.picker == null && !tvDialogVisible)
            runCatching { (if (overlayState.controlsVisible) safeControlFocusRequester else rootFocusRequester).requestFocus() }
    }

    LaunchedEffect(overlayState.controlsVisible, overlayState.isPlaying, overlayState.picker, interactionTick, tvDialogVisible, returningFocused, chipFocused) {
        if (!tvDialogVisible && !returningFocused && (overlayState.controlsVisible || chipFocused) && overlayState.isPlaying && overlayState.picker == null) {
            delay(TV_AUTO_HIDE_MS)
            // Both go at once, and the focus is on the film again.
            if (chipFocused) runCatching { rootFocusRequester.requestFocus() }
            chipFocused = false
            if (overlayState.controlsVisible) dispatch(TvPlaybackOverlayEvent.AutoHideTimeout)
        }
    }

    val updates by session.updates.collectAsState()
    LaunchedEffect(player, updates) {
        if (attached()) {
            currentTracks = player.currentTracks
            trackSelectionParameters = player.trackSelectionParameters
            duration = player.duration.safeDurationMs()
            position = player.currentPosition.coerceAtLeast(0L)
            if (overlayState.isPlaying != player.playWhenReady) {
                currentDispatch(if (player.playWhenReady) TvPlaybackOverlayEvent.PlaybackStarted else TvPlaybackOverlayEvent.PlaybackStopped)
            }

        }
    }

    LaunchedEffect(player) {
        while (true) {
            delay(500)
            try {
                position = player.currentPosition.coerceAtLeast(0L)
                buffered = player.bufferedPosition.coerceAtLeast(0)
                duration = player.duration.safeDurationMs()
            } catch (_: IllegalStateException) {
                break
            }
        }
    }

    val film = filmView(session, overlayState.controlsVisible)
    // Another form of the film can have nothing to choose from.
    val filmPanel = when (overlayState.picker) {
        TvTrackPickerKind.Quality -> FilmPanel.Quality
        TvTrackPickerKind.Details -> FilmPanel.Details
        else -> null
    }
    val nothingToShow = filmPanel == FilmPanel.Quality && film?.choices == null || filmPanel == FilmPanel.Details && film == null
    LaunchedEffect(nothingToShow) { if (nothingToShow) dispatch(TvPlaybackOverlayEvent.PickerDismissed) }

    Box(
        modifier = modifier
            .fillMaxSize()
            .focusRequester(rootFocusRequester)
            .onFocusChanged { focusWithin = it.hasFocus }
            .onPreviewKeyEvent { event ->
                // First what is right above the controls, then what is at the top of the screen.
                if (event.key == Key.DirectionUp && event.type == KeyEventType.KeyDown &&
                    (chip != null && !chipFocused && !returningFocused || returnEnabled)) {
                    if (chip != null && !chipFocused && !returningFocused) chipFocus.requestFocus() else returnFocus.requestFocus()
                    return@onPreviewKeyEvent true
                }
                // Back past the beginning of an episode is the end of the last one. Further in, Left winds back as ever.
                if (event.key == Key.DirectionLeft && event.type == KeyEventType.KeyDown && !overlayState.controlsVisible && overlayState.picker == null &&
                    cut?.canGoBack == true && attached() && event.nativeKeyEvent.repeatCount == 0 && pendingSeek == null && player.currentPosition < CUT_LEFT_MS) {
                    if (cut.goBack()) return@onPreviewKeyEvent true
                }
                if ((returnEnabled && returningFocused || chip != null && chipFocused) && event.key != Key.Back) {
                    if (event.type == KeyEventType.KeyDown) interactionTick += 1
                    if (event.key == Key.DirectionDown && event.type == KeyEventType.KeyDown) {
                        if (overlayState.controlsVisible) safeControlFocusRequester.requestFocus()
                        else {
                            rootFocusRequester.requestFocus()
                            dispatch(TvPlaybackOverlayEvent.DpadVertical)
                        }
                        return@onPreviewKeyEvent true
                    }
                    return@onPreviewKeyEvent false
                }
                if (event.key == Key.Back && (overlayState.controlsVisible || chipFocused || backIsDown[0])) {
                    // Compose would spend the first press on taking the focus out of the controls, or of a list over them.
                    val pressed = event.type == KeyEventType.KeyDown
                    if (!pressed && backIsDown[0]) dispatch(TvPlaybackOverlayEvent.Back)
                    backIsDown[0] = pressed
                    return@onPreviewKeyEvent true
                }
                if (event.type == KeyEventType.KeyUp && event.key.isTvActivationKey()) {
                    if (consumedActivationKey[0] != event.key) return@onPreviewKeyEvent false
                    consumedActivationKey[0] = null
                    return@onPreviewKeyEvent true
                }
                if (event.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                val dpadEvent = when (event.key) {
                    Key.DirectionCenter, Key.Enter, Key.NumPadEnter -> TvPlaybackOverlayEvent.DpadCenter
                    Key.DirectionLeft -> TvPlaybackOverlayEvent.DpadLeft
                    Key.DirectionRight -> TvPlaybackOverlayEvent.DpadRight
                    Key.DirectionUp, Key.DirectionDown -> TvPlaybackOverlayEvent.DpadVertical
                    else -> return@onPreviewKeyEvent false
                }
                val activation = dpadEvent == TvPlaybackOverlayEvent.DpadCenter
                if (activation) {
                    if (event.nativeKeyEvent.repeatCount == 0) consumedActivationKey[0] = null
                    if (consumedActivationKey[0] == event.key) return@onPreviewKeyEvent true
                }
                if (overlayState.picker != null) return@onPreviewKeyEvent false
                if (overlayState.controlsVisible) {
                    interactionTick += 1
                    return@onPreviewKeyEvent false
                }
                if (activation) consumedActivationKey[0] = event.key
                dispatch(dpadEvent)
                true
            }
            .focusable(),
    ) {
        val controlsVisible = overlayState.controlsVisible && (overlayState.picker == null || filmPanel != null)
        AnimatedVisibility(
            visible = overlayState.controlsVisible && tvControlsContent == null,
            enter = fadeIn(),
            exit = fadeOut(),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(
                        Brush.verticalGradient(
                            colors = listOf(
                                FerrexDesignTokens.Palette.SlateBlack.copy(alpha = 0.62f),
                                Color.Transparent,
                                FerrexDesignTokens.Palette.SlateBlack.copy(alpha = 0.78f),
                            ),
                        ),
                    ),
            )
        }

        AnimatedVisibility(
            visible = controlsVisible && tvControlsContent == null,
            enter = fadeIn(),
            exit = fadeOut(),
            modifier = Modifier.align(Alignment.TopStart),
        ) {
            TvControlButton(
                onClick = { dispatch(TvPlaybackOverlayEvent.Back) },
                modifier = Modifier
                    .padding(
                        start = FerrexDesignTokens.Tv.PlayerChromeTopPadding,
                        top = FerrexDesignTokens.Tv.PlayerChromeTopPadding,
                    )
                    .semantics { contentDescription = "Back" },
            ) {
                Text("Back")
            }
        }

        AnimatedVisibility(
            visible = controlsVisible,
            enter = fadeIn(),
            exit = fadeOut(),
            modifier = Modifier.align(Alignment.BottomCenter),
        ) {
            // Dark enough for words over a bright picture before the first of them.
            val shade = T.Canvas.copy(alpha = .72f)
            if (tvControlsContent != null) Column(if (filmPanel == null) Modifier else Modifier
                .background(Brush.verticalGradient(0f to Color.Transparent, .25f to shade, 1f to shade)).padding(top = 48.dp)) {
                if (filmPanel == FilmPanel.Quality) film?.let { shown ->
                    RemoteFilmChoices(shown, { file ->
                        if (attached()) session.pickSource(file)
                        dispatch(TvPlaybackOverlayEvent.PickerSelected)
                    }, { quality ->
                        if (attached()) session.chooseQuality(quality)
                        dispatch(TvPlaybackOverlayEvent.PickerSelected)
                    }, Modifier.weight(1f, fill = false).padding(horizontal = 48.dp))
                }
                if (filmPanel == FilmPanel.Details) RemoteFilmDetails(film?.details.orEmpty(), { dispatch(TvPlaybackOverlayEvent.PickerDismissed) },
                    Modifier.align(Alignment.End).padding(end = 48.dp, bottom = 12.dp))
                tvControlsContent(position, duration, buffered, overlayState.isPlaying, selectedAudioSummary, selectedSubtitleSummary,
                    safeControlFocusRequester,
                    { dispatch(TvPlaybackOverlayEvent.Back) },
                    { applyEffect(TvPlaybackOverlayEffect.SeekBackward); interactionTick += 1 },
                    { applyEffect(TvPlaybackOverlayEffect.TogglePlayPause); interactionTick += 1 },
                    { applyEffect(TvPlaybackOverlayEffect.SeekForward); interactionTick += 1 },
                    { dispatch(TvPlaybackOverlayEvent.OpenAudioPicker) },
                    { dispatch(TvPlaybackOverlayEvent.OpenSubtitlePicker) },
                    { action -> if (attached()) { action(); interactionTick += 1 } },
                    FilmQueueActions(queue, { player.seekToPreviousMediaItem() }, { player.seekToNextMediaItem() }, onOpenQueue),
                    FilmPanelActions(
                        film?.choices?.let { { dispatch(TvPlaybackOverlayEvent.OpenQuality) } },
                        film?.details?.ifEmpty { null }?.let { { dispatch(TvPlaybackOverlayEvent.OpenDetails) } },
                        onOpenStory, if (story?.exchangeAvailable == true) story::exchange else null,
                        choices = film?.choices ?: "Quality"))
            } else {
            Column(
                modifier = Modifier.padding(
                    bottom = FerrexDesignTokens.Tv.PlayerChromeBottomPadding,
                    start = FerrexDesignTokens.Tv.PlayerChromeHorizontalPadding,
                    end = FerrexDesignTokens.Tv.PlayerChromeHorizontalPadding,
                ),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                PlaybackProgressStrip(position = position, duration = duration)
                Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
                Row(
                    horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xl),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (story?.exchangeAvailable == true) TvControlButton(
                        onClick = story::exchange,
                        modifier = Modifier.semantics { contentDescription = "Replay exchange with captions" },
                    ) { Text("↶ CC") }
                    TvControlButton(
                        onClick = {
                            if (attached()) player.seekTo((player.currentPosition - SEEK_BACK_MS).coerceAtLeast(0L))
                            interactionTick += 1
                        },
                        modifier = Modifier.semantics { contentDescription = "Seek back 10 seconds" },
                    ) {
                        Text("−10s")
                    }
                    TvControlButton(
                        onClick = {
                            if (attached()) { if (player.playWhenReady) player.pause() else player.play() }
                            interactionTick += 1
                        },
                        role = FerrexActionRole.Primary,
                        modifier = Modifier
                            .size(
                                width = FerrexDesignTokens.Tv.PlayerSafeButtonWidth,
                                height = FerrexDesignTokens.Focus.TvButtonMinHeight,
                            )
                            .focusRequester(safeControlFocusRequester)
                            .semantics { contentDescription = if (player.playWhenReady) "Pause playback" else "Play playback" },
                    ) {
                        Text(if (player.playWhenReady) "Pause" else "Play")
                    }
                    TvControlButton(
                        onClick = {
                            if (attached()) player.seekTo((player.currentPosition + SEEK_FORWARD_MS).coerceAtMost(player.duration.safeDurationMs()))
                            interactionTick += 1
                        },
                        modifier = Modifier.semantics { contentDescription = "Seek forward 30 seconds" },
                    ) {
                        Text("+30s")
                    }
                }

                Spacer(Modifier.height(FerrexDesignTokens.Space.Lg))

                Row(
                    horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Lg),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (onOpenStory != null) TvControlButton(onClick = onOpenStory) { Text("Story") }
                    TvControlButton(
                        onClick = { dispatch(TvPlaybackOverlayEvent.OpenAudioPicker) },
                        role = FerrexActionRole.Cache,
                        modifier = Modifier
                            .widthIn(max = FerrexDesignTokens.Tv.ActionMaxWidth)
                            .semantics { contentDescription = "Audio track picker. Current audio: $selectedAudioSummary" },
                    ) {
                        Text(
                            text = "Audio: $selectedAudioSummary",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    TvControlButton(
                        onClick = { dispatch(TvPlaybackOverlayEvent.OpenSubtitlePicker) },
                        role = FerrexActionRole.Cache,
                        modifier = Modifier
                            .widthIn(max = FerrexDesignTokens.Tv.ActionMaxWidth)
                            .semantics { contentDescription = "Subtitle track picker. Current subtitles: $selectedSubtitleSummary" },
                    ) {
                        Text(
                            text = "Subtitles: $selectedSubtitleSummary",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            }
        }

        if (returnAction != null) {
            StoryReturnButton(returnAction, tv = true, Modifier.align(Alignment.TopEnd).padding(end = 40.dp, top = 24.dp)
                // This is a real remote target even when the window last saw
                // touch input. Use the same OK handling as the transport.
                .focusRequester(returnFocus)
                .focusProperties { canFocus = returnEnabled }
                .onFocusChanged { returningFocused = it.isFocused }
                .tvRemoteActivation(returnEnabled, returnAction.activate))
        } else if (story != null && controlsVisible && overlayState.picker == null && !tvDialogVisible && pendingSeek == null) {
            StoryPauseCard(story, tv = true, Modifier.align(Alignment.TopEnd).padding(end = 40.dp, top = 24.dp))
        }
        FilmNote(note, controlsVisible, Modifier.align(Alignment.TopStart).padding(start = 40.dp, top = 28.dp))
        if (chip != null) CutChipButton(chip, cut, Modifier.align(Alignment.BottomStart).padding(start = 40.dp, bottom = 116.dp)
            // Also right after somebody has touched the screen, like the way back to a place above.
            .focusRequester(chipFocus).focusProperties { canFocus = true }.onFocusChanged { chipFocused = it.isFocused }
            .tvRemoteActivation(true) { if (attached()) cut.press(chip) }) { if (attached()) cut.press(chip) }

        overlayState.picker?.takeIf { filmPanel == null }?.let { picker ->
            TrackSelectionPanel(
                picker = picker,
                options = when (picker) {
                    TvTrackPickerKind.Audio -> audioOptions
                    else -> subtitleOptions
                },
                onDismiss = { dispatch(TvPlaybackOverlayEvent.PickerDismissed) },
                onSelect = { option ->
                    if (attached()) applyTrackSelection(player, option)
                    dispatch(TvPlaybackOverlayEvent.PickerSelected)
                },
            )
        }
    }
}

@Composable
private fun PlaybackProgressStrip(position: Long, duration: Long) {
    val progress = if (duration > 0L) (position.toFloat() / duration).coerceIn(0f, 1f) else 0f
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            modifier = Modifier
                .width(FerrexDesignTokens.Tv.PlayerProgressWidth)
                .height(FerrexDesignTokens.Space.Sm)
                .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.28f), FerrexDesignTokens.Shapes.Pill),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxHeight()
                    .fillMaxWidth(progress)
                    .background(T.Progress, FerrexDesignTokens.Shapes.Pill),
            )
        }
        Spacer(Modifier.height(FerrexDesignTokens.Space.Sm))
        Row(
            modifier = Modifier.width(FerrexDesignTokens.Tv.PlayerProgressWidth),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(formatTime(position), color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.86f), style = MaterialTheme.typography.bodyMedium)
            Text(formatTime(duration), color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.86f), style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun TrackSelectionPanel(
    picker: TvTrackPickerKind,
    options: List<Media3TrackOption>,
    onSelect: (Media3TrackOption) -> Unit,
    onDismiss: () -> Unit,
) {
    val initialFocusRequester = remember(picker) { FocusRequester() }
    val initialFocusKey = options.firstOrNull { it.option.selectable }?.option?.key
    val title = when (picker) {
        TvTrackPickerKind.Audio -> "Audio tracks"
        else -> "Subtitle tracks"
    }
    val helperText = when (picker) {
        TvTrackPickerKind.Audio -> "Choose the audio stream reported by ExoPlayer. Capability warnings stay visible instead of hiding playable audio."
        else -> "Choose a subtitle track or turn subtitles off."
    }
    val emptyMessage = when (picker) {
        TvTrackPickerKind.Audio -> "No audio tracks have been reported yet. Playback can continue while ExoPlayer discovers tracks."
        else -> "No subtitle tracks have been reported yet. The Off option remains available."
    }
    val hasReportedTracks = options.any { !it.option.isOff }
    val panelColors = FerrexStatusTone.Secondary.colors()

    LaunchedEffect(picker, initialFocusKey) {
        runCatching { initialFocusRequester.requestFocus() }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(FerrexDesignTokens.Palette.SlateBlack.copy(alpha = 0.58f)),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .padding(
                    horizontal = FerrexDesignTokens.Space.ScreenTvHorizontal,
                    vertical = FerrexDesignTokens.Space.ScreenTvVertical,
                )
                .widthIn(max = FerrexDesignTokens.Tv.PlayerPickerMaxWidth)
                .fillMaxWidth()
                .focusGroup()
                .padding(FerrexDesignTokens.Space.Xxxl),
            verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Lg),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        title,
                        style = MaterialTheme.typography.headlineSmall,
                        color = panelColors.accent,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(helperText, color = panelColors.content, style = MaterialTheme.typography.bodyMedium)
                }
                Spacer(Modifier.width(FerrexDesignTokens.Space.Xxl))
                TvControlButton(
                    onClick = onDismiss,
                    modifier = (if (initialFocusKey == null) Modifier.focusRequester(initialFocusRequester) else Modifier)
                        .semantics { contentDescription = "Close track picker" },
                ) {
                    Text("Close")
                }
            }

            if (!hasReportedTracks) {
                Text(emptyMessage, color = panelColors.content, style = MaterialTheme.typography.bodyMedium)
            }

            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = FerrexDesignTokens.Tv.TrackListMaxHeight),
                verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
            ) {
                items(options, key = { it.option.key }) { option ->
                    TrackOptionButton(
                        option = option,
                        onClick = { onSelect(option) },
                        modifier = if (option.option.key == initialFocusKey) {
                            Modifier.focusRequester(initialFocusRequester)
                        } else {
                            Modifier
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun TrackOptionButton(
    option: Media3TrackOption,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var isFocused by remember { mutableStateOf(false) }
    val enabled = option.option.selectable
    val scheme = MaterialTheme.colorScheme
    val shape = FerrexDesignTokens.Shapes.FocusSurface
    val containerColor = when {
        option.option.selected -> scheme.primary
        isFocused -> FerrexDesignTokens.Palette.FocusWash
        else -> scheme.surfaceVariant.copy(alpha = 0.74f)
    }
    val contentColor = if (option.option.selected) scheme.onPrimary else scheme.onSurface
    val detailColor = when {
        !enabled -> scheme.onSurface.copy(alpha = FerrexDesignTokens.StatusAlpha.DisabledContent)
        option.option.selected -> scheme.onPrimary.copy(alpha = 0.68f)
        else -> scheme.onSurfaceVariant
    }

    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier
            .fillMaxWidth()
            .tvRemoteActivation(enabled = enabled, onActivate = onClick)
            .onFocusChanged { isFocused = it.isFocused }
            .semantics {
                contentDescription = buildString {
                    append(option.option.title)
                    option.option.details?.let { append(", ").append(it) }
                    if (option.option.selected) append(", selected")
                    if (!enabled) append(", unavailable")
                }
            }
            .border(
                width = when {
                    isFocused -> FerrexDesignTokens.Focus.TvFocusedBorder
                    option.option.selected -> FerrexDesignTokens.Focus.TvRestingBorder
                    else -> FerrexDesignTokens.Space.None
                },
                color = if (isFocused) scheme.primary else scheme.outline.copy(alpha = 0.52f),
                shape = shape,
            ),
        colors = ButtonDefaults.buttonColors(
            containerColor = containerColor,
            contentColor = contentColor,
            disabledContainerColor = scheme.onSurface.copy(alpha = FerrexDesignTokens.StatusAlpha.DisabledContainer),
            disabledContentColor = scheme.onSurface.copy(alpha = FerrexDesignTokens.StatusAlpha.DisabledContent),
        ),
        shape = shape,
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = if (option.option.selected) "✓" else "",
                modifier = Modifier.width(FerrexDesignTokens.Space.Xxxl),
                fontWeight = FontWeight.Bold,
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = option.option.title,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    fontWeight = FontWeight.SemiBold,
                )
                option.option.details?.let { details ->
                    Text(
                        text = details,
                        color = detailColor,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
    }
}

@Composable
private fun TvControlButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    role: FerrexActionRole = FerrexActionRole.Secondary,
    content: @Composable RowScope.() -> Unit,
) {
    var isFocused by remember { mutableStateOf(false) }
    val scheme = MaterialTheme.colorScheme
    val statusColors = role.statusTone().colors()
    val buttonShape = FerrexDesignTokens.Shapes.FocusSurface
    val containerColor = when (role) {
        FerrexActionRole.Primary,
        FerrexActionRole.Retry -> if (isFocused && enabled) scheme.primary else statusColors.container.copy(alpha = 0.82f)
        FerrexActionRole.DestructiveReset,
        FerrexActionRole.Error -> if (isFocused && enabled) scheme.error else statusColors.container
        FerrexActionRole.Secondary,
        FerrexActionRole.Cache,
        FerrexActionRole.StaleOffline -> if (isFocused && enabled) statusColors.container.copy(alpha = 0.92f) else statusColors.container
    }
    val contentColor = when {
        !enabled -> scheme.onSurface.copy(alpha = FerrexDesignTokens.StatusAlpha.DisabledContent)
        isFocused && (role == FerrexActionRole.Primary || role == FerrexActionRole.Retry) -> scheme.onPrimary
        isFocused && (role == FerrexActionRole.DestructiveReset || role == FerrexActionRole.Error) -> scheme.onError
        else -> statusColors.content
    }
    val border = BorderStroke(
        width = if (isFocused && enabled) FerrexDesignTokens.Focus.TvFocusedBorder else FerrexDesignTokens.Focus.TvRestingBorder,
        color = if (isFocused && enabled) statusColors.accent else statusColors.border.copy(alpha = 0.58f),
    )

    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier
            .tvRemoteActivation(enabled = enabled, onActivate = onClick)
            .onFocusChanged { isFocused = it.isFocused }
            .scale(if (isFocused && enabled) FerrexDesignTokens.Focus.TvFocusedScale else FerrexDesignTokens.Focus.TvRestingScale),
        colors = ButtonDefaults.buttonColors(
            containerColor = containerColor,
            contentColor = contentColor,
            disabledContainerColor = scheme.onSurface.copy(alpha = FerrexDesignTokens.StatusAlpha.DisabledContainer),
            disabledContentColor = scheme.onSurface.copy(alpha = FerrexDesignTokens.StatusAlpha.DisabledContent),
        ),
        border = border,
        shape = buttonShape,
        content = content,
    )
}

private data class Media3TrackOption(
    val option: PlaybackTrackOption,
    val mediaTrackGroup: TrackGroup?,
)

private fun buildMedia3TrackOptions(
    tracks: Tracks,
    trackType: Int,
    parameters: TrackSelectionParameters,
): List<Media3TrackOption> {
    val snapshots = tracks.toPlaybackTrackGroupSnapshots()
    val groupsByIndex = tracks.groups.mapIndexed { index, group -> index to group.mediaTrackGroup }.toMap()
    return PlaybackTrackOptions.buildOptions(
        groups = snapshots,
        trackType = trackType,
        disabledTrackTypes = parameters.disabledTrackTypes,
    ).map { option ->
        Media3TrackOption(
            option = option,
            mediaTrackGroup = option.groupIndex?.let(groupsByIndex::get),
        )
    }
}

private fun applyTrackSelection(player: Player, trackOption: Media3TrackOption) {
    val option = trackOption.option
    if (!option.selectable) return
    if (!player.isCommandAvailable(Player.COMMAND_SET_TRACK_SELECTION_PARAMETERS)) {
        PlaybackDiagnosticLog.warn(
            TV_PLAYER_TAG,
            "Cannot select ${trackTypeLabel(option.type)} track; player command is unavailable",
        )
        return
    }

    try {
        val builder = player.trackSelectionParameters
            .buildUpon()
            .clearOverridesOfType(option.type)

        if (option.isOff && option.type == C.TRACK_TYPE_TEXT) {
            player.setTrackSelectionParameters(
                builder
                    .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true)
                    .build(),
            )
            PlaybackDiagnosticLog.info(TV_PLAYER_TAG, "Subtitles turned off")
            return
        }

        val mediaTrackGroup = trackOption.mediaTrackGroup
        val trackIndex = option.trackIndex
        if (mediaTrackGroup == null || trackIndex == null) {
            PlaybackDiagnosticLog.warn(
                TV_PLAYER_TAG,
                "Ignoring invalid ${trackTypeLabel(option.type)} track option: ${option.title}",
            )
            return
        }

        player.setTrackSelectionParameters(
            builder
                .setTrackTypeDisabled(option.type, false)
                .setOverrideForType(TrackSelectionOverride(mediaTrackGroup, trackIndex))
                .build(),
        )
        PlaybackDiagnosticLog.info(
            TV_PLAYER_TAG,
            "Selected ${trackTypeLabel(option.type)} track: ${option.title}${option.details?.let { " ($it)" }.orEmpty()}",
        )
    } catch (error: RuntimeException) {
        PlaybackDiagnosticLog.error(
            TV_PLAYER_TAG,
            "Failed selecting ${trackTypeLabel(option.type)} track: ${option.title}",
            error,
        )
    }
}

private fun logTrackAvailability(tracks: Tracks) {
    val summary = PlaybackTrackOptions.describeTracksForDiagnostics(
        tracks.toPlaybackTrackGroupSnapshots().filter { group ->
            group.type == C.TRACK_TYPE_AUDIO || group.type == C.TRACK_TYPE_TEXT || group.type == C.TRACK_TYPE_VIDEO
        },
    )
    PlaybackDiagnosticLog.info(TV_PLAYER_TAG, summary)
    val audioTrackCount = tracks.groups.filter { it.type == C.TRACK_TYPE_AUDIO }.sumOf { it.length }
    val textTrackCount = tracks.groups.filter { it.type == C.TRACK_TYPE_TEXT }.sumOf { it.length }
    if (audioTrackCount == 0) {
        PlaybackDiagnosticLog.warn(TV_PLAYER_TAG, "Player.currentTracks has no audio tracks")
    }
    if (textTrackCount == 0) {
        PlaybackDiagnosticLog.info(TV_PLAYER_TAG, "Player.currentTracks has no subtitle/text tracks")
    }
}

internal fun Tracks.unsupportedAudioWarning(): String? {
    val audioGroups = groups.filter { it.type == C.TRACK_TYPE_AUDIO }
    val audioTrackCount = audioGroups.sumOf { it.length }
    if (audioTrackCount == 0) return null

    val playableAudioTrackCount = audioGroups.sumOf { group ->
        (0 until group.length).count { trackIndex ->
            val support = group.getTrackSupport(trackIndex)
            support == C.FORMAT_HANDLED || support == C.FORMAT_EXCEEDS_CAPABILITIES
        }
    }
    if (playableAudioTrackCount > 0) return null

    return "Audio tracks were found, but this device cannot fully support them."
}

private fun Long.safeDurationMs(): Long = takeUnless { it == C.TIME_UNSET }?.coerceAtLeast(0L) ?: 0L

internal fun formatTime(ms: Long): String {
    val totalSeconds = ms.coerceAtLeast(0L) / 1000
    val hours = totalSeconds / 3600
    val minutes = (totalSeconds % 3600) / 60
    val seconds = totalSeconds % 60
    return if (hours > 0) {
        "%d:%02d:%02d".format(hours, minutes, seconds)
    } else {
        "%02d:%02d".format(minutes, seconds)
    }
}

private fun trackTypeLabel(trackType: Int): String = when (trackType) {
    C.TRACK_TYPE_AUDIO -> "audio"
    C.TRACK_TYPE_TEXT -> "subtitle"
    else -> "media"
}

private fun Modifier.tvRemoteActivation(
    enabled: Boolean,
    onActivate: () -> Unit,
): Modifier = if (!enabled) {
    this
} else {
    onPreviewKeyEvent { event ->
        if (!event.key.isTvActivationKey()) return@onPreviewKeyEvent false
        when (event.type) {
            KeyEventType.KeyDown -> true
            KeyEventType.KeyUp -> {
                onActivate()
                true
            }
            else -> false
        }
    }
}

private fun Key.isTvActivationKey(): Boolean = this == Key.DirectionCenter || this == Key.Enter || this == Key.NumPadEnter

internal fun PlaybackException.toPlaybackFailure(): PlaybackFailure = mediaFailure()

private inline fun <reified T : Throwable> Throwable.findCause(): T? {
    var current: Throwable? = this
    while (current != null) {
        if (current is T) return current
        current = current.cause
    }
    return null
}
