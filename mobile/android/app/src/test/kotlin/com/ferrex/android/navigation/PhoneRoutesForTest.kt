package com.ferrex.android.navigation

import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.Now

/** A phone navigation host bound to one account, on a fixed clock. */
internal fun boundNavigation(account: String = "account", server: String = "https://ferrex.test#server"): PhoneNavigation =
    PhoneNavigation(now = { Now(0uL, 0) }).also { it.bind(Authority(account, server, 1uL, 1uL)) }

/** The phone route facade over an in-memory envelope, as the owner-less QA path builds it. */
internal fun phoneRoutes(
    read: () -> PhoneShellRestoreEnvelope,
    change: ((PhoneShellRestoreEnvelope) -> PhoneShellRestoreEnvelope) -> Unit,
    playback: MutableState<PlaybackRouteContract?> = mutableStateOf(null),
    navigation: PhoneNavigation = boundNavigation(),
): PhoneRouteState = PhoneRouteState(read, change, navigation, readPlayback = { playback.value }, changePlayback = { playback.value = it })
