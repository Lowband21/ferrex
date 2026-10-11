package com.ferrex.android.core.appearance.background

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.security.MessageDigest

const val BACKGROUND_STRUCTURE_ALGORITHM = "ferrex-source-flow-fixed-v1"
const val BACKGROUND_MATERIAL_ALGORITHM = "ferrex-source-chroma-fixed-v1"
const val BACKGROUND_SOURCE_SHA256 = "3c02e443b7241e4ff297a13ee61b2fca2a439ab5c6440211a1de02c5d8af6fb5"
const val BACKGROUND_WIDTH = 1536
const val BACKGROUND_HEIGHT = 1024
const val BACKGROUND_RGBA_BYTES = BACKGROUND_WIDTH * BACKGROUND_HEIGHT * 4

enum class BackgroundError { InvalidRecipe, SourceMismatch, InvalidState, ArithmeticRange, Allocation }

class BackgroundGenerationException(val error: BackgroundError, message: String) : IllegalArgumentException(message)

internal fun backgroundFail(error: BackgroundError, message: String): Nothing =
    throw BackgroundGenerationException(error, message)

@Serializable
data class BackgroundRecipe(val schema: Int, val structure: StructureRecipe, val material: MaterialRecipe) {
    fun validate() {
        if (schema != 1) backgroundFail(BackgroundError.InvalidRecipe, "Unsupported background schema")
        structure.validate()
        material.validate()
    }

    fun canonicalJson(): String {
        validate()
        return "{\"schema\":1,\"structure\":${structure.canonicalJson()},\"material\":${material.canonicalJson()}}"
    }

    fun identitySha256(): String = backgroundIdentity("ferrex-background-recipe-v1", canonicalJson())

    companion object {
        private val json = Json { ignoreUnknownKeys = false; isLenient = false; coerceInputValues = false }

        fun create(seed: Long, hueTurnU16: Int = 0) = BackgroundRecipe(
            1, StructureRecipe.create(seed), MaterialRecipe.create(hueTurnU16),
        )

        fun decode(text: String): BackgroundRecipe {
            if (text.length > 1024) backgroundFail(BackgroundError.InvalidRecipe, "Background recipe is too large")
            return try {
                rejectDuplicateFields(text)
                val root = json.parseToJsonElement(text).jsonObject
                val structure = root["structure"]?.jsonObject
                val material = root["material"]?.jsonObject
                for (string in listOf(structure?.get("algorithm"), structure?.get("seed"),
                    structure?.get("source_rgba_sha256"), material?.get("algorithm"))) {
                    if (string?.jsonPrimitive?.isString != true) {
                        backgroundFail(BackgroundError.InvalidRecipe, "Expected string recipe fields")
                    }
                }
                for (number in listOf(root["schema"], material?.get("hue_turn_u16"))) {
                    val primitive = number?.jsonPrimitive
                    if (primitive == null || primitive.isString || !primitive.content.matches(Regex("0|[1-9][0-9]*"))) {
                        backgroundFail(BackgroundError.InvalidRecipe, "Expected unsigned integer recipe fields")
                    }
                }
                json.decodeFromString<BackgroundRecipe>(text).also { it.validate() }
            } catch (failure: SerializationException) {
                backgroundFail(BackgroundError.InvalidRecipe, "Malformed background recipe")
            } catch (failure: IllegalArgumentException) {
                if (failure is BackgroundGenerationException) throw failure
                backgroundFail(BackgroundError.InvalidRecipe, "Malformed background recipe")
            }
        }

        /** Serde rejects duplicate fields; preserve that rejection before Json builds its map. */
        private fun rejectDuplicateFields(text: String) {
            var offset = 0
            fun malformed(): Nothing = backgroundFail(BackgroundError.InvalidRecipe, "Malformed or duplicate recipe fields")
            fun space() { while (offset < text.length && text[offset] in " \n\r\t") offset++ }
            fun string(): String {
                space()
                if (offset >= text.length || text[offset] != '"') malformed()
                val start = offset++
                while (offset < text.length) {
                    when (text[offset++]) {
                        '\\' -> { if (offset >= text.length) malformed(); offset++ }
                        '"' -> return json.decodeFromString<String>(text.substring(start, offset))
                    }
                }
                malformed()
            }
            fun objectFields(depth: Int) {
                if (depth > 2 || offset >= text.length || text[offset++] != '{') malformed()
                val keys = HashSet<String>()
                space()
                if (offset < text.length && text[offset] == '}') { offset++; return }
                while (true) {
                    val key = string()
                    if (!keys.add(key) || keys.size > 3) malformed()
                    space()
                    if (offset >= text.length || text[offset++] != ':') malformed()
                    space()
                    if (offset >= text.length) malformed()
                    when (text[offset]) {
                        '{' -> objectFields(depth + 1)
                        '"' -> string()
                        else -> {
                            val start = offset
                            while (offset < text.length && text[offset] !in ",} \n\r\t") offset++
                            if (offset == start) malformed()
                        }
                    }
                    space()
                    if (offset >= text.length) malformed()
                    when (text[offset++]) { '}' -> return; ',' -> Unit; else -> malformed() }
                }
            }
            space(); objectFields(1); space()
            if (offset != text.length) malformed()
        }
    }
}

@Serializable
data class StructureRecipe(
    val algorithm: String,
    val seed: String,
    @SerialName("source_rgba_sha256") val sourceRgbaSha256: String,
) {
    fun validate() {
        if (algorithm != BACKGROUND_STRUCTURE_ALGORITHM) {
            backgroundFail(BackgroundError.InvalidRecipe, "Unsupported structure algorithm")
        }
        if (sourceRgbaSha256 != BACKGROUND_SOURCE_SHA256) {
            backgroundFail(BackgroundError.SourceMismatch, "Canonical source identity does not match")
        }
        seedValue()
    }

    fun seedValue(): Long {
        if (seed.length != 8 || seed.any { it !in '0'..'9' && it !in 'a'..'f' }) {
            backgroundFail(BackgroundError.InvalidRecipe, "Seed must be eight lowercase hexadecimal digits")
        }
        return seed.toLong(16)
    }

    fun canonicalJson(): String {
        validate()
        return "{\"algorithm\":\"$algorithm\",\"seed\":\"$seed\",\"source_rgba_sha256\":\"$sourceRgbaSha256\"}"
    }

    fun identitySha256(): String = backgroundIdentity("ferrex-background-structure-v1", canonicalJson())

    companion object {
        fun create(seed: Long): StructureRecipe {
            if (seed !in 0..0xffff_ffffL) backgroundFail(BackgroundError.InvalidRecipe, "Seed is outside unsigned32")
            return StructureRecipe(BACKGROUND_STRUCTURE_ALGORITHM, seed.toString(16).padStart(8, '0'), BACKGROUND_SOURCE_SHA256)
        }
    }
}

@Serializable
data class MaterialRecipe(val algorithm: String, @SerialName("hue_turn_u16") val hueTurnU16: Int) {
    fun validate() {
        if (algorithm != BACKGROUND_MATERIAL_ALGORITHM || hueTurnU16 !in 0..65535) {
            backgroundFail(BackgroundError.InvalidRecipe, "Unsupported material algorithm or hue")
        }
    }

    fun canonicalJson(): String {
        validate()
        return "{\"algorithm\":\"$algorithm\",\"hue_turn_u16\":$hueTurnU16}"
    }

    fun identitySha256(): String = backgroundIdentity("ferrex-background-material-v1", canonicalJson())

    companion object {
        fun create(hueTurnU16: Int) = MaterialRecipe(BACKGROUND_MATERIAL_ALGORITHM, hueTurnU16).also { it.validate() }
    }
}

private fun backgroundIdentity(domain: String, canonical: String): String {
    val hash = MessageDigest.getInstance("SHA-256")
    hash.update(domain.toByteArray(Charsets.US_ASCII))
    hash.update(0.toByte())
    hash.update(canonical.toByteArray(Charsets.US_ASCII))
    return backgroundHex(hash.digest())
}

enum class BackgroundStage {
    Initialize, AdvectVelocity, Divergence, Pressure, Project, Displacement, Checkpoint, Transport, Material,
}

sealed interface BackgroundProgress {
    data object Complete : BackgroundProgress
    data class Pending(val stage: BackgroundStage, val completedRows: Int, val totalRows: Int) : BackgroundProgress
}
