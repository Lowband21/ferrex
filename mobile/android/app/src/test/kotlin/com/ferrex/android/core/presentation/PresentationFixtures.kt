package com.ferrex.android.core.presentation

import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.Now
import java.io.File
import java.lang.reflect.Modifier
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long

/** Golden fixtures under fixtures/presentation/<area>, as the Rust tests wrote them. */
internal fun presentationFixtures(area: String): Map<String, JsonObject> {
    val dir = File(requireNotNull(PresentationJson::class.java.classLoader?.getResource("presentation/$area")).toURI())
    return requireNotNull(dir.listFiles { file -> file.extension == "json" }).sortedBy { it.name }
        .associate { it.name to Json.parseToJsonElement(it.readText()).jsonObject }
}

/** Reading serde's JSON into binding values, and lifted binding values back into it. */
internal object PresentationJson {
    fun JsonObject.text(key: String) = getValue(key).jsonPrimitive.content
    fun JsonObject.nullableText(key: String) = get(key)?.takeUnless { it is JsonNull }?.jsonPrimitive?.content
    fun JsonObject.ulong(key: String) = getValue(key).jsonPrimitive.content.toULong()
    fun JsonObject.uint(key: String) = getValue(key).jsonPrimitive.content.toUInt()
    fun JsonObject.bool(key: String) = getValue(key).jsonPrimitive.boolean
    fun JsonObject.obj(key: String) = getValue(key).jsonObject
    fun JsonObject.nullableObj(key: String) = get(key)?.takeUnless { it is JsonNull }?.jsonObject
    fun JsonObject.array(key: String) = getValue(key).jsonArray
    fun JsonObject.nullable(key: String): JsonElement? = get(key)?.takeUnless { it is JsonNull }

    /** An externally tagged serde enum value: its variant name and its fields. */
    fun JsonElement.variant(): Pair<String, JsonObject> = when (this) {
        is JsonPrimitive -> content to JsonObject(emptyMap())
        is JsonObject -> entries.single().let { (tag, body) -> tag to (body as? JsonObject ?: JsonObject(emptyMap())) }
        else -> error("not an enum value: $this")
    }

    /** A flat enum's binding constant from its snake_case serde name. */
    inline fun <reified E : Enum<E>> JsonElement.flat(): E = enumValueOf(jsonPrimitive.content.uppercase())

    fun now(json: JsonObject) = Now(monoUs = json.ulong("mono_us"), unixMs = json.getValue("unix_ms").jsonPrimitive.long)

    fun authority(json: JsonObject) = Authority(
        account = json.text("account"), server = json.text("server"),
        epoch = json.ulong("epoch"), corpusRevision = json.ulong("corpus_revision"),
    )

    private fun snake(name: String) = name.replace(Regex("([a-z0-9])([A-Z])"), "$1_$2").lowercase()

    /**
     * serde's JSON for any lifted binding value: records become objects with snake_case keys,
     * enums become their snake_case name, sealed variants are externally tagged.
     */
    fun encode(value: Any?): JsonElement = when (value) {
        null -> JsonNull
        is String -> JsonPrimitive(value)
        is Boolean -> JsonPrimitive(value)
        is ULong -> JsonPrimitive(value.toLong())
        is UInt -> JsonPrimitive(value.toLong())
        is UShort -> JsonPrimitive(value.toInt())
        is UByte -> JsonPrimitive(value.toInt())
        is Number -> JsonPrimitive(value)
        is ByteArray -> JsonArray(value.map { JsonPrimitive(it.toInt() and 0xff) })
        is List<*> -> JsonArray(value.map(::encode))
        is Enum<*> -> JsonPrimitive(value.name.lowercase())
        else -> {
            val type = value.javaClass
            val fields = type.declaredFields.filterNot { Modifier.isStatic(it.modifiers) || it.isSynthetic }
                .onEach { it.isAccessible = true }
                .associate { snake(it.name) to encode(it.get(value)) }
            val parent = type.superclass
            val variant = parent != null && parent != Any::class.java && type.enclosingClass == parent
            when {
                !variant -> JsonObject(fields)
                fields.isEmpty() -> JsonPrimitive(snake(type.simpleName))
                else -> JsonObject(mapOf(snake(type.simpleName) to JsonObject(fields)))
            }
        }
    }

    fun bytes(json: JsonElement): ByteArray = json.jsonArray.map { it.jsonPrimitive.content.toInt().toByte() }.toByteArray()
}
