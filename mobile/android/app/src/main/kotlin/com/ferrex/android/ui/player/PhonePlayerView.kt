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
import android.view.ViewGroup
import android.view.Gravity
import android.widget.TextView
import android.widget.ImageButton
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.compose.ui.graphics.toArgb
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.updateLayoutParams
import androidx.media3.ui.PlayerControlView
import androidx.media3.ui.PlayerView
import androidx.media3.ui.R as Media3R
import com.ferrex.android.ui.components.browseIconPath
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Phone-only additions to Media3's ordinary controls, including its overflow and hide timer. */
internal class PhonePlayerView(context: Context) : PlayerView(context) {
    private val actions = findViewById<LinearLayout>(Media3R.id.exo_basic_controls)
    private val orientation = action(PhonePlayerGlyph.Orientation)
    private val display = action(PhonePlayerGlyph.Display)
    private val queueAction = action(PhonePlayerGlyph.Queue)
    private val picture = action(PhonePlayerGlyph.PictureInPicture).apply { visibility = View.GONE }
    // Media3 moves earlier actions into overflow first. Keep the output switcher within reach.
    private val nowPlaying = action(PhonePlayerGlyph.NowPlaying)
    // With the subtitles, before the gear.
    private val story = action(PhonePlayerGlyph.Story, findViewById(Media3R.id.exo_settings)).apply { visibility = View.GONE }
    private val quality = action(PhonePlayerGlyph.Quality, findViewById(Media3R.id.exo_settings)).apply { visibility = View.GONE }
    private val details = action(PhonePlayerGlyph.Details, findViewById(Media3R.id.exo_settings)).apply { visibility = View.GONE }
    private val controls = findViewById<PlayerControlView>(Media3R.id.exo_controller)
    private val footer = findViewById<FrameLayout>(Media3R.id.exo_bottom_bar)
    private val footerLayout = footer.layoutParams as FrameLayout.LayoutParams
    private val footerHeight = footerLayout.height
    private val footerMargins = Rect(footerLayout.leftMargin, footerLayout.topMargin, footerLayout.rightMargin, footerLayout.bottomMargin)
    private val footerPadding = Rect(footer.paddingLeft, footer.paddingTop, footer.paddingRight, footer.paddingBottom)
    private val center = findViewById<LinearLayout>(Media3R.id.exo_center_controls)
    private val centerPadding = Rect(center.paddingLeft, center.paddingTop, center.paddingRight, center.paddingBottom)
    private val transport = (0 until center.childCount).map(center::getChildAt)
    private val transportLayouts = transport.associateWith { LinearLayout.LayoutParams(it.layoutParams as LinearLayout.LayoutParams) }
    // Keep the captioned replay next to the stock seek control. Media3
    // still owns all five transport buttons and the normal rewind amount.
    private val exchange = ImageButton(context).apply {
        visibility = View.GONE
        describe("Replay exchange with captions")
        layoutParams = LinearLayout.LayoutParams(dp(48), dp(48)).apply {
            leftMargin = dp(4)
            rightMargin = dp(4)
        }
        setPadding(dp(8), dp(8), dp(8), dp(8))
        val selectable = TypedValue()
        context.theme.resolveAttribute(android.R.attr.selectableItemBackgroundBorderless, selectable, true)
        setBackgroundResource(selectable.resourceId)
        setImageDrawable(PhonePlayerIcon(PhonePlayerGlyph.Exchange))
        center.addView(this, 1)
    }
    private val time = findViewById<LinearLayout>(Media3R.id.exo_time)
    private val timeSeparator = time.getChildAt(1)
    private val timeOrientation = time.orientation
    private val timeGravity = time.gravity
    private val progress = findViewById<View>(Media3R.id.exo_progress)
    private val progressBottom = (progress.layoutParams as FrameLayout.LayoutParams).bottomMargin
    private var compact = false
    private var safeBottom = 0

    /** Something lies over the buttons in the middle, and would leave half of them. */
    private var covered = false

    /** Hears how far the time bar and what is below it reach up from the bottom. */
    var onBarHeight: (Int) -> Unit = {}

    init {
        progress.addOnLayoutChangeListener { _, _, top, _, _, _, _, _, _ -> onBarHeight(controls.height - top) }
        // Media3 nests this indicator below the controller, whose center button
        // hides it during a stalled seek. Keep the same native indicator and
        // visibility policy, but draw it above the still-usable controls.
        val buffering = findViewById<View>(Media3R.id.exo_buffering)
        val bufferingLayout = FrameLayout.LayoutParams(buffering.layoutParams as FrameLayout.LayoutParams)
        (buffering.parent as ViewGroup).removeView(buffering)
        addView(buffering, bufferingLayout)
        // Use Media3's centered item controls. They remain visible when unavailable,
        // and their enabled state follows the fenced player command availability.
        setShowPreviousButton(true)
        setShowNextButton(true)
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
            safeBottom = safe.bottom
            footer.updateLayoutParams<FrameLayout.LayoutParams> {
                height = if (footerHeight >= 0) fittedFooterHeight() + safe.bottom else footerHeight
                leftMargin = footerMargins.left - safe.left
                rightMargin = footerMargins.right - safe.right
                bottomMargin = footerMargins.bottom - safe.bottom
            }
            footer.setPadding(footerPadding.left + safe.left, footerPadding.top,
                footerPadding.right + safe.right, footerPadding.bottom + safe.bottom)
            insets
        }
        // Media3's minimal mode hides the entire footer and all item/jump buttons.
        // Adapt the existing controls before measuring instead of losing those actions.
        footer.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> updateFooterGeometry() }
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val available = View.MeasureSpec.getSize(widthMeasureSpec) - controls.paddingLeft - controls.paddingRight
        val normalTransportWidth = transportLayouts.values.sumOf { it.width + it.leftMargin + it.rightMargin } +
            if (exchange.visibility == View.VISIBLE) dp(56) else 0
        val normalTimeWidth = (0 until time.childCount).sumOf { index ->
            val child = time.getChildAt(index)
            if (child is TextView) kotlin.math.ceil(child.paint.measureText(child.text.toString())).toInt() + child.paddingLeft + child.paddingRight else 0
        } + time.paddingLeft + time.paddingRight
        val needsCompact = available <= maxOf(normalTransportWidth + centerPadding.left + centerPadding.right, normalTimeWidth + dp(48))
        if (compact != needsCompact) reflowTransport(needsCompact)
        updateFooterGeometry()
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    private fun reflowTransport(useCompact: Boolean) {
        compact = useCompact
        transport.forEach { (it.parent as? ViewGroup)?.removeView(it) }
        (exchange.parent as? ViewGroup)?.removeView(exchange)
        center.removeAllViews()
        // The stock 24 dp side padding would clip the three-button row at narrow
        // safe widths even after reflow. Preserve its vertical spacing and wide layout.
        center.setPadding(if (compact) dp(8) else centerPadding.left, centerPadding.top,
            if (compact) dp(8) else centerPadding.right, centerPadding.bottom)
        center.orientation = if (compact) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
        if (compact) {
            val main = LinearLayout(context).apply { gravity = Gravity.CENTER }
            val jumps = LinearLayout(context).apply { gravity = Gravity.CENTER }
            center.addView(main, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT))
            center.addView(jumps, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(8) })
            // Keep Media3's very same listeners and seek amounts; only placement changes.
            transport.forEachIndexed { index, view ->
                val params = LinearLayout.LayoutParams(transportLayouts.getValue(view)).apply {
                    width = maxOf(dp(48), width); height = maxOf(dp(48), height)
                    leftMargin = dp(4); rightMargin = dp(4)
                }
                (if (index in listOf(0, 2, 4)) main else jumps).addView(view, params)
            }
            jumps.addView(exchange, 1)
        } else {
            transport.forEach { center.addView(it, LinearLayout.LayoutParams(transportLayouts.getValue(it))) }
            center.addView(exchange, 1)
        }
        time.orientation = if (compact) LinearLayout.VERTICAL else timeOrientation
        time.gravity = if (compact) Gravity.CENTER else timeGravity
        timeSeparator.visibility = if (compact) View.GONE else View.VISIBLE
    }

    private fun fittedFooterHeight(): Int {
        if (!compact || footerHeight < 0) return footerHeight
        val textHeight = (0 until time.childCount).sumOf { index ->
            val child = time.getChildAt(index)
            if (child is TextView && child !== timeSeparator) {
                kotlin.math.ceil((child.paint.fontMetrics.bottom - child.paint.fontMetrics.top).toDouble()).toInt() + child.paddingTop + child.paddingBottom
            } else 0
        }
        return maxOf(footerHeight, textHeight + time.paddingTop + time.paddingBottom + dp(8))
    }

    private fun updateFooterGeometry() {
        val fitted = fittedFooterHeight()
        val height = if (fitted >= 0) fitted + safeBottom else fitted
        if (footer.layoutParams.height != height) footer.updateLayoutParams<FrameLayout.LayoutParams> { this.height = height }
        val margin = progressBottom + if (fitted >= 0 && footerHeight >= 0) fitted - footerHeight else 0
        if ((progress.layoutParams as FrameLayout.LayoutParams).bottomMargin != margin)
            progress.updateLayoutParams<FrameLayout.LayoutParams> { bottomMargin = margin }
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).toInt()

    fun updateActions(
        onOpenNowPlaying: (() -> Unit)?,
        showsOrientationLock: Boolean,
        orientationLocked: Boolean,
        onToggleOrientation: () -> Unit,
        displayMode: String,
        showsDisplayMode: Boolean,
        onCycleDisplayMode: () -> Unit,
        queue: com.ferrex.presentation.core.Queue? = null,
        onOpenQueue: (() -> Unit)? = null,
        onPictureInPicture: (() -> Unit)? = null,
        onQuality: (() -> Unit)? = null,
        choices: String = "Quality",
        onDetails: (() -> Unit)? = null,
        open: FilmPanel? = null,
        covered: Boolean = false,
        onStory: (() -> Unit)? = null,
        onExchange: (() -> Unit)? = null,
    ) {
        if (this.covered != covered) {
            this.covered = covered
            if (covered) center.visibility = View.INVISIBLE
            // Media3 does that by itself when the controls come back.
            else if (isControllerFullyVisible) center.visibility = View.VISIBLE
        }
        exchange.visibility = if (onExchange != null) View.VISIBLE else View.GONE
        exchange.onAction { onExchange?.invoke() }
        story.visibility = if (onStory != null) View.VISIBLE else View.GONE
        story.describe("Story replays")
        story.onAction { onStory?.invoke() }
        quality.visibility = if (onQuality != null) View.VISIBLE else View.GONE
        quality.describe(choices)
        quality.onAction { onQuality?.invoke() }
        details.visibility = if (onDetails != null) View.VISIBLE else View.GONE
        details.describe("About this playback")
        details.onAction { onDetails?.invoke() }
        for ((button, panel) in listOf(quality to FilmPanel.Quality, details to FilmPanel.Details)) {
            if (panel == open) button.setColorFilter(ModernBrowseTheme.Teal.toArgb()) else button.clearColorFilter()
        }
        queueAction.describe(if (queue?.facts?.source == com.ferrex.presentation.core.QueueSource.CHANNEL)
            "Open channel lineup" else "Open play queue")
        queueAction.isEnabled = queue != null && onOpenQueue != null
        queueAction.onAction { onOpenQueue?.invoke() }
        nowPlaying.visibility = if (onOpenNowPlaying != null) View.VISIBLE else View.GONE
        nowPlaying.describe("Open Now Playing controls and devices")
        nowPlaying.onAction { onOpenNowPlaying?.invoke() }
        orientation.visibility = if (showsOrientationLock) View.VISIBLE else View.GONE
        orientation.describe(if (orientationLocked) "Unlock player orientation" else "Lock current player orientation")
        ViewCompat.setStateDescription(orientation, if (orientationLocked) "Current orientation locked" else "Unlocked")
        orientation.setImageDrawable(PhonePlayerIcon(PhonePlayerGlyph.Orientation, orientationLocked))
        orientation.onAction(onToggleOrientation)
        display.visibility = if (showsDisplayMode) View.VISIBLE else View.GONE
        display.describe("Change video display mode. Current mode is $displayMode.")
        ViewCompat.setStateDescription(display, displayMode)
        display.onAction(onCycleDisplayMode)
        picture.visibility = if (onPictureInPicture == null) View.GONE else View.VISIBLE
        picture.describe("Picture-in-picture")
        picture.onAction { onPictureInPicture?.invoke() }
    }

    private fun action(glyph: PhonePlayerGlyph, before: View? = null): ImageButton = ImageButton(context).apply {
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
        actions.addView(this, before?.let(actions::indexOfChild) ?: (actions.childCount - 1))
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

private enum class PhonePlayerGlyph { NowPlaying, Orientation, Display, Queue, PictureInPicture, Quality, Details, Story, Exchange }

/** Small monochrome glyphs match the existing Media3 action row without new resources/theme. */
private class PhonePlayerIcon(
    private val glyph: PhonePlayerGlyph,
    private val locked: Boolean = false,
) : Drawable() {
    private val shared = when (glyph) {
        PhonePlayerGlyph.Quality -> browseIconPath("quality")
        PhonePlayerGlyph.Details -> browseIconPath("status")
        PhonePlayerGlyph.Story -> browseIconPath("story")
        else -> null
    }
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
            PhonePlayerGlyph.Exchange -> {
                canvas.drawArc(2.5f, 2.5f, 21.5f, 21.5f, 225f, 293f, false, paint)
                canvas.drawLine(5.28f, 1.78f, 5.28f, 5.28f, paint)
                canvas.drawLine(5.28f, 5.28f, 8.78f, 5.28f, paint)
                canvas.drawArc(6.6f, 9.8f, 11.0f, 14.7f, 49f, 262f, false, paint)
                canvas.drawArc(13f, 9.8f, 17.4f, 14.7f, 49f, 262f, false, paint)
            }
            PhonePlayerGlyph.Queue -> {
                canvas.drawLine(3f, 5f, 21f, 5f, paint)
                canvas.drawLine(3f, 11f, 21f, 11f, paint)
                canvas.drawLine(3f, 17f, 13f, 17f, paint)
            }
            PhonePlayerGlyph.NowPlaying -> {
                val screen = Path().apply {
                    moveTo(12f, 17f)
                    lineTo(3f, 17f)
                    quadTo(2f, 17f, 2f, 16f)
                    lineTo(2f, 5f)
                    quadTo(2f, 4f, 3f, 4f)
                    lineTo(18f, 4f)
                    quadTo(19f, 4f, 19f, 5f)
                    lineTo(19f, 6f)
                    moveTo(7f, 8f)
                    lineTo(11f, 10.5f)
                    lineTo(7f, 13f)
                    close()
                }
                canvas.drawPath(screen, paint)
                canvas.drawRoundRect(15f, 9f, 22f, 21f, 1.4f, 1.4f, paint)
                canvas.drawLine(18f, 18f, 19f, 18f, paint)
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
            PhonePlayerGlyph.PictureInPicture -> {
                canvas.drawRoundRect(2f, 5f, 22f, 19f, 2f, 2f, paint)
                canvas.drawRect(12f, 11f, 19f, 16f, paint)
            }
            PhonePlayerGlyph.Quality, PhonePlayerGlyph.Details, PhonePlayerGlyph.Story -> canvas.drawPath(shared!!, paint)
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
