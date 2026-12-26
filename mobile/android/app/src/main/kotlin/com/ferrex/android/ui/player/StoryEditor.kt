package com.ferrex.android.ui.player

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import com.ferrex.android.core.playback.StoryReview
import com.ferrex.android.core.playback.StoryScene
import com.ferrex.android.core.playback.StorySession
import com.ferrex.android.core.playback.validEditName

private fun preciseTime(at: Long) = "${storyTime(at)}.${(at % 1000).toString().padStart(3, '0')}"
private fun StoryScene.times() = "${preciseTime(start)} – ${preciseTime(end)}"

@Composable
private fun EditName(name: String, rename: (String) -> Unit) {
    val focus = LocalFocusManager.current
    OutlinedTextField(
        value = name, onValueChange = { if (it.encodeToByteArray().size <= 120) rename(it) },
        singleLine = true, label = { Text("Edit name") }, modifier = Modifier.fillMaxWidth(),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { focus.clearFocus() }),
    )
}

@Composable
internal fun StoryAuthoring(story: StorySession, initial: Modifier, tv: Boolean) {
    val cuts = story.cuts
    if (cuts != null) {
        Text("Choose a cut. Its scenes will be copied in playback order. Callbacks and watch progress stay with the original.")
        Button(story::back, initial) { Text("Back to draft") }
        for (cut in cuts) {
            OutlinedButton({ story.appendCut(cut) }, Modifier.fillMaxWidth().storyFocus(tv)) {
                Text("${cut.name} · ${storyTime(cut.duration)}", maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
        return
    }
    val draft = story.draft
    val start = draft.start
    val count = draft.scenes.size
    val now = story.pausedAt
    Text("Paused at ${preciseTime(now)}", style = MaterialTheme.typography.titleMedium)
    if (start == null) {
        Text("Mark a start, then reopen Story to mark the end. The draft stays here while this video is open.")
        if (count < 512) {
            Button(story::markStart, initial.testTag("story:start")) { Text("Start scene here") }
            OutlinedButton(story::markEnd, Modifier.fillMaxWidth().storyFocus(tv), enabled = now >= 500) {
                Text(if (now >= 12_000) "Add last 12 seconds" else "Add from the beginning")
            }
            if (story.canAppendReplay) OutlinedButton(
                story::appendReplay, Modifier.fillMaxWidth().storyFocus(tv).testTag("story:add-replay"),
            ) { Text("Add last replay") }
            OutlinedButton(story::browseCuts, Modifier.fillMaxWidth().storyFocus(tv).testTag("story:add-cut")) {
                Text("Add scenes from a saved cut")
            }
        } else Button(story::continueVideo, initial) { Text("Return to video") }
    } else {
        Text("Scene starts at ${preciseTime(start)}. It must last at least half a second.")
        Button(story::continueVideo, initial) { Text("Continue video") }
        OutlinedButton(story::markEnd, Modifier.fillMaxWidth().storyFocus(tv).testTag("story:end"),
            enabled = now - start >= 500) { Text("End scene here") }
    }
    if (count > 0) {
        Text("$count of 512 scenes · ${preciseTime(draft.scenes.sumOf { it.length })}",
            style = MaterialTheme.typography.titleMedium)
        draft.scenes.takeLast(3).forEachIndexed { index, scene ->
            val source = if (scene.source == 0) "This video" else "Other video ${scene.source}"
            Text("${count.coerceAtLeast(3) - 2 + index}.  $source · ${scene.times()}")
        }
    }
    if (start != null || count != 0) {
        OutlinedButton(story::undoMark, Modifier.fillMaxWidth().storyFocus(tv)) {
            Text(if (start != null) "Discard start mark" else "Remove last scene")
        }
    }
    if (start == null && count > 0) {
        EditName(draft.name) { draft.name = it }
        val named = validEditName(draft.name.trim())
        Text("A full edit plays every scene in the order added, with its own progress. Limit 12 hours.")
        OutlinedButton({ story.saveDraft(false) }, Modifier.fillMaxWidth().storyFocus(tv).testTag("story:save-edit"),
            enabled = named && draft.instructions(false) != null) { Text("Save full edit") }
        Text("For Show me why, add a trigger from this video last. Choose up to 12 earlier scenes totaling 90 seconds. Once watched, only those earlier scenes replay.")
        OutlinedButton({ story.saveDraft(true) }, Modifier.fillMaxWidth().storyFocus(tv).testTag("story:save-link"),
            enabled = named && draft.instructions(true) != null) { Text("Save as callback") }
    }
    if (start == null && count < 512) OutlinedButton(story::continueVideo, Modifier.fillMaxWidth().storyFocus(tv)) {
        Text("Return to video")
    }
    TextButton(story::back, Modifier.fillMaxWidth().storyFocus(tv)) {
        Text(if (story.edits == null) "Back to Story" else "Back to my edits")
    }
}

@Composable
internal fun StoryReviewChoices(story: StorySession, review: StoryReview, initial: Modifier) {
    val manifest = review.manifest
    val instructions = manifest.instructions
    val original = review.original
    Text("${instructions.scenes.size} scenes · ${manifest.editions.size} videos · ${instructions.links.size} callbacks")
    if (instructions.order.isNotEmpty()) Text("Full edit · ${preciseTime(manifest.duration())}")
    Button(story::back, initial) { Text("Cancel import") }
    when {
        review.needsComparison -> {
            Text("This file is a different cut. If your server has both cuts, it can compare picture and sound and suggest new times. Nothing is saved until you approve every scene.")
            OutlinedButton(story::compare, Modifier.fillMaxWidth()) { Text("Compare cuts") }
            return
        }
        original == null -> Text("Every source matches. Importing saves instructions to your account without playing any scenes.")
        else -> {
            val index = review.index
            Text("Check scene ${index + 1} of ${instructions.scenes.size}", style = MaterialTheme.typography.titleMedium)
            Text("Original    ${original.instructions.scenes[index].times()}")
            Text("This cut    ${instructions.scenes[index].times()}")
            if (index > 0) TextButton({ review.step(false) }, Modifier.fillMaxWidth()) { Text("Previous scene") }
            if (!review.reviewed) {
                OutlinedButton({ review.step(true) }, Modifier.fillMaxWidth()) { Text("Accept and review next scene") }
                return
            }
        }
    }
    EditName(review.name) { review.name = it }
    OutlinedButton(story::saveReview, Modifier.fillMaxWidth(), enabled = validEditName(review.name.trim())) {
        Text(if (original == null) "Save imported edit" else "Accept and save adapted edit")
    }
}
