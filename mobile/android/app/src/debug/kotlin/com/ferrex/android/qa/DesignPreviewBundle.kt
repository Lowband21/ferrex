package com.ferrex.android.qa

import androidx.compose.ui.graphics.Color
import com.ferrex.android.ui.theme.FerrexDesignPreviewValues
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull

/** Consumes the resolved export from ferrex-design; token aliases are resolved by that exporter. */
internal data class DesignPreviewBundle(
    val revision: String,
    val platform: String,
    val source: DesignPreviewSource,
    val payload: JsonObject,
    val values: FerrexDesignPreviewValues,
    val appliedKeys: Set<String>,
    val unsupportedKeys: Set<String>,
) {
    companion object {
        const val MAX_BYTES = 131072
        val colorKeys = setOf("color.accent", "color.background", "color.surface", "color.text.primary", "color.text.secondary")
        val dimensionBounds = mapOf(
            "space.sm" to 0.0..128.0,
            "space.md" to 0.0..128.0,
            "space.lg" to 0.0..128.0,
            "radius.card" to 0.0..128.0,
            "radius.control" to 0.0..128.0,
            "poster.width" to 48.0..640.0,
            "font.size.body" to 8.0..96.0,
            "font.size.title" to 8.0..128.0,
        )
        val durationKeys = setOf("motion.focus", "motion.surface")

        fun decode(raw: String, expectedPlatform: String): DesignPreviewBundle {
            require(raw.toByteArray(Charsets.UTF_8).size <= MAX_BYTES) { "Design bundle exceeds 128 KiB" }
            val root = Json.parseToJsonElement(raw) as? JsonObject
                ?: error("Design bundle must be an object")
            require((root["schema_version"] as? JsonPrimitive)?.takeUnless { it.isString }?.intOrNull == 1) { "Unsupported design schema_version" }
            val platform = root.string("platform")
            require(platform == expectedPlatform) { "Bundle platform $platform does not match $expectedPlatform" }
            val revision = root.string("revision")
            require(revision.isNotBlank() && revision.length <= 128 && revision.none { it.isISOControl() }) { "Invalid design revision" }
            val sourceObject = root["source"] as? JsonObject ?: error("Missing source provenance")
            val source = DesignPreviewSource(
                sourceObject.string("kind"), sourceObject.string("reference"), sourceObject.string("revision"),
            )
            require(listOf(source.kind, source.reference, source.revision).all { it.isNotBlank() && it.length <= 4096 && it.none(Char::isISOControl) }) { "Invalid source provenance" }
            val expectedMaps = buildMap {
                colorKeys.forEach { put(it, "colors") }
                dimensionBounds.keys.forEach { put(it, "dimensions") }
                durationKeys.forEach { put(it, "durations_ms") }
                put("font.family.ui", "font_families")
            }
            val seen = mutableSetOf<String>()
            listOf("colors", "dimensions", "durations_ms", "numbers", "font_families").forEach { category ->
                root.objects(category).keys.forEach { name ->
                    require(seen.add(name)) { "Token $name appears in multiple type maps" }
                    val expected = expectedMaps[name]
                    require(expected == null || category == expected) { "Token $name must be in $expected" }
                }
            }
            val unsupported = mutableSetOf<String>()
            val applied = mutableSetOf<String>()
            val colors = root.objects("colors").mapValues { (name, element) ->
                val value = (element as? JsonPrimitive)?.takeIf { it.isString }?.content
                    ?: error("Color $name must be a hex string")
                require(Regex("#[0-9a-fA-F]{8}").matches(value)) { "Color $name must use #RRGGBBAA" }
                val rgba = value.drop(1).toLong(16)
                val argb = ((rgba and 0xff) shl 24) or (rgba ushr 8)
                if (name in colorKeys) applied += name else unsupported += name
                Color(argb.toInt())
            }.filterKeys { it in colorKeys }
            val dimensions = root.objects("dimensions").mapValues { (name, element) ->
                val value = element.number(name)
                val bounds = dimensionBounds[name]
                if (bounds != null) {
                    require(value in bounds) { "Dimension $name is outside ${bounds.start}..${bounds.endInclusive}" }
                    applied += name
                } else {
                    unsupported += name
                }
                value.toFloat().also { require(it.isFinite()) { "Dimension $name is not finite" } }
            }.filterKeys { it in dimensionBounds }
            val durations = root.objects("durations_ms").mapValues { (name, element) ->
                val value = element.number(name)
                require(value in 0.0..10000.0) { "Duration $name must be within 0..10000 ms" }
                if (name in durationKeys) applied += name else unsupported += name
                value.toInt()
            }.filterKeys { it in durationKeys }
            root.objects("numbers").forEach { (name, element) ->
                element.number(name)
                unsupported += name
            }
            root.objects("font_families").forEach { (name, element) ->
                require((element as? JsonPrimitive)?.isString == true) { "Font $name must be a string" }
                unsupported += name
            }
            require(applied.isNotEmpty()) { "Bundle contains no supported Android tokens" }
            return DesignPreviewBundle(revision, platform, source, root, FerrexDesignPreviewValues(colors, dimensions, durations), applied, unsupported)
        }

        private fun JsonObject.string(name: String): String =
            (get(name) as? JsonPrimitive)?.takeIf { it.isString }?.content
                ?: error("Missing string $name")

        private fun JsonObject.objects(name: String): JsonObject =
            get(name)?.let { it as? JsonObject ?: error("$name must be an object") } ?: JsonObject(emptyMap())

        private fun kotlinx.serialization.json.JsonElement.number(name: String): Double {
            val primitive = this as? JsonPrimitive
            val value = primitive?.takeUnless { it.isString }?.doubleOrNull
            require(value != null && value.isFinite()) { "Token $name must be a finite number" }
            return value
        }
    }
}

internal data class DesignPreviewSource(val kind: String, val reference: String, val revision: String)

/** Parse first, then replace: a bad edit must not partially change an already reviewed native view. */
internal data class DesignPreviewLoadState(
    val bundle: DesignPreviewBundle? = null,
    val error: String? = null,
) {
    fun reload(raw: String, platform: String): DesignPreviewLoadState = try {
        val candidate = DesignPreviewBundle.decode(raw, platform)
        require(bundle == null || candidate.revision != bundle.revision || candidate.payload == bundle.payload) {
            "Revision ${candidate.revision} already identifies different values; publish a new revision"
        }
        copy(bundle = candidate, error = null)
    } catch (failure: Exception) {
        copy(error = failure.message?.take(240) ?: "Invalid design bundle")
    }
}
