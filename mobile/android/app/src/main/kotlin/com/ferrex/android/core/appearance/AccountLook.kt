package com.ferrex.android.core.appearance

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject

/**
 * The look of one account: the values of the color tokens under their names, and the name of the picture
 * behind the pages. The server describes it like this, and the device keeps it like this.
 */
internal data class AccountLook(val colors: Map<String, String>, val picture: String?) {
    fun written(): String = buildJsonObject {
        putJsonObject("colors") { colors.forEach { (name, value) -> put(name, value) } }
        put("picture", picture)
    }.toString()

    companion object {
        /** What the server answered, or null when that is no look. */
        fun answered(text: String): AccountLook? = look((parsed(text) as? JsonObject)?.get("data"))

        /** What [written] made, or null when the file holds anything else. */
        fun kept(text: String): AccountLook? = look(parsed(text))

        private val PictureName = Regex("[0-9a-f]{32}")

        private fun parsed(text: String): JsonElement? = runCatching { Json.parseToJsonElement(text) }.getOrNull()

        private fun look(described: JsonElement?): AccountLook? {
            val look = described as? JsonObject ?: return null
            val colors = look["colors"] as? JsonObject ?: return null
            return AccountLook(
                colors.mapNotNull { (name, value) -> value.string()?.let { name to it } }.toMap(),
                look["picture"].string()?.takeIf(PictureName::matches),
            )
        }

        private fun JsonElement?.string(): String? = (this as? JsonPrimitive)?.takeIf { it.isString }?.content
    }
}
