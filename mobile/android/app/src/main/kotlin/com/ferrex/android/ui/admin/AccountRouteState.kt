package com.ferrex.android.ui.admin

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import com.ferrex.android.core.admin.AdminIdentity
import java.security.MessageDigest

/** Route-local presentation state may only return to the same authenticated owner. */
@Composable
internal fun AccountRouteState(identity: AdminIdentity, route: String, content: @Composable () -> Unit) {
    val holder = rememberSaveableStateHolder()
    val stamp = remember(identity) {
        // Length framing avoids ambiguous concatenations. Saved provider keys
        // contain the digest only, never the origin, account or session bytes.
        val framed = listOf(identity.origin, identity.userId, identity.sessionKey)
            .joinToString("") { "${it.length}:$it" }
        MessageDigest.getInstance("SHA-256").digest(framed.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }
    }
    holder.SaveableStateProvider("account:$stamp:$route", content)
}
