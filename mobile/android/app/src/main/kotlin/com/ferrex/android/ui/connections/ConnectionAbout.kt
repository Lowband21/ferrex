package com.ferrex.android.ui.connections

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexFeedbackHost
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.components.FeedbackKind
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.core.search.ConnectionPage
import com.ferrex.android.core.search.ConnectionProfile
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

private val ConnectionProfile.count: String
    get() = if (titleCount == 1) "1 title in your library" else "$titleCount titles in your library"

internal fun ConnectionProfile.summary(): String {
    val years = age?.let { if (died == null) "Age $it" else "Died aged $it" }
    if (years == null && birthplace != null) return "Born in $birthplace"
    return listOfNotNull(years, birthplace).ifEmpty { listOfNotNull(department, count) }.joinToString(" · ")
}

/** The person, the job on this particular title, and the original portrait
 * stay together. Even a person with no other titles can open About. */
@Composable
internal fun ConnectionAbout(
    entry: ConnectionEntry,
    tv: Boolean,
    name: String,
    profile: ConnectionProfile,
    current: () -> Boolean,
    action: Modifier = Modifier,
    credit: String? = null,
    stacked: Boolean = false,
    // Title pages on TV use the same remote control as the other items
    // in their rail, including while Android is still in touch mode.
    titleButton: (@Composable (() -> Unit) -> Unit)? = null,
    portrait: (@Composable () -> Unit)? = null,
) {
    val query = profile.about ?: return
    if (!entry.current() || !current()) return
    var showing by remember(entry, profile.id) { mutableStateOf(false) }
    var caption by remember(entry, profile) { mutableStateOf(profile.summary()) }
    val open: () -> Unit = { if (entry.current() && current()) showing = true }
    val button: @Composable () -> Unit = {
        if (titleButton != null) titleButton(open)
        else Choice("About", action.testTag("person-about"), context = name, icon = "forward", press = open)
    }
    if (stacked || LocalDensity.current.fontScale >= 1.45f) {
        Column(Modifier.fillMaxWidth()) {
            Text(caption, color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
            button()
        }
    } else {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(caption, Modifier.weight(1f), color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
            button()
        }
    }
    if (!showing) return
    // Request the biography only for an explicit opening. Dismissing the
    // window cancels its read and drops the full page including its routes.
    key(entry, profile.id, query) {
        var reply by remember { mutableStateOf<ConnectionPage?>(null) }
        var failed by remember { mutableStateOf(false) }
        var refresh by remember { mutableIntStateOf(0) }
        val stillHere by rememberUpdatedState(current)
        LaunchedEffect(refresh) {
            if (!entry.current() || !stillHere()) return@LaunchedEffect
            val loaded = try {
                entry.reader.page(entry.scope, query)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            }
            if (!entry.current() || !stillHere()) return@LaunchedEffect
            val person = loaded?.profile
            if (person == null || person.id != profile.id) failed = true
            else {
                reply = loaded
                caption = person.summary()
            }
        }
        val close = { showing = false }
        ProfileWindow(tv, close) {
            if (entry.current() && current()) {
                FerrexFeedbackHost(tv) {
                    ProfileDetails(tv, name, reply?.profile ?: profile, credit, portrait,
                        reply?.libraryTitles().orEmpty(), failed, { failed = false; refresh++ }, close)
                }
            }
        }
    }
}

private fun ConnectionPage.libraryTitles(): List<String> = groups.asSequence().filter { it.kind == "credits" }
    .flatMap { it.items.asSequence() }.filter { it.open != null && it.title.isNotBlank() }
    .distinctBy { it.open?.id }.take(6).map { it.title }.toList()

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ProfileWindow(tv: Boolean, close: () -> Unit, content: @Composable () -> Unit) {
    val density = LocalDensity.current
    if (tv) {
        Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            CompositionLocalProvider(LocalDensity provides density) {
                ModernBrowseTypography {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.CenterEnd) {
                        Surface(Modifier.widthIn(max = 460.dp).fillMaxWidth().fillMaxHeight(),
                            color = Colors.Drawer, contentColor = Colors.Text, content = content)
                    }
                }
            }
        }
    } else {
        ModalBottomSheet(onDismissRequest = close, containerColor = Colors.Drawer, contentColor = Colors.Text,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
            CompositionLocalProvider(LocalDensity provides density) {
                ModernBrowseTypography { content() }
            }
        }
    }
}

/** Keep Done reachable even for a multi-page biography. The remote scrolls
 * the copy directly, including when no other control can take focus. */
@Composable
private fun ProfileDetails(
    tv: Boolean, name: String, profile: ConnectionProfile, credit: String?, portrait: (@Composable () -> Unit)?,
    titles: List<String>, failed: Boolean, retry: () -> Unit, close: () -> Unit,
) {
    val done = remember { FocusRequester() }
    val scroll = rememberScrollState()
    val jobs = rememberCoroutineScope()
    RemoteDialogFocus(tv, done)
    Column(Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
        .testTag("person-profile").semantics { paneTitle = "About $name" }
        .onPreviewKeyEvent { event ->
            if (!tv || event.type != KeyEventType.KeyDown || scroll.maxValue <= 0) return@onPreviewKeyEvent false
            val sign = when (event.key) {
                Key.DirectionDown -> 1
                Key.DirectionUp -> -1
                else -> return@onPreviewKeyEvent false
            }
            jobs.launch { scroll.animateScrollTo(scroll.value + sign * scroll.viewportSize * 2 / 3) }
            true
        }.padding(horizontal = if (tv) 24.dp else 18.dp)) {
        Column(Modifier.weight(1f, fill = tv).fillMaxWidth().verticalScroll(scroll)
            .padding(top = if (tv) 28.dp else 2.dp, bottom = 18.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically) {
                if (portrait != null) portrait() else {
                    Box(Modifier.size(58.dp).background(Colors.Teal.copy(alpha = .12f), CircleShape),
                        contentAlignment = Alignment.Center) {
                        Text(initials(name), fontWeight = FontWeight.SemiBold, color = Colors.Text,
                            style = MaterialTheme.typography.titleMedium)
                    }
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    profile.department?.let { Text(it, color = Colors.Teal, fontWeight = FontWeight.SemiBold) }
                    Text(name, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineSmall,
                        fontWeight = FontWeight.Bold)
                }
            }
            credit?.let { Text(it) }
            if (profile.born != null || profile.died != null || profile.birthplace != null) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    profile.born?.let { Fact("Born", it, profile.age.takeIf { profile.died == null }) }
                    profile.died?.let { Fact("Died", it, profile.age) }
                    profile.birthplace?.let { Fact("Birthplace", it) }
                }
            }
            if (!profile.biography.isNullOrBlank()) {
                HorizontalDivider(color = Colors.Muted.copy(alpha = .25f))
                Heading("Biography")
                Text(profile.biography)
            } else if (profile.about == null) {
                Text("No biography available.", color = Colors.Muted)
            }
            HorizontalDivider(color = Colors.Muted.copy(alpha = .25f))
            Heading(profile.count)
            if (titles.isNotEmpty()) Text(titles.joinToString(" · ") +
                (if (profile.titleCount > titles.size) " …" else ""), color = Colors.Muted)
            if (failed) FerrexFeedback("Couldn’t load the profile.", action = FerrexStatusAction("Try again", rereads = true, onClick = retry))
            else if (profile.about != null) FerrexFeedback("Loading profile…", kind = FeedbackKind.Progress)
        }
        Row(Modifier.fillMaxWidth().padding(vertical = if (tv) 12.dp else 4.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Spacer(Modifier.weight(1f))
            if (tv && scroll.canScrollForward) Text("↓ More", color = Colors.Muted, style = MaterialTheme.typography.labelMedium)
            Choice("Done", Modifier.focusRequester(done), prominent = true, press = close)
        }
    }
}

@Composable
private fun Heading(text: String) {
    Text(text, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
}

@Composable
private fun Fact(key: String, value: String, age: Int? = null) {
    val text = value + (age?.let { " (age $it)" } ?: "")
    if (LocalDensity.current.fontScale >= 1.3f) {
        Text(key, color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
        Text(text, style = MaterialTheme.typography.bodyMedium)
    } else {
        Row(Modifier.semantics(mergeDescendants = true) {}, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(key, Modifier.widthIn(min = 84.dp), color = Colors.Muted, style = MaterialTheme.typography.bodyMedium)
            Text(text, style = MaterialTheme.typography.bodyMedium)
        }
    }
}
