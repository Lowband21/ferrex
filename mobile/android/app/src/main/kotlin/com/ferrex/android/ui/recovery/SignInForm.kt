package com.ferrex.android.ui.recovery

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ferrex.android.core.auth.LoginResult
import java.net.URI

/** Lives only in this screen and on this server. Never save the first factor or codes. */
internal class SignInForm(address: String?) {
    val playerUrl = address?.takeIf {
        runCatching {
            val uri = URI(it)
            uri.host != null && uri.rawUserInfo == null && uri.rawFragment == null && uri.rawQuery == null &&
                uri.path == "/api/v1/auth/oidc/player" &&
                (uri.scheme == "https" || uri.scheme == "http" && uri.host in setOf("127.0.0.1", "localhost", "[::1]"))
        }.getOrDefault(false)
    }
    var provider by mutableStateOf(false)
        private set
    var challenged by mutableStateOf(false)
        private set
    var entry by mutableStateOf("")
    private var firstFactor = ""

    val label get() = when {
        provider -> "Player code"
        challenged -> "Authenticator or recovery code"
        else -> "Password"
    }
    val instruction get() = when {
        provider -> "Sign in at $playerUrl in a browser. Enter the player code within two minutes."
        challenged -> "Enter the six digits from your authenticator or a recovery code."
        else -> "Use your Ferrex username and password."
    }
    val switchLabel get() = if (provider || challenged) "Use password" else "Use provider"

    fun switchMethod() {
        provider = !provider && !challenged && playerUrl != null
        challenged = false
        firstFactor = ""
        entry = ""
    }

    fun ready(username: String): Boolean = when {
        provider -> entry.isNotBlank()
        challenged -> firstFactor.isNotEmpty() && entry.isNotBlank()
        else -> username.isNotBlank() && entry.isNotEmpty()
    }

    suspend fun submit(username: String, login: suspend (String, String, String, Boolean) -> LoginResult): LoginResult {
        val password = if (provider || challenged) firstFactor else entry
        val code = if (provider || challenged) entry else ""
        entry = ""
        val result = login(if (provider) "" else username, password, code, provider)
        if (!provider && result is LoginResult.Error && result.requiresCode) {
            firstFactor = password
            challenged = true
        } else if (result is LoginResult.Success) {
            firstFactor = ""
        }
        return result
    }
}
