package com.ferrex.android.ui.player

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.playback.StoryPause
import com.ferrex.android.core.playback.StorySession
import com.ferrex.android.core.playback.StoryShortcut
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.home.ProtectLibraryWindow

/** Show a single concrete invitation. The normal transport keeps focus. */
@Composable
internal fun StoryPauseCard(story: StorySession, tv: Boolean, modifier: Modifier = Modifier) {
    if (story.checkingEntry && !story.sharing) {
        Surface(modifier, shape = MaterialTheme.shapes.medium, tonalElevation = 4.dp) {
            Text("Checking earlier scenes…", Modifier.padding(12.dp), style = MaterialTheme.typography.bodyMedium)
        }
        return
    }
    val token = story.card ?: return
    val context = token.context
    val action = token.suggestion ?: return
    val label = when (action) {
        StoryShortcut.Explore -> "How Story works"
        StoryShortcut.Callback -> if (context?.authored == true) "Replay linked scene" else "Replay earlier line"
        StoryShortcut.Earlier -> "Recap earlier episodes…"
        StoryShortcut.Movie -> "Movie reminder…"
        else -> return
    }
    val detail = when {
        !story.enabled -> "Replay recent lines or revisit earlier scenes."
        context?.authored == true -> "A saved link starts here."
        action == StoryShortcut.Earlier -> "Choose what to include for this visit."
        action == StoryShortcut.Movie -> "Already seen the opening?"
        else -> null
    }
    val phrase = token.visiblePhrase
    ProtectLibraryWindow()
    Surface(modifier.widthIn(max = if (tv) 392.dp else 352.dp).fillMaxWidth()
        .testTag("story:pause"), shape = MaterialTheme.shapes.large,
        color = MaterialTheme.colorScheme.surface.copy(alpha = .94f), tonalElevation = 4.dp) {
        Row(verticalAlignment = Alignment.Top) {
            Column(Modifier.weight(1f).storyFocus(tv).testTag("story:seed").clickable(role = Role.Button, onClickLabel = label) {
                story.shortcut(token, action)
            }.padding(start = 14.dp, top = 8.dp, bottom = 8.dp)) {
                StoryLine(token.takeIf { action == StoryShortcut.Callback && context?.authored == false },
                    showWords = token.lineRevealed)
                if (detail != null) Text(detail, style = MaterialTheme.typography.bodyMedium,
                    maxLines = if (tv) 2 else 1, overflow = TextOverflow.Ellipsis)
                Text(label, color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.labelLarge,
                    maxLines = if (tv) 2 else 1, overflow = TextOverflow.Ellipsis)
            }
            Column(horizontalAlignment = Alignment.End) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (action != StoryShortcut.Explore) {
                        TextButton({ story.shortcut(token, StoryShortcut.Explore) },
                            Modifier.storyFocus(tv).testTag("story:explore")) { Text("More") }
                    }
                    IconButton({ story.dismissCard(token) }, Modifier.storyFocus(tv).testTag("story:dismiss")
                        .semantics { contentDescription = "Dismiss Story for this pause" }) {
                        BrowseIcon("close", size = 16.dp, tint = MaterialTheme.colorScheme.onSurface)
                    }
                }
                if (token.canRead) {
                    TextButton({ story.readLine(token) }, Modifier.storyFocus(tv).testTag("story:read-line")) {
                        Text("Read line")
                    }
                } else if (phrase != null) {
                    TextButton({ story.shortcut(token, StoryShortcut.Follow) },
                        Modifier.storyFocus(tv).testTag("story:quick-follow").widthIn(max = 156.dp)) {
                        Text("Follow “$phrase”", maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
    }
}

@Composable
internal fun StoryLine(token: StoryPause?, includeTitle: Boolean = true, showWords: Boolean = true) {
    val recurring = token?.context?.recurring
    val earlier = token?.context?.earlier
    val quote = earlier ?: token?.context?.line
    val origin = when {
        recurring != null -> "In scenes you’ve seen"
        quote == null -> null
        earlier == null -> "Just said"
        quote.season == null -> "Earlier"
        else -> "S${quote.season} E${quote.episode}"
    }
    val prefix = if (includeTitle) "Story" else null
    val heading = listOfNotNull(prefix, origin, quote?.let { storyTime(it.source) }).joinToString(" · ")
    if (heading.isNotEmpty()) Text(heading, style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (!showWords) return
    if (recurring != null) Text("“$recurring” came up in more than one scene.", style = MaterialTheme.typography.bodyMedium,
        maxLines = 4, overflow = TextOverflow.Ellipsis)
    if (quote != null) Text("“${quote.text}”", style = MaterialTheme.typography.bodyMedium,
        maxLines = if (includeTitle) 5 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis)
}
