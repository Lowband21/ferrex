package com.ferrex.android.ui.player

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.ScrollState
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
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Density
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
import com.ferrex.connectivity.FilmStep
import kotlinx.coroutines.delay

/** What the player shows about a film on request. */
internal enum class FilmPanel { Quality, Details }

/** What the connection does not carry, or what does not come at all. */
private val Beyond get() = ModernBrowseTheme.Unseen

/** What the line leaves for Auto in front of it. */
private val AutoWidth = 72.dp
/** Around the word itself, which begins where the time does below it. */
private val AutoMargin = 11.dp
/** Of the line with the words above and below it, and how much of that the words are. */
private val ScaleHeight = 74.dp
private val WordsHeight = 34.dp
/** About as wide as one letter of the words above the line. */
private val LetterWidth = 8.5.dp
/** Of what the connection carries, in words. */
private val LabelWidth = 100.dp

/** Over this much, a list that goes on beyond its edge fades. */
private val ListFade = 18.dp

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
            fun name(step: FilmStep) = listOfNotNull(step.name, step.about?.takeIf { room >= 130.dp }).joinToString(" · ")
            // Larger letters grow for as long as the words beside each other stay apart.
            val apart = film.steps.zipWithNext { one, next ->
                (place(next.at) - place(one.at)) / (LetterWidth * (name(one).length + name(next).length) / 2)
            }.minOrNull() ?: Float.MAX_VALUE
            val density = LocalDensity.current
            val letters = density.fontScale.coerceAtMost(apart.coerceAtLeast(1f))
            val high = ScaleHeight + WordsHeight * (letters - 1).coerceAtLeast(0f)

            @Composable fun Bar(x: Dp, width: Dp, height: Dp, color: Color) =
                Box(Modifier.offset(x, (high - height) / 2).size(width, height).background(color))
            fun Modifier.choice(quality: FilmQuality, name: String) = height(high)
                .then(if (focused == quality) Modifier.border(2.dp, ModernBrowseTheme.Teal, RoundedCornerShape(4.dp)) else Modifier)
                .selectable(film.chosen == quality, role = Role.RadioButton) { onChoose(quality) }
                .semantics { contentDescription = name }

            CompositionLocalProvider(LocalDensity provides Density(density.density, letters)) {
                Box(Modifier.fillMaxWidth().height(if (narrow && film.connection != null) high + 16.dp else high)) {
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
                            ScaleText(name(step), color, 14, marked, Modifier.align(Alignment.TopCenter).padding(top = 9.dp))
                            ScaleText(step.rate?.let { if (step.quality == FilmQuality.ORIGINAL) "$it Mb/s" else it }.orEmpty(),
                                if (beyond && !marked) Beyond else ModernBrowseTheme.Muted, 12,
                                modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 11.dp))
                        }
                    }
                    film.connection?.let { connection ->
                        val at = if (narrow) place(connection.at) else connection.labelAt?.let(::place)
                        Row(Modifier.offset(at?.let { (it - LabelWidth / 2).coerceIn(AutoWidth, wide - LabelWidth) } ?: (wide - 13.dp),
                            if (narrow) high - 8.dp else high / 2 + 9.dp)
                            .then(if (at == null) Modifier else Modifier.width(LabelWidth).wrapContentWidth(unbounded = true)),
                            horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                            BrowseIcon("wifi", size = 13.dp, tint = ModernBrowseTheme.Teal)
                            if (at != null) ScaleText("${connection.rate} here", ModernBrowseTheme.Teal, 12)
                        }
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
 * tries it again. Where there is no room for all of them, it says how many there are and begins at the one that plays. A
 * remote control moves along the [rows], and [below] the last of them.
 */
@Composable
internal fun FilmSources(sources: List<FilmSource>, onPick: (String) -> Unit, modifier: Modifier = Modifier,
    rows: List<FocusRequester> = emptyList(), below: () -> Unit = {}) = ModernBrowseTypography {
    val scroll = rememberScrollState()
    val longer = scroll.hidden > 0
    val density = LocalDensity.current
    val mark = maxOf(24.dp, with(density) { 15.sp.toDp() })
    val fade = with(density) { (if (rows.isEmpty()) ListFade else 0.dp).toPx() }
    var playing by remember { mutableIntStateOf(0) }
    LaunchedEffect(longer) { scroll.scrollTo(playing - fade.toInt()) }
    Column(modifier.widthIn(max = 440.dp).background(ModernBrowseTheme.Canvas).selectableGroup().padding(top = 10.dp)) {
        Text(if (longer) "${sources.size} sources" else "Source",
            Modifier.padding(horizontal = 18.dp, vertical = 4.dp).semantics { heading() }, color = ModernBrowseTheme.Muted,
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp, lineHeight = 18.sp))
        Column(Modifier.weight(1f, fill = false).scrollEdges(scroll, fade).verticalScroll(scroll)
            .padding(bottom = 10.dp)) { sources.forEachIndexed { index, source ->
            key(source.file) {
                val row = (if (index in rows.indices) Modifier.remoteRow(rows, index, below) else Modifier)
                    .then(if (source.plays) Modifier.onPlaced { playing = it.positionInParent().y.toInt() } else Modifier)
                val beyond = source.trouble != null
                val color = when { source.plays -> ModernBrowseTheme.Teal; beyond -> Beyond; else -> ModernBrowseTheme.Text }
                val weight = if (source.plays) FontWeight.SemiBold else FontWeight.Normal
                val style = MaterialTheme.typography.bodySmall.copy(fontSize = 14.sp, lineHeight = 18.sp, fontWeight = weight)
                Row(row.fillMaxWidth().heightIn(min = 48.dp)
                    .selectable(source.plays, role = Role.RadioButton) { onPick(source.file) }
                    .padding(horizontal = 18.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(if (source.plays) "✓" else "", Modifier.width(mark).clearAndSetSemantics {}, style = style, color = color)
                    Column(Modifier.weight(1f)) {
                        Text(source.name, style = style, color = color)
                        val line = source.trouble ?: listOfNotNull(source.cut, source.about.ifEmpty { null }).joinToString(" · ")
                        if (line.isNotEmpty()) Text(line, color = if (beyond) Beyond else ModernBrowseTheme.Muted,
                            style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.sp))
                    }
                }
            }
        } }
    }
}

/** How much of it is out of sight. Before it is measured, nobody knows. */
private val ScrollState.hidden get() = maxValue.takeIf { it != Int.MAX_VALUE } ?: 0

/**
 * A line at the side says that there is more, and where this is in it. Android only shows one while a finger moves. What
 * goes on beyond the upper or the lower edge [fade]s. For a remote control it does not, whose frame would fade with it.
 */
private fun Modifier.scrollEdges(scroll: ScrollState, fade: Float) = drawWithContent {
    drawContent()
    if (scroll.hidden > 0) {
        val ends = listOf(ModernBrowseTheme.Canvas.copy(alpha = 0f), ModernBrowseTheme.Canvas)
        if (fade > 0 && scroll.value > 0)
            drawRect(Brush.verticalGradient(ends.reversed(), 0f, fade), size = Size(size.width, fade))
        if (fade > 0 && scroll.value < scroll.hidden)
            drawRect(Brush.verticalGradient(ends, size.height - fade, size.height), Offset(0f, size.height - fade), Size(size.width, fade))
        val all = size.height + scroll.hidden
        val width = 3.dp.toPx()
        drawRect(ModernBrowseTheme.Muted, Offset(size.width - 2 * width, size.height * scroll.value / all), Size(width, size.height * size.height / all))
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

/** The same under a finger. On a low screen the sources lie beside the line of qualities, where they have more room. */
@Composable
internal fun FilmChoices(film: FilmView, onPick: (String) -> Unit, onChoose: (FilmQuality) -> Unit, modifier: Modifier = Modifier) =
    BoxWithConstraints(modifier.fillMaxWidth()) {
        // As wide as most of what there is to say about a file, and the line keeps what it has on a phone held upright.
        val list = minOf(380.dp, maxWidth - 304.dp)
        val scale = film.scale
        if (film.sources.isNotEmpty() && scale != null && maxHeight < 320.dp && list >= 240.dp) {
            Row(horizontalArrangement = Arrangement.spacedBy(24.dp), verticalAlignment = Alignment.Bottom) {
                QualityScale(scale, onChoose, Modifier.weight(1f))
                FilmSources(film.sources, onPick, Modifier.width(list))
            }
        } else Column {
            if (film.sources.isNotEmpty()) FilmSources(film.sources, onPick, Modifier.weight(1f, fill = false).align(Alignment.End))
            if (scale != null) QualityScale(scale, onChoose)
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
