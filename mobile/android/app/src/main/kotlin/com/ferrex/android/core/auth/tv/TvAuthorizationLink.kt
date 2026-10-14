package com.ferrex.android.core.auth.tv

import java.net.URI

/** QR payload contains only an expiring human code and identity, never a server URL or poll secret. */
class TvAuthorizationLink private constructor(val serverId: String, val code: String) {
    override fun toString() = "TvAuthorizationLink(redacted)"
    fun matches(binding: TvServerBinding) = serverId == binding.serverId
    companion object {
        fun encode(serverId: String, code: String): String {
            canonicalUuid(serverId); require(normalizeTvCode(code) == code)
            return "ferrex://tv-authorize?version=1&server_id=$serverId&code=$code"
        }
        fun parse(input: String): TvAuthorizationLink? = runCatching {
            require(input.length <= 256)
            val uri = URI(input)
            require(uri.scheme == "ferrex" && uri.rawAuthority == "tv-authorize" && uri.rawPath.isNullOrEmpty() && uri.rawFragment == null)
            // Exact ASCII grammar: no percent decoding, credentials, redirect targets or duplicate fields.
            val fields = (uri.rawQuery ?: error("Missing fields")).split('&').map {
                val parts = it.split('='); require(parts.size == 2); parts[0] to parts[1]
            }
            require(fields.size == 3 && fields.map { it.first }.toSet() == setOf("version", "server_id", "code"))
            val values = fields.toMap(); require(values["version"] == "1")
            val server = values.getValue("server_id"); canonicalUuid(server)
            val code = values.getValue("code"); require(normalizeTvCode(code) == code)
            TvAuthorizationLink(server, code)
        }.getOrNull()
    }
}
