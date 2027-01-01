package com.ferrex.android.ui.detail

import androidx.compose.runtime.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.detail.DetailLoadResult

internal data class PhoneDetailFollow(val label: String, val enabled: Boolean, val onClick: () -> Unit,
    val recovery: PhoneDetailRecovery?)

/** A rejected write has left the journal. Only its initiating visit can claim the failure. */
internal fun ChannelFeatureState.followRejection(attempt: ChannelFollowOperationKey?): PhoneDetailRecovery? {
    if (attempt == null || binding != attempt.binding || pending != null || sending) return null
    val rejected = failure?.takeIf { it.operationId == attempt.operationId &&
        (it.delivery == ChannelDelivery.Rejected || it.delivery == ChannelDelivery.NotDispatched) } ?: return null
    return PhoneDetailRecovery("Couldn’t follow this series. ${rejected.displayMessage}")
}

/** Follow is an authorized loaded Series/canonical identity, never an episode parent or display title. */
internal fun phoneLoadedSeriesFollowTarget(detail: DetailLoadResult?, binding: ChannelBinding?): ChannelFollowTarget? {
    val series = (detail as? DetailLoadResult.Series)?.detail?.series ?: return null
    val route = detail.route
    if (binding == null || route.mediaType != BrowseMediaType.Series || route.mediaId != series.id ||
        route.libraryId != series.libraryId || series.libraryId !in binding.route.permittedLibraries) return null
    val canonical = series.tmdbId?.takeIf { it > 0 } ?: return null
    return ChannelFollowTarget(CollectionMediaId("series", series.id), CanonicalSeriesKey("tmdb", canonical))
        .takeIf { runCatching { it.validate() }.isSuccess }
}

/** Both read/operation keys belong to the rendered subject; callbacks cannot recapture a later key. */
internal fun phoneDetailFollowBinding(rendered: ChannelFollowReadModel, current: () -> Boolean,
    currentModel: () -> ChannelFollowReadModel?, sending: Boolean, refresh: () -> Unit,
    follow: (ChannelFollowingReadKey, ChannelFollowTarget) -> Unit,
    retry: (ChannelFollowOperationKey) -> Unit, open: ((String) -> Unit)? = null): PhoneDetailFollow? {
    if (!rendered.available && rendered.recovery == null) return null
    fun sameSubject() = current() && currentModel()?.target == rendered.target
    // Visiting a series, resuming the app and settling a write all refresh
    // membership. A read never needs a dialog or a new Follow command.
    if (rendered.recovery != null) {
        if (sending) return PhoneDetailFollow("Following…", false, {}, null)
        val recovery = PhoneDetailRecovery("Follow result unknown", "Retry Follow", rendered.canRetryRecovery) {
            val live = currentModel()
            if (current() && live?.target == rendered.target && live.recovery == rendered.recovery &&
                live.canRetryRecovery) retry(rendered.recovery)
        }
        return PhoneDetailFollow("Follow", false, {}, recovery)
    }
    if (rendered.membership == ChannelFollowMembership.Unknown) {
        if (rendered.failure == null || rendered.readKey == null) return PhoneDetailFollow("Follow", false, {}, null)
        return PhoneDetailFollow("Check Following", !sending && current(), {
            if (!sending && current() && currentModel() == rendered) refresh()
        }, null)
    }
    val existing = rendered.followingChannel
    if (existing != null && open != null && rendered.readKey != null &&
        rendered.membership == ChannelFollowMembership.Following) {
        return PhoneDetailFollow("Open Following", !sending && current(), {
            if (!sending && current() && currentModel() == rendered) open(existing)
        }, null)
    }
    val label = if (rendered.membership == ChannelFollowMembership.Following) "Following" else "Follow"
    return PhoneDetailFollow(label, rendered.canFollow && !sending && current(), {
        val live = currentModel()
        if (sameSubject() && rendered.canFollow && rendered.readKey != null && live?.readKey == rendered.readKey && live.canFollow)
            follow(rendered.readKey, rendered.target)
    }, null)
}

/** Referential loaded-data generation is separate from reopening an equal route. */
private class LoadedSeriesIdentity(val detail: DetailLoadResult?) {
    override fun equals(other: Any?) = other is LoadedSeriesIdentity && detail === other.detail
    override fun hashCode() = System.identityHashCode(detail)
}

/** Presentation only. The existing Channel controller owns Following reads, journal and ACK currentness. */
@Composable
internal fun rememberPhoneDetailFollow(feature: ChannelFeatureAdapter?, detail: DetailLoadResult?, detailVisit: Any,
    visible: Boolean, online: Boolean, showChannels: () -> Unit, visitCurrent: () -> Boolean): PhoneDetailFollow? {
    var revision by remember(feature) { mutableIntStateOf(0) }
    LaunchedEffect(feature) { feature?.changes?.collect { revision++ } }
    val state = remember(feature, revision) { feature?.controller?.admittedState() }
    val binding = state?.binding
    val target = remember(LoadedSeriesIdentity(detail), binding) { phoneLoadedSeriesFollowTarget(detail, binding) }
    var attempt by remember(feature, binding, detailVisit, target, visible) { mutableStateOf<ChannelFollowOperationKey?>(null) }
    val token = remember(feature, binding, detailVisit, LoadedSeriesIdentity(detail)) { Any() }
    val liveToken by rememberUpdatedState(token)
    val liveDetail by rememberUpdatedState(detail)
    val liveVisit by rememberUpdatedState(detailVisit)
    val liveVisible by rememberUpdatedState(visible)
    val liveOnline by rememberUpdatedState(online)
    val liveCurrent by rememberUpdatedState(visitCurrent)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    fun current() = feature != null && binding != null && liveToken === token && liveDetail === detail && liveVisit == detailVisit &&
        liveVisible && liveOnline && lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) && liveCurrent() &&
        feature.controller.admittedState().binding == binding
    val supported = state?.capabilities?.let { it.personalSupported && it.personal_channels?.follow == true } == true
    // Registering on an already resumed owner delivers its current Resume; foreground re-entry reads again.
    DisposableEffect(feature, binding, token, supported, visible, online, lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME && current() && supported) feature?.loadFollowing(binding!!, refresh = true)
        }
        if (target != null && supported && visible) lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    val rendered = remember(feature, revision, target) { target?.let { feature?.followControl(it) } } ?: return null
    val control = phoneDetailFollowBinding(rendered, ::current, { target?.takeIf { current() }?.let { feature?.followControl(it) } },
        state?.sending == true, refresh = { if (current()) feature?.loadFollowing(binding!!, refresh = true) },
        follow = { key, subject -> if (current()) feature?.follow(key, subject) { attempt = it } },
        retry = { key -> if (current() && feature?.retryFollow(key) == true) attempt = key },
        open = { id ->
            val fence = feature?.currentFence()
            if (feature != null && fence != null && fence.binding == binding && current() && feature.open(fence, id)) showChannels()
        }) ?: return null
    val rejection = state?.followRejection(attempt) ?: return control
    return control.copy(recovery = rejection)
}
