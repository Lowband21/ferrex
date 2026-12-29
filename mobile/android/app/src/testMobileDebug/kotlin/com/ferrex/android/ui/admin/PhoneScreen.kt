package com.ferrex.android.ui.admin

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Shader
import android.graphics.drawable.BitmapDrawable
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsOwner
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import coil.ImageLoader
import coil.decode.DataSource
import coil.request.SuccessResult
import com.ferrex.android.core.admin.AdminIdentity
import com.ferrex.android.core.admin.SampleServer
import com.ferrex.android.core.admin.ServerSample
import com.ferrex.android.core.admin.ServerWatch
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.ui.Covers
import com.ferrex.android.ui.OpenPage
import com.ferrex.android.ui.artwork.ArtworkUi
import com.ferrex.android.ui.artwork.LocalArtworkUi
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows
import org.robolectric.shadows.ShadowDialog

/**
 * The phone's frame and the account pages, for a server that answers. It runs the composition, its effects and
 * the requests of real threads, one frame after the other.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class PhoneScreen(server: SampleServer, start: PhoneShellDestination = PhoneShellDestination.AccountServer,
    covers: Covers = Covers.Real) : OpenPage {
    private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val root get() = activity.get().window.decorView
    private val metrics = activity.get().resources.displayMetrics
    val width = metrics.widthPixels
    /** Lists only have what is in view, so all of the page is in view while a test looks at it. */
    private val everything = 4 * metrics.heightPixels
    private var height = everything
    private val clock = BroadcastFrameClock()
    private val effects = StandardTestDispatcher()
    private val recomposer = Recomposer(effects + clock)
    private val runner = CoroutineScope(effects + clock).launch { recomposer.runRecomposeAndApplyChanges() }
    private var frame = 0L
    /** Drawing brings artwork in, also where nobody looks. */
    private val sketch = Bitmap.createBitmap(width / 8, height / 8, Bitmap.Config.ARGB_8888)

    init {
        val origin = server.identity.origin
        val session = testSession(origin, CurrentUser("self", "anna", "Anna"))
        val identity = AdminIdentity(origin, "self", session.sessionKey)
        val transport = server.transport(identity)
        // The household of the sample lives on one evening.
        ViewModelProvider(activity.get(), viewModelFactory {
            initializer { ServerWatch(transport, identity) { ServerSample.NOW } }
        })[serverWatchKey(identity), ServerWatch::class.java]
        activity.get().setContent(parent = recomposer) {
            var destination by remember { mutableStateOf(start) }
            val watch = rememberServerWatch(session, transport)
            ServerGlance(watch, online = true)
            Artwork(covers) {
                FerrexTheme {
                    SelectedBackgroundHost(enabled = true) {
                        AuthenticatedPhoneShell(destination, { destination = it }, connection = session.connectionRecoveryUi(),
                            serverCalls = watch.calls) { padding ->
                            if (destination == PhoneShellDestination.AccountServer) PhoneAccountWorkspace(session, transport, padding,
                                {}, {}, {}, {}, {}, {}, null, {}, null, session.connectionRecoveryUi(), LibraryFreshness.Empty)
                        }
                    }
                }
            }
        }
        activity.visible()
        root.dispatchWindowFocusChanged(true)
        settle()
    }

    /** A question lies in a window of its own. */
    private fun question(): View? = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window?.decorView

    private fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
        (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()

    override fun settle() = repeat(6) {
        Snapshot.sendApplyNotifications()
        effects.scheduler.runCurrent()
        clock.sendFrame(++frame * 32_000_000L)
        effects.scheduler.runCurrent()
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
        for (view in listOfNotNull(root, question())) {
            views(view).forEach { it.forceLayout() }
            // Android tries 320dp for a question first, and that is enough. It is never higher than the device.
            val (wide, high, mode) = if (view === root) Triple(width, height, View.MeasureSpec.EXACTLY)
                else Triple((320 * metrics.density).toInt(), metrics.heightPixels, View.MeasureSpec.AT_MOST)
            view.measure(View.MeasureSpec.makeMeasureSpec(wide, mode), View.MeasureSpec.makeMeasureSpec(high, mode))
            view.layout(0, 0, view.measuredWidth, view.measuredHeight)
        }
        draw(Canvas(sketch).apply { scale(1 / 8f, 1 / 8f) })
    }

    private fun draw(canvas: Canvas) {
        canvas.drawColor(Color.BLACK)
        root.draw(canvas)
        question()?.let {
            canvas.drawColor(0x99000000.toInt())
            canvas.translate((width - it.width) / 2f, (height - it.height) / 2f)
            it.draw(canvas)
        }
    }

    private fun owners(): List<SemanticsOwner> = listOfNotNull(root, question()).flatMap(::views).mapNotNull { view ->
        view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }?.invoke(view) as? SemanticsOwner
    }
    private fun tree(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::tree)
    private fun nodes() = owners().flatMap { tree(it.rootSemanticsNode) }

    /** The closed drawer waits outside of the window. */
    private fun SemanticsNode.isInView() = boundsInRoot.let { it.height > 0 && it.right > 0 && it.left < width }

    /** Texts that have less room than they need. */
    fun cut(): List<String> = owners().flatMap { tree(it.unmergedRootSemanticsNode) }.filter { it.isInView() }.mapNotNull { node ->
        val layouts = mutableListOf<TextLayoutResult>()
        node.config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(layouts)
        layouts.firstOrNull { it.didOverflowHeight }?.layoutInput?.text?.text
    }

    private fun SemanticsNode.says(words: String) =
        config.getOrNull(SemanticsProperties.Text)?.any { it.text == words } == true ||
            config.getOrNull(SemanticsProperties.ContentDescription)?.any { it == words } == true ||
            config.getOrNull(SemanticsProperties.TestTag) == words

    fun displays(words: String) = nodes().any { it.says(words) && it.isInView() }
    fun count(words: String) = nodes().count { it.config.getOrNull(SemanticsProperties.Text)?.singleOrNull()?.text == words }

    /** Waits for [words], while [step] milliseconds go by at each look. */
    fun until(words: String, step: Long = 0) {
        val end = System.nanoTime() + 20_000_000_000
        while (!displays(words)) {
            if (System.nanoTime() > end) {
                capture("missing")
                error("\"$words\" never came. There is " +
                    nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text })
            }
            Thread.sleep(5)
            effects.scheduler.advanceTimeBy(step)
            settle()
        }
    }

    fun button(words: String): SemanticsNode {
        until(words)
        return nodes().first { it.says(words) && it.isInView() && it.config.getOrNull(SemanticsActions.OnClick) != null }
    }

    fun tap(words: String) {
        val button = button(words)
        assertFalse(words, SemanticsProperties.Disabled in button.config)
        assertTrue(words, button.config[SemanticsActions.OnClick].action!!.invoke())
        settle()
    }

    /** What is there and cannot be changed or pressed. */
    fun isOff(words: String): Boolean {
        until(words)
        return SemanticsProperties.Disabled in nodes().first { it.says(words) && it.isInView() }.config
    }

    fun write(field: String, words: String) {
        until("account.field.$field")
        val node = nodes().first { it.says("account.field.$field") }
        assertTrue(field, node.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(words)))
        settle()
    }

    fun opened(): Intent? = Shadows.shadowOf(activity.get()).nextStartedActivity

    /** Keeps what the device shows: screen after screen to the end of the page, or only the one that has all of [at]. */
    fun capture(name: String, at: String? = null) {
        val folder = File(System.getenv("FERREX_CHANNEL_CAPTURE_DIR") ?: return).apply { mkdirs() }
        height = metrics.heightPixels
        for (screen in 1..20) {
            rest()
            val here = at != null && nodes().any { it.says(at) && it.boundsInRoot.height > it.size.height - 1 }
            if (here || at == null) keep(File(folder, if (here || screen == 1) "$name.png" else "$name-$screen.png"))
            if (here || !scrollOn()) break
        }
        height = everything
        settle()
    }

    override fun shot(): Bitmap {
        height = metrics.heightPixels
        rest()
        return drawn().also {
            height = everything
            settle()
        }
    }

    /** Until the account page has the answer to its own request, and nothing moves any more. */
    fun rest() {
        for (look in 1..1_000) {
            if (nodes().none { it.says("Refresh") && SemanticsProperties.Disabled in it.config }) break
            Thread.sleep(5)
            settle()
        }
        repeat(5) { settle() }
    }

    private fun drawn() = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).also { draw(Canvas(it)) }

    private fun keep(file: File) {
        val image = drawn()
        file.outputStream().use { image.compress(Bitmap.CompressFormat.PNG, 100, it) }
        image.recycle()
    }

    /** A modal has a shorter viewport than the long account-page fixture. */
    fun revealIssue(words: String) {
        until("server.issues.list")
        repeat(18) {
            if (displays(words)) return
            val list = nodes().first { it.says("server.issues.list") }
            val range = list.config[SemanticsProperties.VerticalScrollAxisRange]
            if (range.value() >= range.maxValue()) error("No issue offers $words")
            list.config[SemanticsActions.ScrollBy].action!!.invoke(0f, list.size.height * .6f)
            rest()
        }
        until(words)
    }

    /** False at the end of the page. */
    private fun scrollOn(): Boolean {
        val page = nodes().filter { SemanticsProperties.VerticalScrollAxisRange in it.config }.maxByOrNull { it.size.width } ?: return false
        val range = page.config[SemanticsProperties.VerticalScrollAxisRange]
        return range.value() < range.maxValue() &&
            page.config[SemanticsActions.ScrollBy].action!!.invoke(0f, page.size.height * .85f)
    }

    override fun close() {
        recomposer.cancel()
        runner.cancel()
        effects.scheduler.runCurrent()
        activity.pause().stop().destroy()
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
        sketch.recycle()
    }
}

/** Pictures that nobody has the rights to: colours of an evening, another one for each film. */
@Composable
private fun Artwork(covers: Covers, content: @Composable () -> Unit) {
    val artwork = remember {
        val keys = (1..3).map { ImageRequestKey(ServerSample.id(it), BrowseImageCategory.Backdrop, BackdropImageSize.W300) }
        val loader = ImageLoader.Builder(RuntimeEnvironment.getApplication())
            .dispatcher(Dispatchers.Unconfined).interceptorDispatcher(Dispatchers.Unconfined)
            .components { add(coil.intercept.Interceptor { chain ->
                val number = (chain.request.data as String).substringAfterLast('/').toInt()
                val picture = if (covers == Covers.Real) evening(number) else covers.read(File(""))
                SuccessResult(BitmapDrawable(chain.request.context.resources, picture), chain.request, DataSource.MEMORY)
            }) }.build()
        ArtworkUi(null, keys.withIndex().associate { (at, key) ->
            key to ImageResolution.Ready(key, "https://films.invalid/$at", "token")
        }, loader, mutableMapOf())
    }
    CompositionLocalProvider(LocalArtworkUi provides artwork, content = content)
}

private fun evening(number: Int): Bitmap = Bitmap.createBitmap(320, 180, Bitmap.Config.ARGB_8888).also { picture ->
    val (sky, ground) = listOf(0xFF27566B to 0xFFE0A458, 0xFF5B2A5E to 0xFFE27D60, 0xFF1F4E3D to 0xFFB8C480)[number]
    val paint = Paint().apply {
        shader = LinearGradient(0f, 0f, 0f, 180f, sky.toInt(), ground.toInt(), Shader.TileMode.CLAMP)
    }
    Canvas(picture).apply {
        drawPaint(paint)
        drawCircle(230f, 70f, 26f, Paint().apply { color = 0xCCFFF3D6.toInt() })
    }
}
