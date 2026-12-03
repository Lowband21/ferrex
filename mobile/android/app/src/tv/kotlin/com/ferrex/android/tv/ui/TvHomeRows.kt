package com.ferrex.android.tv.ui

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/** Rows the Home setting offers. [TvRowDensity.Supported] also keeps 5 for the debug reference. */
internal val TvHomeRowChoices = 2..4

/**
 * The rows-on-Home choice for this TV. It lives in one small file under `noBackupFilesDir`, which
 * backups and device transfers skip, so one screen's choice never follows the account to another.
 */
internal class TvHomeRowsStore(private val file: File) {
    fun read(): Int = runCatching { file.readText().trim().toInt() }.getOrNull()
        ?.coerceIn(TvHomeRowChoices) ?: TvRowDensity.DefaultRows

    fun write(rows: Int) {
        require(rows in TvHomeRowChoices)
        val directory = requireNotNull(file.absoluteFile.parentFile)
        directory.mkdirs()
        val temporary = File.createTempFile(file.name, ".tmp", directory)
        try {
            temporary.writeText(rows.toString())
            Files.move(temporary.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
        } finally {
            temporary.delete()
        }
    }

    companion object {
        fun of(context: Context): TvHomeRowsStore = TvHomeRowsStore(File(context.noBackupFilesDir, "tv-home-rows-v1"))
    }
}

/** The rows preview: [shown] is applied to Home live; [saved] is restored if the preview is cancelled. */
internal data class TvHomeRowsAdjust(val saved: Int, val shown: Int = saved) {
    val canShowFewer: Boolean get() = shown > TvHomeRowChoices.first
    val canShowMore: Boolean get() = shown < TvHomeRowChoices.last
}

internal enum class TvHomeRowsInput { Fewer, More, Keep, Cancel }

internal sealed interface TvHomeRowsStep {
    data class Adjusting(val adjust: TvHomeRowsAdjust) : TvHomeRowsStep
    /** Close the preview with [rows]; [changed] says whether it differs from the stored choice. */
    data class Close(val rows: Int, val changed: Boolean) : TvHomeRowsStep
}

internal fun TvHomeRowsAdjust.on(input: TvHomeRowsInput): TvHomeRowsStep = when (input) {
    TvHomeRowsInput.Fewer -> TvHomeRowsStep.Adjusting(copy(shown = (shown - 1).coerceIn(TvHomeRowChoices)))
    TvHomeRowsInput.More -> TvHomeRowsStep.Adjusting(copy(shown = (shown + 1).coerceIn(TvHomeRowChoices)))
    TvHomeRowsInput.Keep -> TvHomeRowsStep.Close(shown, shown != saved)
    TvHomeRowsInput.Cancel -> TvHomeRowsStep.Close(saved, false)
}

internal fun tvHomeRowsLabel(rows: Int): String = "$rows rows"

/**
 * A screen that opens the rows preview. While [adjust] is set, Home at [TvHomeRowsAdjust.shown] rows
 * covers [screen], which stays composed (hidden, its actions not taking focus) so closing the preview
 * returns to the action that opened it. [onKeep] receives a changed choice.
 */
@Composable
internal fun TvHomeRowsHost(
    rows: Int,
    adjust: TvHomeRowsAdjust?,
    onAdjust: (TvHomeRowsAdjust?) -> Unit,
    onKeep: (Int) -> Unit,
    home: @Composable (rows: Int) -> Unit,
    screen: @Composable (focusActions: Boolean, openPreview: () -> Unit) -> Unit,
) {
    Box(Modifier.fillMaxSize()) {
        Box(Modifier.fillMaxSize().alpha(if (adjust != null) 0f else 1f)) {
            screen(adjust == null) { onAdjust(TvHomeRowsAdjust(rows)) }
        }
        if (adjust != null) TvHomeRowsPreview(adjust, onStep = { step ->
            when (step) {
                is TvHomeRowsStep.Adjusting -> onAdjust(step.adjust)
                is TvHomeRowsStep.Close -> {
                    onAdjust(null)
                    if (step.changed) onKeep(step.rows)
                }
            }
        }, home = home)
    }
}

/**
 * Home at [TvHomeRowsAdjust.shown] rows with a one-line control on the first header line, the one
 * band Home leaves free: Left and Right change the rows live, OK keeps them and Back restores the
 * stored choice. Home itself takes no focus while it previews.
 */
@Composable
internal fun TvHomeRowsPreview(
    adjust: TvHomeRowsAdjust,
    onStep: (TvHomeRowsStep) -> Unit,
    modifier: Modifier = Modifier,
    home: @Composable (rows: Int) -> Unit,
) {
    val current = rememberUpdatedState(adjust)
    val step = rememberUpdatedState(onStep)
    fun send(input: TvHomeRowsInput) = step.value(current.value.on(input))
    val requester = remember { FocusRequester() }
    BackHandler { send(TvHomeRowsInput.Cancel) }
    LaunchedEffect(requester) { runCatching { requester.requestFocus() } }
    Box(modifier.fillMaxSize()) {
        CompositionLocalProvider(LocalTvFocusAllowed provides false) { home(adjust.shown) }
        Row(
            // Home's top inset is 12dp. The end inset clears a first shelf's see-all icon at every row count.
            Modifier.align(Alignment.TopEnd).padding(top = 12.dp, end = HeaderActionsClearance).height(24.dp)
                .focusRequester(requester)
                .onPreviewKeyEvent { event ->
                    // Every key stays here, so focus can't leave the preview for Home or the shell.
                    val input = when (event.key) {
                        Key.DirectionLeft -> TvHomeRowsInput.Fewer.takeIf { event.type == KeyEventType.KeyDown }
                        Key.DirectionRight -> TvHomeRowsInput.More.takeIf { event.type == KeyEventType.KeyDown }
                        Key.DirectionCenter, Key.Enter, Key.NumPadEnter -> TvHomeRowsInput.Keep.takeIf { event.type == KeyEventType.KeyUp }
                        Key.Back, Key.Escape -> TvHomeRowsInput.Cancel.takeIf { event.type == KeyEventType.KeyUp }
                        else -> null
                    }
                    input?.let(::send)
                    true
                }
                .semantics { contentDescription = "Rows on Home: ${tvHomeRowsLabel(adjust.shown)}. OK keeps, Back cancels." }
                .focusable(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            TvCompactText("OK keeps · Back cancels", TvCompactTextRole.Metadata, maxLines = 1,
                modifier = Modifier.padding(end = 16.dp))
            Chevron(90f, adjust.canShowFewer)
            TvCompactText(tvHomeRowsLabel(adjust.shown), TvCompactTextRole.Section, maxLines = 1)
            Chevron(-90f, adjust.canShowMore)
        }
    }
}

/** The row header's end inset plus its icon cell, at 2 rows (the widest): about 56dp, with a gap. */
private val HeaderActionsClearance = 64.dp

@Composable
private fun Chevron(degrees: Float, enabled: Boolean) {
    BrowseIcon("down", Modifier.rotate(degrees).alpha(if (enabled) 1f else 0.28f), size = 16.dp, tint = ModernBrowseTheme.Text)
}
