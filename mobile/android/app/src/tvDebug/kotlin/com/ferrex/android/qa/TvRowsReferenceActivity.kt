package com.ferrex.android.qa

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import coil.ImageLoader
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.TvPosterEntry
import com.ferrex.android.tv.ui.TvRowDensity
import com.ferrex.android.tv.ui.review.TvFocusedLineAnchor
import com.ferrex.android.tv.ui.review.TvRowsReference
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.io.File
import java.util.UUID

/**
 * Debug-only rows reference. Extras: `rows` (2..5), `scrolled` (past Continue Watching),
 * `focus_card` (index of the drawn focused card) and `anchor` (`header` or `card`). Art comes
 * from the TV preview fixture in files/compact-tv-preview/fixture.json when it is present
 * (the format TvCompactQaActivity reads); otherwise cards show placeholders.
 */
class TvRowsReferenceActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val rows = intent.getIntExtra("rows", TvRowDensity.DefaultRows).coerceIn(TvRowDensity.Supported)
        val scrolled = intent.getBooleanExtra("scrolled", false)
        val focusCard = intent.getIntExtra("focus_card", 2).coerceIn(0, 23)
        val anchor = if (intent.getStringExtra("anchor") == "card") TvFocusedLineAnchor.AboveCard else TvFocusedLineAnchor.HeaderStart
        val fixture = rowsReferenceFixture(File(filesDir, "compact-tv-preview"))
        val loader = ImageLoader.Builder(this).build()
        val scope = ServerCacheScope.from("https://compact-tv-preview.invalid", "rows-reference")
        setContent {
            FerrexTheme(tv = true) {
                ModernBrowseTypography {
                    TvRowsReference(rows, fixture.posters, fixture.resumes, fixture.images, loader, scope,
                        scrolled = scrolled, focusedCard = focusCard, anchor = anchor)
                }
            }
        }
    }
}

private class RowsReferenceFixture(
    val posters: List<TvPosterEntry>,
    val resumes: List<TvPosterEntry>,
    val images: Map<ImageRequestKey, ImageResolution>,
)

private fun rowsReferenceFixture(dir: File): RowsReferenceFixture {
    val file = File(dir, "fixture.json")
    val rows = if (file.isFile) {
        runCatching { Json.parseToJsonElement(file.readText()).jsonArray.map { it.jsonObject } }.getOrDefault(emptyList())
    } else emptyList()
    val images = mutableMapOf<ImageRequestKey, ImageResolution>()
    fun image(row: JsonObject, field: String, category: BrowseImageCategory): ImageRequestKey? {
        val path = row[field]?.jsonPrimitive?.contentOrNull ?: return null
        val art = File(dir, path).takeIf { it.isFile } ?: return null
        val id = UUID.nameUUIDFromBytes("${row["id"]?.jsonPrimitive?.contentOrNull}:$field".toByteArray()).toString()
        val key = ImageRequestKey(id, category)
        images[key] = ImageResolution.Ready(key, art.toURI().toString(), "rows-reference-$field")
        return key
    }
    fun text(row: JsonObject?, field: String) = row?.get(field)?.jsonPrimitive?.contentOrNull
    val count = maxOf(rows.size, 12)
    val posters = List(count) { index ->
        val row = rows.getOrNull(index)
        val year = text(row, "year") ?: "${1990 + index}"
        val runtime = text(row, "runtime_minutes") ?: "${92 + index * 3}"
        TvPosterEntry(
            stableKey = "rows-reference:poster:$index",
            title = text(row, "title") ?: "Reference title ${index + 1}",
            subtitle = "$year • $runtime min",
            tertiary = null,
            imageKey = row?.let { image(it, "poster", BrowseImageCategory.Poster) },
            publicFallbackPath = null,
            route = null,
        )
    }
    val resumes = List(count) { index ->
        val row = rows.getOrNull(index)
        TvPosterEntry(
            stableKey = "rows-reference:resume:$index",
            title = text(row, "title") ?: "Reference title ${index + 1}",
            subtitle = if (index % 2 == 0) "S${index % 4 + 1} • E${index + 3} · Episode title" else "${1990 + index} · ${92 + index * 3} min",
            tertiary = "${12 + index * 7}m left",
            imageKey = null,
            publicFallbackPath = null,
            route = null,
            backdropKey = row?.let { image(it, "backdrop", BrowseImageCategory.Backdrop) },
            playbackLabel = "Resume · ${12 + index * 7} min left",
            progressFraction = (0.15f + index * 0.07f) % 0.95f,
        )
    }
    return RowsReferenceFixture(posters, resumes, images)
}
