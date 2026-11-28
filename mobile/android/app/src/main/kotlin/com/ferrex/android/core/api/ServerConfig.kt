package com.ferrex.android.core.api

class ServerConfig {
    @Volatile
    var serverUrl: String = ""
        private set

    val isConfigured: Boolean get() = serverUrl.isNotBlank()

    fun setUrl(url: String) {
        serverUrl = normalize(url)
    }

    fun clear() {
        serverUrl = ""
    }

    fun requireUrl(): String {
        check(serverUrl.isNotBlank()) { "Server URL is not configured" }
        return serverUrl
    }

    companion object {
        /** Trimmed, without a trailing slash, and with `http://` added when no scheme was typed (as `localhost:3000`). */
        fun normalize(url: String): String {
            val trimmed = url.trim().trimEnd('/')
            return if (trimmed.isEmpty() || trimmed.contains("://")) trimmed else "http://$trimmed"
        }
    }
}
