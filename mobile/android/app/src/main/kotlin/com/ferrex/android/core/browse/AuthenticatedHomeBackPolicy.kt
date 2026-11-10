package com.ferrex.android.core.browse

import com.ferrex.presentation.core.BackAction
import com.ferrex.presentation.core.BackContext
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.ffi.backAction

enum class PhoneShellDestination(val label: String) {
    Home("Home"),
    Libraries("Libraries"),
    Search("Search"),
    Collections("Collections"),
    Channels("Channels"),
    AccountServer("Account"),
}

enum class PhoneSystemBackAction {
    CloseDiagnostics,
    ClosePlayback,
    CloseDetail,
    ReturnHome,
    ExitApp,
}

enum class PhoneExplicitBackAction {
    CloseDiagnostics,
    ClosePlayback,
    CloseDetail,
    StayOnSurface,
}

enum class AuthenticatedDetailBackDestination {
    Home,
    Search,
    MovieGrid,
    SeriesGrid,
}

object AuthenticatedHomeBackPolicy {
    const val PHONE_BACK_BEHAVIOR_DOCUMENTATION: String =
        "Diagnostics explicit or system Back closes Diagnostics first; Home system Back exits the app; " +
            "Libraries, Search, and Account/Server system Back return to Home; " +
            "Detail explicit or system Back closes Detail and reveals its source surface; Playback explicit or system Back closes Playback before Detail; " +
            "Recovery surfaces keep retry, sign out, change server, reset connection, diagnostics, and cache recovery exits visible without Android app-data wipes."

    /** System Back on the phone, by the shared Back policy (D14). */
    fun phoneSystemBackAction(
        hasActivePlayback: Boolean,
        hasSelectedDetail: Boolean,
        currentDestination: PhoneShellDestination = PhoneShellDestination.Home,
        diagnosticsOpen: Boolean = false,
        recoverySurfaceActive: Boolean = false,
    ): PhoneSystemBackAction = when (
        sharedBack(BackSource.SYSTEM, hasActivePlayback, hasSelectedDetail, currentDestination, diagnosticsOpen, recoverySurfaceActive)
    ) {
        BackAction.CLOSE_DIAGNOSTICS -> PhoneSystemBackAction.CloseDiagnostics
        BackAction.CLOSE_PLAYBACK -> PhoneSystemBackAction.ClosePlayback
        BackAction.POP_FRAME -> PhoneSystemBackAction.CloseDetail
        BackAction.RETURN_HOME -> PhoneSystemBackAction.ReturnHome
        BackAction.EXIT_APP, BackAction.STAY_ON_SURFACE -> PhoneSystemBackAction.ExitApp
    }

    /** An on-screen Back on the phone, by the shared Back policy. */
    fun phoneExplicitBackAction(
        hasActivePlayback: Boolean,
        hasSelectedDetail: Boolean,
        diagnosticsOpen: Boolean = false,
    ): PhoneExplicitBackAction = when (
        sharedBack(BackSource.EXPLICIT, hasActivePlayback, hasSelectedDetail, PhoneShellDestination.Home, diagnosticsOpen, false)
    ) {
        BackAction.CLOSE_DIAGNOSTICS -> PhoneExplicitBackAction.CloseDiagnostics
        BackAction.CLOSE_PLAYBACK -> PhoneExplicitBackAction.ClosePlayback
        BackAction.POP_FRAME -> PhoneExplicitBackAction.CloseDetail
        BackAction.RETURN_HOME, BackAction.EXIT_APP, BackAction.STAY_ON_SURFACE -> PhoneExplicitBackAction.StayOnSurface
    }

    private fun sharedBack(
        source: BackSource,
        playback: Boolean,
        detail: Boolean,
        destination: PhoneShellDestination,
        diagnostics: Boolean,
        recovery: Boolean,
    ): BackAction = backAction(FormFactor.PHONE, source, BackContext(diagnostics, recovery), playback,
        if (detail) 2u else 1u, destination.nav)

    internal val PhoneShellDestination.nav: NavDestination get() = when (this) {
        PhoneShellDestination.Home -> NavDestination.HOME
        PhoneShellDestination.Libraries -> NavDestination.LIBRARIES
        PhoneShellDestination.Search -> NavDestination.SEARCH
        PhoneShellDestination.Collections -> NavDestination.COLLECTIONS
        PhoneShellDestination.Channels -> NavDestination.CHANNELS
        PhoneShellDestination.AccountServer -> NavDestination.ACCOUNT
    }
}
