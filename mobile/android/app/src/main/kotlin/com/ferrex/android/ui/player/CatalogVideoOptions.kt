package com.ferrex.android.ui.player

import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import com.ferrex.android.core.browse.CatalogStream
import com.ferrex.android.core.playback.RenderedVideo
import com.ferrex.presentation.core.DialogueTrack
import com.ferrex.presentation.ffi.selectDialogue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runInterruptible
import org.json.JSONObject

private data class Option(
    val number: Int, val name: String, val candidate: DialogueTrack?,
)

private data class Menu(val audio: List<Option>, val words: List<Option>, val fonts: Int)

private fun JSONObject.choices(key: String): List<Option> {
    val items = getJSONArray(key)
    return (0 until minOf(512, items.length())).map { i ->
        val t = items.getJSONObject(i)
        val number = t.getInt("number")
        val external = key == "subtitles" && t.optBoolean("external")
        require(if (external) number >= 0x40000000 else number in 1..999999)
        val language = t.optString("language").takeIf { it.isNotBlank() }
        val title = t.optString("title").take(120).takeIf { it.isNotBlank() }
        val name = listOfNotNull(language, title, t.getString("codec"), if (external) "Sidecar" else "Track $number").joinToString(" · ")
        val suitable = !t.optBoolean("commentary") && !t.optBoolean("visual_impaired")
        Option(number, name, if (!suitable) null else DialogueTrack(number.toString(), language, title,
            t.optBoolean("default"), t.optBoolean("forced")))
    }
}

@Composable
internal fun CatalogVideoOptions(
    stream: CatalogStream, current: RenderedVideo?, code: String?,
    dismiss: () -> Unit, select: (RenderedVideo?) -> Unit,
) {
    var menu by remember(stream) { mutableStateOf<Menu?>(null) }
    var error by remember(stream) { mutableStateOf(false) }
    var height by remember(stream) { mutableIntStateOf(current?.height ?: 0) }
    var audio by remember(stream) { mutableIntStateOf(current?.audio ?: 0) }
    var words by remember(stream) { mutableIntStateOf(current?.subtitles ?: 0) }
    var warning by remember(stream) { mutableStateOf<String?>(null) }
    LaunchedEffect(stream) {
        try {
            val options = runInterruptible(Dispatchers.IO) {
                val data = stream.network.videoAsset(stream.plan, stream.playback.part, "options")
                val body = JSONObject(data.bytes.toString(Charsets.UTF_8))
                Menu(body.choices("audio"), body.choices("subtitles"), body.optInt("fonts"))
            }
            if (current == null && code != null) {
                val choice = selectDialogue(code, options.audio.mapNotNull { it.candidate },
                    options.words.mapNotNull { it.candidate })
                audio = choice?.audio?.toIntOrNull() ?: 0
                words = choice?.subtitle?.toIntOrNull() ?: 0
                if (choice?.missingDialogue == true || choice?.missingAudio == true) {
                    warning = "Your preferred tracks are incomplete. Check the selections below."
                }
            }
            if (stream.current()) menu = options else error = true
        } catch (c: CancellationException) { throw c }
        catch (_: Exception) { error = true }
    }
    AlertDialog(onDismissRequest = dismiss, title = { Text("Picture and sound") },
        confirmButton = {
            TextButton(enabled = menu != null, onClick = { select(RenderedVideo(height, audio, words)) }) {
                Text("Use server")
            }
        }, dismissButton = { TextButton(onClick = dismiss) { Text("Cancel") } },
        text = {
            val data = menu
            LazyColumn {
                item { TextButton(onClick = { select(null) }) { Text("Play original on this device") } }
                if (error) item { Text("Server conversion unavailable. Original playback is still an option.") }
                else if (data == null) item { Text("Reading tracks…") }
                else {
                    item {
                        Text("Server video uses H.264 SDR and AAC with up to two channels. Selected subtitles are drawn into the picture.")
                        if (data.fonts > 0) Text("Embedded fonts available · " + data.fonts)
                        warning?.let { Text(it) }
                        Text("Video quality", style = MaterialTheme.typography.titleMedium)
                    }
                    items(listOf(0, 1080, 720, 360)) { value ->
                        TextButton(onClick = { height = value }) {
                            Text((if (value == height) "✓ " else "") + RenderedVideo(value,0,0).label)
                        }
                    }
                    item { Text("Sound", style = MaterialTheme.typography.titleMedium) }
                    items(listOf(Option(0, "Main audio", null)) + data.audio) { row ->
                        TextButton(onClick = { audio = row.number }) {
                            Text((if (audio == row.number) "✓ " else "") + row.name)
                        }
                    }
                    item { Text("Subtitles", style = MaterialTheme.typography.titleMedium) }
                    items(listOf(Option(0, "Off", null)) + data.words) { row ->
                        TextButton(onClick = { words = row.number }) {
                            Text((if (words == row.number) "✓ " else "") + row.name)
                        }
                    }
                }
            }
        })
}
