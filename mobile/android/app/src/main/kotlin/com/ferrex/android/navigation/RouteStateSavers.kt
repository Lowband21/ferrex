package com.ferrex.android.navigation

import androidx.compose.runtime.saveable.Saver
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackRoutePersistence

internal val MediaRouteArgsSaver: Saver<MediaRouteArgs?, String> = Saver(
    save = { route -> route?.let(MediaRoutePersistence::encode) },
    restore = { encoded -> MediaRoutePersistence.decode(encoded) },
)

internal val PlaybackRouteContractSaver: Saver<PlaybackRouteContract?, String> = Saver(
    save = { route -> route?.let(PlaybackRoutePersistence::encode) },
    restore = { encoded -> PlaybackRoutePersistence.decode(encoded) },
)

internal fun <T : Enum<T>> enumNameSaver(
    values: List<T>,
    defaultValue: T,
): Saver<T, String> = Saver(
    save = { value -> value.name },
    restore = { saved -> values.firstOrNull { it.name == saved } ?: defaultValue },
)

/** Playback may re-enter only the same live auth runtime, never a cold restored task. */
internal fun phonePlaybackRouteSaver(session: com.ferrex.android.core.auth.SessionState.Authenticated): Saver<PlaybackRouteContract?, String> {
    val scope = PhonePlaybackScope(
        com.ferrex.android.core.library.ServerCacheScope.canonicalizeServerUrl(session.serverUrl),
        session.user.id, session.loginGeneration.orEmpty(), session.sessionKey,
    )
    return Saver(
        save = { route -> route?.let { encodePhonePlayback(scope, it) } },
        restore = { encoded -> decodePhonePlayback(scope, encoded) },
    )
}

@kotlinx.serialization.Serializable
internal data class PhonePlaybackScope(val server: String, val account: String, val login: String, val runtime: String)

@kotlinx.serialization.Serializable
private data class PhonePlaybackSaved(val scope: PhonePlaybackScope, val route: String, val version: Int = 1)

internal fun encodePhonePlayback(scope: PhonePlaybackScope, route: PlaybackRouteContract): String? {
    if (scope.login.isBlank() || scope.runtime.isBlank()) return null
    return kotlinx.serialization.json.Json.encodeToString(PhonePlaybackSaved.serializer(), PhonePlaybackSaved(scope, PlaybackRoutePersistence.encode(route)))
}

internal fun decodePhonePlayback(scope: PhonePlaybackScope, encoded: String): PlaybackRouteContract? = runCatching {
    if (encoded.length > 16384 || scope.login.isBlank() || scope.runtime.isBlank()) return null
    val saved = kotlinx.serialization.json.Json.decodeFromString(PhonePlaybackSaved.serializer(), encoded)
    if (saved.version != 1 || saved.scope != scope) null else PlaybackRoutePersistence.decode(saved.route)
}.getOrNull()
