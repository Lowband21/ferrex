package com.ferrex.android.navigation

import androidx.activity.compose.BackHandler
import com.ferrex.android.ui.auth.tv.TvAuthorizationSurface
import androidx.compose.foundation.layout.*
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.auth.tv.PhoneTvAuthorizationIdentity
import com.ferrex.android.ui.auth.tv.PhoneTvAuthorizationScreen

@Composable internal fun PhoneTvAuthorizationHost(owner: TvAuthorizationCoordinator, state: PhoneTvAuthorizationRootState) {
    BackHandler { owner.closePhone() }
    val binding = state.binding
    if (binding != null && !state.failed && !state.connecting) {
        PhoneTvAuthorizationScreen(PhoneTvAuthorizationIdentity(binding, state.serverName, state.accountName),
            state.feature, state.nowMillis,
            onReviewCode = { owner.review(state, it) }, onDecision = { owner.decide(state, it) },
            onCheckDecision = { owner.checkDecision(state) }, onBack = owner::closePhone,
            initialCode = state.initialCode, differentServer = state.differentServer)
    } else TvAuthorizationSurface { Column(Modifier.fillMaxSize().safeDrawingPadding().padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically), horizontalAlignment = Alignment.CenterHorizontally) {
        if (state.connecting) CircularProgressIndicator()
        Text(if (state.connecting) "Connecting to TV sign-in…" else "TV sign-in could not be reached")
        if (state.failed) TextButton(onClick = owner::openPhone) { Text("Retry") }
        TextButton(onClick = owner::closePhone) { Text("Back to Account") }
    }
    }
}
