@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.drawable.Drawable
import android.util.TypedValue
import android.view.View
import android.widget.ImageButton
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.updateLayoutParams
import androidx.media3.ui.PlayerControlView
import androidx.media3.ui.PlayerView
import androidx.media3.ui.R as Media3R

/** Phone-only additions to Media3's ordinary controls, including its overflow and hide timer. */
internal class PhonePlayerView(context: Context) : PlayerView(context) {
    private val actions = findViewById<LinearLayout>(Media3R.id.exo_basic_controls)
    private val nowPlaying = action(PhonePlayerGlyph.NowPlaying)
    private val orientation = action(PhonePlayerGlyph.Orientation)
    private val display = action(PhonePlayerGlyph.Display)
    private val previous = action(PhonePlayerGlyph.Previous)
    private val next = action(PhonePlayerGlyph.Next)
    private val queueAction = action(PhonePlayerGlyph.Queue)

    init {
        val controls = findViewById<PlayerControlView>(Media3R.id.exo_controller)
        val footer = findViewById<FrameLayout>(Media3R.id.exo_bottom_bar)
        val footerLayout = footer.layoutParams as FrameLayout.LayoutParams
        val footerHeight = footerLayout.height
        val footerMargins = Rect(footerLayout.leftMargin, footerLayout.topMargin,
            footerLayout.rightMargin, footerLayout.bottomMargin)
        val footerPadding = Rect(footer.paddingLeft, footer.paddingTop, footer.paddingRight, footer.paddingBottom)
        // Media3 lays its scrim across the full controller; insets position input safely,
        // but must not clip that background to the padded content rectangle.
        controls.clipToPadding = false
        ViewCompat.setOnApplyWindowInsetsListener(controls) { view, insets ->
            // Keep the video edge-to-edge; only the controls avoid cutouts and gesture areas.
            val safe = insets.getInsetsIgnoringVisibility(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout(),
            )
            view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
            // Extend the existing footer backing into the safe area. Matching inner padding
            // preserves action positions, while Media3 still owns the bar and its animation.
            footer.updateLayoutParams<FrameLayout.LayoutParams> {
                height = if (footerHeight >= 0) footerHeight + safe.bottom else footerHeight
                leftMargin = footerMargins.left - safe.left
                rightMargin = footerMargins.right - safe.right
                bottomMargin = footerMargins.bottom - safe.bottom
            }
            footer.setPadding(footerPadding.left + safe.left, footerPadding.top,
                footerPadding.right + safe.right, footerPadding.bottom + safe.bottom)
            insets
        }
    }

    fun updateActions(
        onOpenNowPlaying: (() -> Unit)?,
        showsOrientationLock: Boolean,
        orientationLocked: Boolean,
        onToggleOrientation: () -> Unit,
        displayMode: String,
        onCycleDisplayMode: () -> Unit,
        queue: com.ferrex.presentation.core.Queue? = null,
        onOpenQueue: (() -> Unit)? = null,
    ) {
        previous.describe(queue?.previousLabel ?: "Previous episode")
        previous.isEnabled = queue?.canPrevious == true
        previous.alpha = if (previous.isEnabled) 1f else .4f
        previous.onAction { player?.seekToPreviousMediaItem() }
        next.describe(queue?.nextLabel ?: "Next episode")
        next.isEnabled = queue?.canNext == true
        next.alpha = if (next.isEnabled) 1f else .4f
        next.onAction { player?.seekToNextMediaItem() }
        queueAction.describe(queue?.upNextLabel ?: "Play queue")
        queueAction.isEnabled = queue != null && onOpenQueue != null
        queueAction.onAction { onOpenQueue?.invoke() }
        nowPlaying.visibility = if (onOpenNowPlaying != null) View.VISIBLE else View.GONE
        nowPlaying.describe("Open Now Playing controls")
        nowPlaying.onAction { onOpenNowPlaying?.invoke() }
        orientation.visibility = if (showsOrientationLock) View.VISIBLE else View.GONE
        orientation.describe(if (orientationLocked) "Unlock player orientation" else "Lock player orientation to landscape")
        ViewCompat.setStateDescription(orientation, if (orientationLocked) "Locked landscape" else "Unlocked")
        orientation.setImageDrawable(PhonePlayerIcon(PhonePlayerGlyph.Orientation, orientationLocked))
        orientation.onAction(onToggleOrientation)
        display.describe("Change video display mode. Current mode is $displayMode.")
        ViewCompat.setStateDescription(display, displayMode)
        display.onAction(onCycleDisplayMode)
    }

    private fun action(glyph: PhonePlayerGlyph): ImageButton = ImageButton(context).apply {
        val target = (48 * resources.displayMetrics.density).toInt()
        val inset = (12 * resources.displayMetrics.density).toInt()
        layoutParams = LinearLayout.LayoutParams(target, target)
        setPadding(inset, inset, inset, inset)
        val background = TypedValue()
        context.theme.resolveAttribute(android.R.attr.selectableItemBackgroundBorderless, background, true)
        setBackgroundResource(background.resourceId)
        setImageDrawable(PhonePlayerIcon(glyph))
        // Media3 keeps its overflow button last and moves earlier actions into the scrollable
        // overflow when the time label and controls no longer fit (portrait or large text).
        actions.addView(this, actions.childCount - 1)
    }

    private fun ImageButton.onAction(action: () -> Unit) {
        setOnClickListener {
            // Match stock Media3 actions: restart the existing timer after interaction.
            showController()
            action()
        }
    }

    private fun ImageButton.describe(description: String) {
        contentDescription = description
        tooltipText = description
    }
}

private enum class PhonePlayerGlyph { NowPlaying, Orientation, Display, Previous, Next, Queue }

/** Small monochrome glyphs match the existing Media3 action row without new resources/theme. */
private class PhonePlayerIcon(
    private val glyph: PhonePlayerGlyph,
    private val locked: Boolean = false,
) : Drawable() {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.WHITE
        style = Paint.Style.STROKE
        strokeWidth = 1.8f
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }

    override fun draw(canvas: Canvas) {
        val saved = canvas.save()
        canvas.translate(bounds.left.toFloat(), bounds.top.toFloat())
        canvas.scale(bounds.width() / 24f, bounds.height() / 24f)
        when (glyph) {
            PhonePlayerGlyph.Previous, PhonePlayerGlyph.Next -> {
                val backwards = glyph == PhonePlayerGlyph.Previous
                if (backwards) { canvas.translate(24f, 0f); canvas.scale(-1f, 1f) }
                canvas.drawPath(Path().apply { moveTo(5f, 5f); lineTo(15f, 12f); lineTo(5f, 19f); close() }, paint)
                canvas.drawLine(19f, 5f, 19f, 19f, paint)
            }
            PhonePlayerGlyph.Queue -> {
                canvas.drawLine(3f, 5f, 21f, 5f, paint)
                canvas.drawLine(3f, 11f, 21f, 11f, paint)
                canvas.drawLine(3f, 17f, 13f, 17f, paint)
            }
            PhonePlayerGlyph.NowPlaying -> {
                canvas.drawLine(3f, 5f, 21f, 5f, paint)
                canvas.drawLine(3f, 10f, 13f, 10f, paint)
                canvas.drawLine(3f, 15f, 11f, 15f, paint)
                val play = Path().apply { moveTo(16f, 11f); lineTo(22f, 15f); lineTo(16f, 19f); close() }
                canvas.drawPath(play, paint)
            }
            PhonePlayerGlyph.Orientation -> {
                canvas.drawRoundRect(2f, 6f, 22f, 18f, 2f, 2f, paint)
                if (locked) {
                    canvas.drawRoundRect(9f, 11f, 15f, 16f, 1f, 1f, paint)
                    canvas.drawArc(10f, 7f, 14f, 13f, 180f, 180f, false, paint)
                } else {
                    canvas.drawLine(9f, 12f, 15f, 12f, paint)
                    canvas.drawLine(9f, 12f, 11f, 10f, paint)
                    canvas.drawLine(15f, 12f, 13f, 14f, paint)
                }
            }
            PhonePlayerGlyph.Display -> {
                canvas.drawRoundRect(2f, 4f, 22f, 20f, 1f, 1f, paint)
                canvas.drawRect(6f, 8f, 18f, 16f, paint)
            }
        }
        canvas.restoreToCount(saved)
    }

    override fun setAlpha(alpha: Int) { paint.alpha = alpha; invalidateSelf() }
    override fun setColorFilter(colorFilter: ColorFilter?) { paint.colorFilter = colorFilter; invalidateSelf() }
    @Deprecated("Deprecated in Java")
    override fun getOpacity(): Int = PixelFormat.TRANSLUCENT
}
