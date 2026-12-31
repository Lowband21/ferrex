package com.ferrex.android.ui.player

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.playback.FilmView
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.connectivity.FilmDetail
import com.ferrex.connectivity.FilmQuality
import com.ferrex.connectivity.FilmScale
import com.ferrex.connectivity.FilmSource
import kotlinx.coroutines.delay

/** What the player shows about a film on request. */
internal enum class FilmPanel { Quality, Details }

/** What the connection does not carry, or what does not come at all. */
private val Beyond get() = ModernBrowseTheme.Unseen

/** What the line leaves for Auto in front of it. */
private val AutoWidth = 72.dp
/** Around the word itself, which begins where the time does below it. */
private val AutoMargin = 11.dp
private val ScaleHeight = 74.dp
/** Of what the connection carries, in words. */
private val LabelWidth = 100.dp

/** How long a film says that it is converted, once it begins. */
private const val NOTE_MS = 6_000L

/**
 * The qualities of a film along a line, few bits a second at the left. The accent goes as far as the connection does.
 * [focused] is where a remote control is.
 */
@Composable
internal fun QualityScale(film: FilmScale, onChoose: (FilmQuality) -> Unit, modifier: Modifier = Modifier, focused: FilmQuality? = null) =
    ModernBrowseTypography {
        BoxWithConstraints(modifier.fillMaxWidth()) {
            val wide = maxWidth
            val length = wide - AutoWidth
            fun place(at: UInt): Dp = AutoWidth + length * (at.toFloat() / 1_000)
            // No two steps are closer than this.
            val room = length * .155f
            // Too close for what is known about the connection to stand among them.
            val narrow = room < LabelWidth
            val reach = film.connection?.at

            @Composable fun Bar(x: Dp, width: Dp, height: Dp, color: Color) =
                Box(Modifier.offset(x, (ScaleHeight - height) / 2).size(width, height).background(color))
            fun Modifier.choice(quality: FilmQuality, name: String) = height(ScaleHeight)
                .then(if (focused == quality) Modifier.border(2.dp, ModernBrowseTheme.Teal, RoundedCornerShape(4.dp)) else Modifier)
                .selectable(film.chosen == quality, role = Role.RadioButton) { onChoose(quality) }
                .semantics { contentDescription = name }

            Box(Modifier.fillMaxWidth().height(if (narrow && film.connection != null) ScaleHeight + 16.dp else ScaleHeight)) {
                Bar(AutoWidth, length, 1.dp, Color.White.copy(alpha = .4f))
                if (reach != null) Bar(AutoWidth, place(reach) - AutoWidth, 3.dp, ModernBrowseTheme.Teal)

                val automatic = film.chosen == FilmQuality.AUTO
                Box(Modifier.offset(x = -AutoMargin).width(AutoWidth * .75f).choice(FilmQuality.AUTO, "Automatic quality"),
                    contentAlignment = Alignment.Center) {
                    ScaleText("Auto", if (automatic) ModernBrowseTheme.Teal else ModernBrowseTheme.Text, 14, automatic)
                }
                for (step in film.steps) {
                    val marked = step.plays || step.quality == film.chosen
                    val beyond = reach != null && step.at > reach
                    val color = when { marked -> ModernBrowseTheme.Teal; beyond -> Beyond; else -> ModernBrowseTheme.Text }
                    val x = place(step.at)
                    if (step.plays) Bar(x - 1.5.dp, 3.dp, 15.dp, color) else Bar(x - .5.dp, 1.dp, 11.dp, color)
                    val spoken = listOfNotNull(step.name, step.about, step.rate?.let { "$it megabits a second" }, "plays now".takeIf { step.plays })
                    Box(Modifier.offset(x - room / 2).width(room).choice(step.quality, spoken.joinToString(", "))) {
                        ScaleText(listOfNotNull(step.name, step.about?.takeIf { room >= 130.dp }).joinToString(" · "), color, 14, marked,
                            Modifier.align(Alignment.TopCenter).padding(top = 9.dp))
                        ScaleText(step.rate?.let { if (step.quality == FilmQuality.ORIGINAL) "$it Mb/s" else it }.orEmpty(),
                            if (beyond && !marked) Beyond else ModernBrowseTheme.Muted, 12,
                            modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 11.dp))
                    }
                }
                film.connection?.let { connection ->
                    val at = if (narrow) place(connection.at) else connection.labelAt?.let(::place)
                    Row(Modifier.offset(at?.let { (it - LabelWidth / 2).coerceIn(AutoWidth, wide - LabelWidth) } ?: (wide - 13.dp),
                        if (narrow) 66.dp else 46.dp)
                        .then(if (at == null) Modifier else Modifier.width(LabelWidth).wrapContentWidth(unbounded = true)),
                        horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                        BrowseIcon("wifi", size = 13.dp, tint = ModernBrowseTheme.Teal)
                        if (at != null) ScaleText("${connection.rate} here", ModernBrowseTheme.Teal, 12)
                    }
                }
            }
        }
    }

/** Takes more room than its place has, when it needs it. */
@Composable
private fun ScaleText(text: String, color: Color, size: Int, strong: Boolean = false, modifier: Modifier = Modifier) = Text(text,
    modifier.wrapContentWidth(unbounded = true).clearAndSetSemantics {}, color = color, maxLines = 1, softWrap = false,
    fontWeight = if (strong) FontWeight.SemiBold else FontWeight.Normal,
    style = MaterialTheme.typography.bodySmall.copy(fontSize = size.sp, lineHeight = (size + 4).sp))

/** The same for a remote control: left and right move along the line, up leaves it, and OK chooses. */
@Composable
internal fun RemoteQualityScale(film: FilmScale, onChoose: (FilmQuality) -> Unit, modifier: Modifier = Modifier,
    focus: FocusRequester = remember { FocusRequester() }, onUp: () -> Unit = {}) {
    val choices = listOf(FilmQuality.AUTO) + film.steps.map { it.quality }
    var place by remember { mutableIntStateOf(choices.indexOf(film.chosen).coerceAtLeast(0)) }
    val at = place.coerceAtMost(choices.lastIndex)
    var here by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { focus.requestFocus() }
    QualityScale(film, onChoose, modifier.focusRequester(focus).onFocusChanged { here = it.isFocused }.onKeyEvent { event ->
        val down = event.type == KeyEventType.KeyDown
        when (event.key) {
            Key.DirectionLeft -> if (down) place = (at - 1).coerceAtLeast(0)
            Key.DirectionRight -> if (down) place = (at + 1).coerceAtMost(choices.lastIndex)
            Key.DirectionUp -> if (down) onUp()
            Key.DirectionDown -> Unit
            Key.DirectionCenter, Key.Enter, Key.NumPadEnter -> if (!down) onChoose(choices[at])
            else -> return@onKeyEvent false
        }
        true
    }.focusable(), choices[at].takeIf { here })
}

/**
 * The files that can play the title, with a mark at the one that does. One that does not come can be picked as well, which
 * tries it again. A remote control moves along the [rows], and [below] the last of them.
 */
@Composable
internal fun FilmSources(sources: List<FilmSource>, onPick: (String) -> Unit, modifier: Modifier = Modifier,
    rows: List<FocusRequester> = emptyList(), below: () -> Unit = {}) = ModernBrowseTypography {
    Column(modifier.widthIn(max = 440.dp).background(ModernBrowseTheme.Canvas).verticalScroll(rememberScrollState())
        .selectableGroup().padding(vertical = 10.dp)) {
        Text("Source", Modifier.padding(horizontal = 18.dp, vertical = 4.dp).semantics { heading() }, color = ModernBrowseTheme.Muted,
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp))
        sources.forEachIndexed { index, source ->
            key(source.file) {
                val row = if (index in rows.indices) Modifier.remoteRow(rows, index, below) else Modifier
                val beyond = source.trouble != null
                val color = when { source.plays -> ModernBrowseTheme.Teal; beyond -> Beyond; else -> ModernBrowseTheme.Text }
                val weight = if (source.plays) FontWeight.SemiBold else FontWeight.Normal
                val style = MaterialTheme.typography.bodySmall.copy(fontSize = 14.sp, lineHeight = 18.sp, fontWeight = weight)
                Row(row.fillMaxWidth().heightIn(min = 48.dp)
                    .selectable(source.plays, role = Role.RadioButton) { onPick(source.file) }
                    .padding(horizontal = 18.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(if (source.plays) "✓" else "", Modifier.width(24.dp).clearAndSetSemantics {}, style = style, color = color)
                    Column(Modifier.weight(1f)) {
                        Text(source.name, style = style, color = color)
                        val line = source.trouble ?: listOfNotNull(source.cut, source.about.ifEmpty { null }).joinToString(" · ")
                        if (line.isNotEmpty()) Text(line, color = if (beyond) Beyond else ModernBrowseTheme.Muted,
                            style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.sp))
                    }
                }
            }
        }
    }
}

/** Shows where the remote is, and keeps it among the [rows] until it leaves them [below]. */
@Composable
private fun Modifier.remoteRow(rows: List<FocusRequester>, index: Int, below: () -> Unit): Modifier {
    var focused by remember { mutableStateOf(false) }
    // It can be focused right after somebody has touched the screen as well.
    return focusRequester(rows[index]).focusProperties { canFocus = true }.onFocusChanged { focused = it.isFocused }
        .then(if (focused) Modifier.border(2.dp, ModernBrowseTheme.Teal, RoundedCornerShape(4.dp)) else Modifier)
        .onKeyEvent { event ->
            val down = event.type == KeyEventType.KeyDown
            when (event.key) {
                Key.DirectionUp -> if (down) rows.getOrNull(index - 1)?.requestFocus()
                Key.DirectionDown -> if (down) rows.getOrNull(index + 1)?.requestFocus() ?: below()
                Key.DirectionLeft, Key.DirectionRight -> Unit
                else -> return@onKeyEvent false
            }
            true
        }
}

/** Everything there is to choose about a film for a remote control: its sources, and the line of qualities below them. */
@Composable
internal fun RemoteFilmChoices(film: FilmView, onPick: (String) -> Unit, onChoose: (FilmQuality) -> Unit, modifier: Modifier = Modifier) {
    val sources = film.sources
    val line = remember { FocusRequester() }
    val rows = remember(sources.size) { List(sources.size) { FocusRequester() } }
    LaunchedEffect(film.scale == null, sources.isEmpty()) {
        if (film.scale != null) line.requestFocus()
        else rows.getOrNull(sources.indexOfFirst { it.plays }.coerceAtLeast(0))?.requestFocus()
    }
    Column(modifier) {
        if (sources.isNotEmpty()) FilmSources(sources, onPick, Modifier.weight(1f, fill = false).align(Alignment.End), rows) {
            if (film.scale != null) line.requestFocus()
        }
        film.scale?.let { RemoteQualityScale(it, onChoose, focus = line) { rows.lastOrNull()?.requestFocus() } }
    }
}

/** What a button says that plays the title from here. */
internal val FilmSource.playLabel get() = "Play from " + if (name == "This server") "this server" else name

/** A few words that say what the server makes of the film: when it begins or goes on in another form, and with the controls. */
@Composable
internal fun FilmNote(note: String?, controlsVisible: Boolean, modifier: Modifier = Modifier) {
    var fresh by remember { mutableStateOf(false) }
    LaunchedEffect(note) {
        fresh = note != null
        delay(NOTE_MS)
        fresh = false
    }
    if (note == null || !fresh && !controlsVisible) return
    ModernBrowseTypography {
        Row(modifier.background(Brush.horizontalGradient(listOf(ModernBrowseTheme.Canvas.copy(alpha = .72f), Color.Transparent)))
            .padding(start = 8.dp, end = 40.dp, top = 6.dp, bottom = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            BrowseIcon("convert", size = 14.dp)
            Text(note, style = MaterialTheme.typography.bodySmall.copy(fontSize = 14.sp), color = ModernBrowseTheme.Text, maxLines = 1,
                overflow = TextOverflow.Ellipsis)
        }
    }
}

/** One line for each thing there is to know about what plays, and a way to [close] it for whoever has no Back button. */
@Composable
internal fun FilmDetails(details: List<FilmDetail>, modifier: Modifier = Modifier, close: @Composable () -> Unit = {}) = ModernBrowseTypography {
    Row(modifier.widthIn(max = 440.dp).background(ModernBrowseTheme.Canvas)) {
        Column(Modifier.weight(1f).padding(horizontal = 18.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(7.dp)) {
            for (one in details) Row(Modifier.semantics(mergeDescendants = true) {}) {
                val style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp)
                Text(one.label, Modifier.width(76.dp), style = style, color = ModernBrowseTheme.Muted)
                Text(one.value, Modifier.weight(1f), style = style, color = ModernBrowseTheme.Text)
            }
        }
        close()
    }
}

/** The same for a remote control. OK closes it, as Back does. */
@Composable
internal fun RemoteFilmDetails(details: List<FilmDetail>, onClose: () -> Unit, modifier: Modifier = Modifier) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    FilmDetails(details, modifier.focusRequester(focus).onKeyEvent { event ->
        when (event.key) {
            Key.DirectionCenter, Key.Enter, Key.NumPadEnter -> if (event.type == KeyEventType.KeyUp) onClose()
            Key.DirectionLeft, Key.DirectionRight, Key.DirectionUp, Key.DirectionDown -> Unit
            else -> return@onKeyEvent false
        }
        true
    }.focusable())
}
