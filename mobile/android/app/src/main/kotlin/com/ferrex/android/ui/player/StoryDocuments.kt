package com.ferrex.android.ui.player

import android.content.ContentResolver
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.ui.platform.LocalContext
import com.ferrex.android.core.playback.StoryDocument
import com.ferrex.android.core.playback.StoryDocumentProblem
import com.ferrex.android.core.playback.StoryManifest
import com.ferrex.android.core.playback.StorySession
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

/** Temporary URI grants only. No filenames, local paths, content or grants
 * are retained by the player after this operation. */
@Composable
internal fun StoryDocumentPicker(story: StorySession, request: StoryDocument) {
    val resolver = LocalContext.current.applicationContext.contentResolver
    key(request) {
        val result: (Uri?) -> Unit = { uri ->
            if (uri == null) story.documentResult(request, null)
            else story.documentResult(request) {
                withContext(Dispatchers.IO) { access(resolver, uri, request, story) }
            }
        }
        val open = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument(), result)
        val create = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json"), result)
        LaunchedEffect(request) {
            try {
                if (request.bytes == null) open.launch(arrayOf("application/json", "text/plain", "application/octet-stream"))
                else create.launch("story-edit.json")
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                story.documentResult(request) { throw StoryDocumentProblem("Files is unavailable on this device.") }
            }
        }
    }
}

private suspend fun access(
    resolver: ContentResolver, uri: Uri, request: StoryDocument, story: StorySession,
): StoryManifest? {
    val bytes = request.bytes
    try {
        currentCoroutineContext().ensureActive()
        require(uri.scheme == ContentResolver.SCHEME_CONTENT && story.documentGrantCurrent())
        if (bytes == null) {
            return requireNotNull(resolver.openInputStream(uri)).use { StoryManifest.read(it) }
        }
        requireNotNull(resolver.openOutputStream(uri, "wt")).use { output ->
            currentCoroutineContext().ensureActive()
            require(story.documentGrantCurrent())
            output.write(bytes)
        }
        return null
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        throw StoryDocumentProblem(if (bytes == null) "Choose a valid version 1 Story file no larger than 256 KiB."
            else "Could not write the Story file.")
    }
}
