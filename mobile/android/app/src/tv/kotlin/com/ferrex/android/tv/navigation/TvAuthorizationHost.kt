package com.ferrex.android.tv.navigation

import androidx.activity.compose.BackHandler
import com.ferrex.android.ui.auth.tv.TvAuthorizationSurface
import androidx.compose.foundation.layout.*
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.material3.OutlinedTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import com.ferrex.android.navigation.TvAuthorizationCoordinator
import com.ferrex.android.navigation.TvAuthorizationRootState
import com.ferrex.android.navigation.TvAuthorizationQr
import com.ferrex.android.tv.ui.auth.tv.TvPhoneSignInIdentity
import com.ferrex.android.tv.ui.auth.tv.TvPhoneSignInScreen
import com.ferrex.android.ui.auth.tv.TvSignInAction
import com.ferrex.android.tv.ui.foundation.TvFocusableButton

@Composable internal fun TvAuthorizationHost(owner: TvAuthorizationCoordinator, state: TvAuthorizationRootState) {
    BackHandler { owner.tvAction(state, TvSignInAction.Back) }
    val firstFocus = remember(state.binding, state.failed) { FocusRequester() }
    LaunchedEffect(state.binding, state.connecting, state.failed) { runCatching { firstFocus.requestFocus() } }
    val binding = state.binding
    if (binding != null && !state.connecting && !state.failed) {
        Column(Modifier.fillMaxSize()) {
            if(state.feature.stage==com.ferrex.android.core.auth.tv.TvSignInStage.Idle) {
                var name by remember(state.deviceName) {mutableStateOf(state.deviceName)}
                OutlinedTextField(name,{name=it;owner.nameDevice(it)},label={Text("Name this device")},singleLine=true,modifier=Modifier.fillMaxWidth().padding(horizontal=48.dp))
            }
        TvPhoneSignInScreen(TvPhoneSignInIdentity(binding, state.serverName, state.deviceName), state.feature,
            onAction = { owner.tvAction(state, it) }, qrContent = { payload, modifier -> TvAuthorizationQr(payload, modifier) },
            actionsEnabled = !state.preparing)
        }
    } else TvAuthorizationSurface { Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing).padding(48.dp),
        verticalArrangement = Arrangement.spacedBy(24.dp, Alignment.CenterVertically), horizontalAlignment = Alignment.CenterHorizontally) {
        if (state.connecting) CircularProgressIndicator()
        Text(if (state.connecting) "Connecting to phone sign-in…" else "Phone sign-in could not be reached")
        if (state.failed) TvFocusableButton("Retry", focusRequester = firstFocus, onClick = {
            if (binding == null) owner.openTv() else owner.tvAction(state, TvSignInAction.Start)
        })
        TvFocusableButton("Use username and password", focusRequester = if (!state.failed) firstFocus else null,
            onClick = { owner.tvAction(state, TvSignInAction.UsePassword) })
    }
    }
}
