package com.ferrex.android.core.connection

import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures

/** Test support: a session as the connection lifecycle binds it (D6), for code that reads it. */
fun testSession(serverUrl: String, user: CurrentUser, epoch: ULong = 1uL, loginGeneration: String? = "login",
                online: Boolean = true, requiresPinSetup: Boolean = false): SignedInSession =
    FerrexVisualQaFixtures.signedInSession(serverUrl, user, online, loginGeneration, epoch, requiresPinSetup)

/** Test support: the lifecycle's view of [state], with placeholder copy. */
fun testView(state: com.ferrex.presentation.core.ConnectionState): com.ferrex.presentation.core.ConnectionView =
    com.ferrex.presentation.core.ConnectionView(state, com.ferrex.presentation.core.StatusText("test", "Test", "Test state."),
        emptyList(), state is com.ferrex.presentation.core.ConnectionState.Ready, null)
