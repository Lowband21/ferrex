package com.ferrex.android.ui.player

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.playback.StoryConfirmation
import com.ferrex.android.core.playback.StoryMode
import com.ferrex.android.core.playback.StorySession
import com.ferrex.android.core.playback.StoryShortcut
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.RereadAfterOutage
import com.ferrex.android.ui.components.storyVisibilityLabel

/** The short replay has no parent menu. A miss stays at the same
 * frame until the viewer explicitly chooses to seek or return. */
@Composable
private fun ExchangeNoticeContent(story: StorySession, tv: Boolean, first: FocusRequester) {
    val status = story.message
    Column(Modifier.verticalScroll(rememberScrollState()).padding(22.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("Replay exchange · CC", style = MaterialTheme.typography.titleLarge)
        Text(status ?: "Finding the last complete lines…",
            Modifier.semantics { liveRegion = LiveRegionMode.Polite }.testTag("story:exchange-notice"))
        if (story.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        Button(story::back, Modifier.fillMaxWidth().focusRequester(first).storyFocus(tv)) {
            Text(if (story.busy) "Cancel" else "Return to ${storyTime(story.pausedAt)}")
        }
        if (!story.busy) {
            if (story.pausedAt > 0) OutlinedButton(story::rewindInstead,
                Modifier.fillMaxWidth().storyFocus(tv).testTag("story:exchange-rewind"), enabled = story.canRewind) {
                Text(if (story.pausedAt >= 10_000) "Rewind 10 seconds" else "Go to the beginning")
            }
            if (story.pausedAt > 0 && !story.canRewind) {
                Text("Rewind is unavailable on this stream.", style = MaterialTheme.typography.bodySmall)
            }
            if (story.retryableExchange) TextButton(story::retryExchange, Modifier.fillMaxWidth().storyFocus(tv)) {
                Text("Try again")
            }
        }
    }
}

@Composable
internal fun ExchangeNotice(story: StorySession, tv: Boolean) {
    val first = remember { FocusRequester() }
    RemoteDialogFocus(tv, first)
    ExchangeNoticeContent(story, tv, first)
}

/** Keep actions mounted during a request. A short, fixed notice stays in
 * view even when the viewer is at the bottom of the list. */
@Composable
internal fun StoryActions(story: StorySession, tv: Boolean) {
    val token = story.moment
    val context = token?.context
    val confirmation = story.confirmation
    val first = remember(confirmation, story.busy) { FocusRequester() }
    val initial = Modifier.fillMaxWidth().focusRequester(first).storyFocus(tv)
    RemoteDialogFocus(tv, first)
    if (confirmation != null && token != null) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(22.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            val episodes = confirmation == StoryConfirmation.Earlier
            Text(if (episodes) "Include earlier episodes?" else "Seen through ${storyTime(story.pausedAt).padStart(5, '0')}?",
                style = MaterialTheme.typography.headlineSmall)
            if (episodes) {
                Text("Story can use up to six previous episodes this visit, including scenes you watched elsewhere.")
                Text("This can reveal scenes you missed. Your watch history won’t change.")
            } else {
                Text("Story may play just one short clip. For this reminder, it can use any earlier scene, even one you skipped. Your watch history won’t change.")
            }
            Button(story::back, initial) {
                Text(when {
                    story.recapAfterConfirm -> "Back to video"
                    episodes -> "Use only what I watched here"
                    else -> "Back to Story"
                })
            }
            OutlinedButton({ story.confirmExtra(token) }, Modifier.fillMaxWidth().storyFocus(tv)
                .testTag("story:confirm-extra")) {
                Text(when {
                    !episodes -> "Yes, play reminder"
                    story.recapAfterConfirm -> "Include and catch me up"
                    else -> "Include earlier episodes"
                })
            }
        }
        return
    }

    val checking = story.pauseSupported && context == null && token?.failed != true
    RereadAfterOutage { if (token?.failed == true) story.retryContext() }
    val status = when {
        story.busy -> "Preparing your request…"
        token?.failed == true -> "Couldn’t check this moment. Try an action or check again."
        checking -> if (story.includeEarlier) "Checking earlier episodes…" else "Checking this moment…"
        else -> context?.guidance(story.includeEarlier) ?: "Revisit scenes from the parts you’ve watched with Story on."
    }
    // Keep TV focus on a safe, stable button as new availability arrives.
    // Old servers retain the original first action.
    val focusBack = story.pauseSupported || story.busy
    val row = Modifier.fillMaxWidth().storyFocus(tv)
    Column(Modifier.padding(horizontal = 18.dp, vertical = 8.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("Story · ${storyTime(story.pausedAt)}", Modifier.weight(1f),
                style = MaterialTheme.typography.titleMedium)
            TextButton(story::back, (if (focusBack) Modifier.focusRequester(first) else Modifier).storyFocus(tv)) {
                Text(if (story.busy) "Cancel" else "Back to video")
            }
        }
        if (story.message == null) {
            val kind = when {
                story.busy || checking -> FeedbackKind.Progress
                token?.failed == true -> FeedbackKind.WarningToast
                else -> FeedbackKind.Toast
            }
            FerrexFeedback(status, kind = kind, testTag = "story:status")
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp)) {
            StoryLine(token, includeTitle = false)
            if (token?.failed == true || context?.retry == true) {
                OutlinedButton(story::retryContext, row.testTag("story:check"), enabled = !story.busy) { Text("Check again") }
            }
            if (story.includeEarlier) {
                OutlinedButton(story::onlyWatchedHere, row, enabled = !story.busy) { Text("Use only what I watched here") }
            } else if (token != null && story.canManage) {
                if (context?.canIncludeEarlier == true) {
                    OutlinedButton({ story.act(token, StoryShortcut.Earlier) }, row.testTag("story:earlier"),
                        enabled = !story.busy) { Text("I’ve seen earlier episodes…") }
                }
                if (context?.canRecapMovie == true) {
                    OutlinedButton({ story.act(token, StoryShortcut.Movie) }, row.testTag("story:movie"),
                        enabled = !story.busy) { Text("Movie reminder…") }
                }
            }
            if (context?.phrase != null) {
                OutlinedButton({ story.act(token, StoryShortcut.Follow) }, row.testTag("story:clue"),
                    enabled = !story.busy) { Text("Follow “${context.phrase}”") }
            }
            if (story.pauseSupported) {
                StoryAction(context?.replayLabel ?: "Replay last few seconds", "recent",
                    context?.reason(StoryMode.Recent), story.busy, tv) { story.preview(StoryMode.Recent) }
            }
            StoryAction(if (context?.suggestions == null || context.earlierUnavailable) "Show me why" else "Choose a clue", "callback",
                context?.reason(StoryMode.Callback), story.busy, tv,
                if (focusBack) Modifier else Modifier.focusRequester(first)) { story.preview(StoryMode.Callback) }
            StoryAction("Catch me up", "recap", context?.reason(StoryMode.Recap), story.busy, tv) {
                story.preview(StoryMode.Recap)
            }
            StoryAction("Browse story threads", "threads", context?.browseReason, story.busy, tv, click = story::browseThreads)
            val reason = context?.reason(StoryMode.Thread, story.query)
            OutlinedTextField(
                value = story.query, onValueChange = story::changeQuery, modifier = Modifier.fillMaxWidth(),
                enabled = !story.busy && context?.searchReason == null, singleLine = true,
                label = { Text("Name or phrase") }, placeholder = { Text("Leave blank for the last few lines") },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { if (reason == null) story.preview(StoryMode.Thread) }),
            )
            StoryAction("Follow this thread", "follow", reason, story.busy, tv) { story.preview(StoryMode.Thread) }
            if (story.more != null) OutlinedButton({ story.preview(StoryMode.Thread, next = true) },
                row, enabled = !story.busy) { Text("More from this thread") }
            if (story.canManage) {
                if (story.draft.scenes.isNotEmpty()) Text("Your draft is kept while this video is open.")
                OutlinedButton(story::listEdits, row.testTag("story:edits"), enabled = !story.busy) { Text("My story edits") }
            }
            if (story.pauseSupported) StoryVisibility(story, tv)
            if (story.canManage) TextButton(story::confirmErase, row, enabled = !story.busy) { Text("Turn off Story…") }
            TextButton(story::back, row) { Text(if (story.busy) "Cancel request" else "Back to video") }
        }
    }
}

@Composable
internal fun StoryVisibility(story: StorySession, tv: Boolean) {
    TextButton({ story.hideOnPause(!story.hiddenOnPause) }, Modifier.fillMaxWidth().storyFocus(tv)
        .testTag("story:visibility"), enabled = !story.busy) { Text(storyVisibilityLabel(story.hiddenOnPause)) }
    Text("Hiding the card keeps Story and your history unchanged.", style = MaterialTheme.typography.bodySmall)
}

/** Disabled buttons remain disabled. Their explanation is visible to touch
 * users and forms a focus stop for a remote or assistive technology. */
@Composable
private fun StoryAction(label: String, tag: String, reason: String?, busy: Boolean, tv: Boolean,
    modifier: Modifier = Modifier, click: () -> Unit) {
    val explanation = if (reason != null && tv) Modifier.storyFocus(true)
        .semantics { contentDescription = "$label. $reason" }.focusable() else Modifier
    Column(explanation) {
        OutlinedButton(click, modifier.fillMaxWidth().storyFocus(tv).testTag("story:$tag"),
            enabled = !busy && reason == null) { Text(label) }
        if (reason != null) Text(reason, Modifier.padding(horizontal = 10.dp).testTag("story:$tag-reason"),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
