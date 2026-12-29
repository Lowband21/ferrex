package com.ferrex.android.ui.theme

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.Shader
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toArgb
import kotlin.math.roundToInt

/** Looks for tests: the shipped one, and two that are far from it and from each other, written as by the server. */
internal enum class SampleLook {
    Shipped, Violet, Warm;

    val named: Map<String, String> = if (ordinal == 0) emptyMap() else Values.associate { it[0] to "#" + it[ordinal] }
    val colors = LookColors.of(named)

    /** Like the pictures behind the pages: soft lights on the canvas, as bright as they get there. */
    val picture: ImageBitmap by lazy {
        val drawn = Bitmap.createBitmap(768, 512, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(drawn)
        canvas.drawColor(colors[ColorToken.BrowseCanvas].toArgb())
        fun light(x: Float, y: Float, radius: Float, token: ColorToken, strength: Float) {
            val color = colors[token].copy(alpha = strength)
            canvas.drawPaint(Paint().apply {
                shader = RadialGradient(x, y, radius, color.toArgb(), color.copy(alpha = 0f).toArgb(), Shader.TileMode.CLAMP)
            })
        }
        light(330f, 90f, 300f, ColorToken.Accent, .42f)
        light(620f, 260f, 260f, ColorToken.Accent, .25f)
        light(430f, 430f, 280f, ColorToken.BrowsePlayAction, .4f)
        light(120f, 330f, 260f, ColorToken.Accent, .3f)
        drawn.asImageBitmap()
    }

    companion object {
        /** Every token as a shade of red: whatever has another color on a page did not get it from the look. */
        val Red = LookColors.of(ColorToken.entries.associate { token ->
            val shade = token.shipped.run { maxOf(red, green, blue) }
            token.key to "#%02X0000%02X".format((shade * 255).roundToInt(), (token.shipped.alpha * 255).roundToInt())
        })
    }
}

/** Each token in [SampleLook.Violet] and [SampleLook.Warm]. */
private val Values = """
    color.accent B9A7E8FF F08A7AFF
    color.background 0A0911FF 11070AFF
    color.browse.badge_line 636072FF 745C5DFF
    color.browse.canvas 100F19FF 180D10FF
    color.browse.card 1A1825FF 25151AFF
    color.browse.card_line 3A374AFF 4B3335FF
    color.browse.details_action 322D44FF 45292BFF
    color.browse.drawer 201D2EFF 2E191CFF
    color.browse.header 100F19FF 190C0FFF
    color.browse.header_cell 1C1A28FF 28171BFF
    color.browse.header_chosen 46405BFF 5D3B3DFF
    color.browse.header_context 161421FF 201215FF
    color.browse.header_rule 413F51FF 513B3FFF
    color.browse.line 433F53FF 543B3CFF
    color.browse.muted BFBCC8FF CABAB9FF
    color.browse.on_play_action 100F19FF F2F2EBFF
    color.browse.panel 221F2EFF 2F1C1FFF
    color.browse.play_action CAAC51FF C07A3EFF
    color.browse.progress B9A7E8FF DE8BC8FF
    color.browse.raised 322F41FF 422C2EFF
    color.browse.sign_in 5B5175FF 764C45FF
    color.browse.text F2F2EBFF F2F2EBFF
    color.browse.track 444152FF 543D3DFF
    color.browse.unseen 9996A3FF A49493FF
    color.poster.fallback 292638FF 382329FF
    color.poster.scrim 070515CC 130207CC
    color.private.violet A692D8FF D97EC1FF
    color.private.violet_dim 432E6BFF 681657FF
    color.signal.blue BAA6EEFF FF9483FF
    color.signal.cyan_dim 4E426AFF 6A3C35FF
    color.slate.black 070515FF 130207FF
    color.slate.elevated 211E30FF 301A20FF
    color.slate.line 403E52FF 523940FF
    color.slate.surface 181625FF 241318FF
    color.status.error FB7185FF FB7185FF
    color.status.error_dim 7F1D1DFF 7F1D1DFF
    color.status.success 34D399FF 34D399FF
    color.status.warning FBBF24FF FBBF24FF
    color.surface 12101EFF 1E0D12FF
    color.text.muted A29FB5FF B69BA2FF
    color.text.primary F8FAFCFF F8FAFCFF
    color.text.secondary D4D3E0FF E0D0D4FF
    color.wash.focus BAA6EE33 FF948333
    color.wash.violet A692D82E D97EC12E
""".trim().lines().map { it.trim().split(' ') }
