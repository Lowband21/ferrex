package com.ferrex.android.qa

import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.zIndex
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.handoff.*
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.ui.handoff.threeFingerLift
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.serialization.json.*
import java.io.File
import java.util.UUID
import kotlin.math.roundToInt

enum class GestureStudyOrigin { Browse, Player, Room }

/** Offline fixture, separate process, no production dependency graph or remote transport. */
class GestureHandoffQaActivity : ComponentActivity() {
    private var inputSource: LiftRegion? = null
    private var inputLandings: Map<String, LiftRegion> = emptyMap()
    private val inputHandler = Handler(Looper.getMainLooper())
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val lighthouse = assets.open("collection-save-001/movie-11.jpg").use { android.graphics.BitmapFactory.decodeStream(it).asImageBitmap() }
        val lego = assets.open("collection-save-001/movie-09.jpg").use { android.graphics.BitmapFactory.decodeStream(it).asImageBitmap() }
        val initial = runCatching { GestureStudyOrigin.valueOf(intent.getStringExtra("origin") ?: "Browse") }.getOrDefault(GestureStudyOrigin.Browse)
        setContent { FerrexTheme { GestureStudy(initial, lighthouse, lego, { source, gates, origin ->
            inputSource = source?.let { LiftRegion(it.left + origin.x, it.top + origin.y, it.right + origin.x, it.bottom + origin.y) }
            inputLandings = gates.mapValues { (_, r) -> LiftRegion(r.left + origin.x, r.top + origin.y, r.right + origin.x, r.bottom + origin.y) }
        }) { journal -> File(filesDir, "gesture-handoff-001-journal.json").writeText(journal.toString()) } } }
        intent.getStringExtra("gesture_script")?.let { script -> inputHandler.postDelayed({ injectStudyGesture(script) }, 1200) }
    }
    override fun onDestroy() { inputHandler.removeCallbacksAndMessages(null); super.onDestroy() }
    /** Synthetic MotionEvents traverse Android/Compose dispatch; this is not physical input proof. */
    private fun injectStudyGesture(script: String) {
        val source = inputSource ?: return
        val target = inputLandings[when { script.contains("phone") -> "phone"; script.contains("next") -> "next"; else -> "now" }] ?: return
        val start = LiftPoint((source.left + source.right) / 2, (source.top + source.bottom) / 2)
        val end = LiftPoint((target.left + target.right) / 2, (target.top + target.bottom) / 2)
        val downTime = SystemClock.uptimeMillis()
        fun event(count: Int, point: LiftPoint, action: Int) {
            val properties = Array(count) { i -> MotionEvent.PointerProperties().apply { id = i; toolType = MotionEvent.TOOL_TYPE_FINGER } }
            val coordinates = Array(count) { i -> MotionEvent.PointerCoords().apply { x = point.x + (i - 1) * 26; y = point.y; pressure = 1f; size = .08f } }
            val motion = MotionEvent.obtain(downTime, SystemClock.uptimeMillis(), action, count, properties, coordinates, 0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0)
            dispatchTouchEvent(motion); motion.recycle()
        }
        fun post(delay: Long, block: () -> Unit) { inputHandler.postDelayed(block, delay) }
        event(1, start, MotionEvent.ACTION_DOWN)
        post(35) { event(2, start, MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)) }
        if (script == "two") {
            post(130) { event(2, end, MotionEvent.ACTION_MOVE) }
            post(180) { event(2, end, MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)); event(1, end, MotionEvent.ACTION_UP) }
            return
        }
        post(70) { event(3, start, MotionEvent.ACTION_POINTER_DOWN or (2 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)) }
        for (step in 1..8) post(90L + step * 25) { val t = step / 8f; event(3, LiftPoint(start.x + (end.x - start.x) * t, start.y + (end.y - start.y) * t), MotionEvent.ACTION_MOVE) }
        if (script == "cancel") { post(330) { event(3, end, MotionEvent.ACTION_CANCEL) }; return }
        if (script == "four") { post(330) { event(4, end, MotionEvent.ACTION_POINTER_DOWN or (3 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)); event(4, end, MotionEvent.ACTION_CANCEL) }; return }
        val releaseAt = if (script.startsWith("aim")) 8500L else 330L
        post(releaseAt) { event(3, end, MotionEvent.ACTION_POINTER_UP or (2 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)) }
        post(releaseAt + 30) { event(2, end, MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)) }
        post(releaseAt + 60) { event(1, end, MotionEvent.ACTION_UP) }
    }
}

private val authority = HandoffAuthority("https://gesture-study.invalid", "study-account", "isolated-auth")
private fun route(id: String, seconds: Double = 0.0) = PlaybackRouteContract(id, id, BrowseMediaType.Movie, seconds, false, "movie/$id")
private val currentRoute = route("study-lego", 113.0)
private val selectedRoute = route("study-lighthouse")
private val priorQueue = listOf(
    AcceptedProgramEntry("prior-1", route("study-truman"), "The Truman Show"),
    AcceptedProgramEntry("prior-2", selectedRoute, "The Lighthouse"),
)
private fun fixtureSession() = ViewingSessionSnapshot("moving-session", 4, currentRoute, 113000, priorQueue,
    ChannelViewingPosition("after-hours", ChannelTime.Broadcast, 9, "lego-occurrence", 113000, 1000000, 45000))

@Composable
private fun GestureStudy(initial: GestureStudyOrigin, lighthouse: androidx.compose.ui.graphics.ImageBitmap,
                         lego: androidx.compose.ui.graphics.ImageBitmap, onGeometry: (LiftRegion?, Map<String, LiftRegion>, LiftPoint) -> Unit, onJournal: (JsonObject) -> Unit) {
    var origin by remember { mutableStateOf(initial) }
    var roomFence by remember { mutableStateOf(RoomFence("living-room", "room-session", 7, "lego-occurrence")) }
    var operation by remember { mutableStateOf<HandoffOperation?>(null) }
    var feedback by remember { mutableStateOf(LiftFeedback()) }
    var gestureGeneration by remember { mutableIntStateOf(0) }
    var commands by remember { mutableIntStateOf(0) }
    var cancellations by remember { mutableIntStateOf(0) }
    var surfaceOrigin by remember { mutableStateOf(LiftPoint(0f, 0f)) }
    var source by remember { mutableStateOf<LiftRegion?>(null) }
    var gates by remember { mutableStateOf<Map<String, LiftRegion>>(emptyMap()) }
    val haptic = LocalHapticFeedback.current
    val selectedRoom = SelectedRoom(authority, "Living room", roomFence)
    val locked = operation != null
    val landings = gates.filterKeys { if (origin == GestureStudyOrigin.Room) it == "phone" else if (origin == GestureStudyOrigin.Player) it == "now" else it != "phone" }.map { LiftLanding(it.key, it.value) }
    fun submit(landing: String) {
        if (operation != null) return
        val payload = if (origin == GestureStudyOrigin.Browse) HandoffPayload.Browsed(selectedRoute, "The Lighthouse", if (landing == "next") SendTiming.Next else SendTiming.Now)
            else HandoffPayload.MovingSession(if (origin == GestureStudyOrigin.Room) fixtureSession().copy(sessionId = roomFence.sessionId, revision = roomFence.revision) else fixtureSession(), if (origin == GestureStudyOrigin.Room) roomFence.roomId else "this-phone")
        val destination = if (origin == GestureStudyOrigin.Room) HandoffDestination.Phone("this-phone") else HandoffDestination.Room(selectedRoom)
        operation = HandoffOperation(HandoffRequest(UUID.randomUUID().toString(), authority, roomFence, destination, payload))
        commands++
    }
    fun acknowledge() {
        val op = operation ?: return
        val request = op.request
        val queued = (request.payload as? HandoffPayload.Browsed)?.timing == SendTiming.Next
        operation = op.observe(DestinationObservation(request.commandId, request.authority, request.observedRoom, request.destination, request.payload, if (queued) DestinationResult.Queued else DestinationResult.Playing))
    }
    fun region(coordinates: androidx.compose.ui.layout.LayoutCoordinates): LiftRegion {
        val p = coordinates.positionInRoot()
        return LiftRegion(p.x - surfaceOrigin.x, p.y - surfaceOrigin.y, p.x - surfaceOrigin.x + coordinates.size.width, p.y - surfaceOrigin.y + coordinates.size.height)
    }
    LaunchedEffect(source, gates, surfaceOrigin) { onGeometry(source, gates, surfaceOrigin) }
    val phaseText = when (operation?.phase) {
        HandoffPhase.Pending -> "Sending…"
        HandoffPhase.Unknown -> "Not confirmed · Check"
        HandoffPhase.NeedsReview -> "Room changed · Review"
        HandoffPhase.Confirmed -> if ((operation!!.request.payload as? HandoffPayload.Browsed)?.timing == SendTiming.Next) "Next on Living room" else if (origin == GestureStudyOrigin.Room) "Playing on this phone" else "Playing on Living room"
        null -> when (feedback.phase) { LiftPhase.Aiming -> "Release for ${if (feedback.landingId == "phone") "this phone" else feedback.landingId}"; LiftPhase.Lifted -> "Aim at a destination"; LiftPhase.Cancelled -> "Cancelled"; else -> "Three fingers · lift and aim" }
    }
    BackHandler(enabled = operation == null && feedback.phase in setOf(LiftPhase.Lifted, LiftPhase.Aiming)) { feedback = LiftFeedback(LiftPhase.Cancelled); gestureGeneration++ }
    LaunchedEffect(operation, feedback, origin, commands, cancellations) {
        onJournal(buildJsonObject {
            put("boundary", "Offline debug fixture; acknowledgments are manually simulated, no remote transport or real source playback")
            put("origin", origin.name); put("gesture", feedback.phase.name); put("landing", feedback.landingId)
            put("commands", commands); put("cancellations", cancellations)
            put("command_id", operation?.request?.commandId); put("phase", operation?.phase?.name)
            put("may_stop_source", operation?.mayStopSourcePlayback ?: false)
            put("source_playing_fixture", origin != GestureStudyOrigin.Browse && operation?.mayStopSourcePlayback != true)
            put("readback_command_id", operation?.readbackCommandId)
            put("timing", (operation?.request?.payload as? HandoffPayload.Browsed)?.timing?.name)
            put("moving_session_id", (operation?.request?.payload as? HandoffPayload.MovingSession)?.snapshot?.sessionId)
            put("observed_room_session_id", operation?.request?.observedRoom?.sessionId)
            put("route_id", when (val p = operation?.request?.payload) { is HandoffPayload.Browsed -> p.route.targetMediaId; is HandoffPayload.MovingSession -> p.snapshot.route.targetMediaId; else -> null })
            put("queue", JsonArray(((operation?.request?.payload as? HandoffPayload.MovingSession)?.snapshot?.acceptedQueue ?: emptyList()).map { JsonPrimitive(it.occurrenceId) }))
            put("position_ms", (operation?.request?.payload as? HandoffPayload.MovingSession)?.snapshot?.positionMs ?: 0)
            put("lag_ms", (operation?.request?.payload as? HandoffPayload.MovingSession)?.snapshot?.channel?.behindLiveMs ?: 0)
        })
    }
    CompositionLocalProvider(LocalContentColor provides MaterialTheme.colorScheme.onBackground) {
    Column(Modifier.fillMaxSize().background(Color(0xff101d20)).systemBarsPadding().padding(horizontal = 16.dp)) {
        Text("Native gesture study · Offline", Modifier.padding(top = 8.dp), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            GestureStudyOrigin.entries.forEach { value -> FilterChip(selected = origin == value, onClick = { origin = value; feedback = LiftFeedback() }, enabled = !locked, label = { Text(value.name) }) }
        }
        Box(Modifier.weight(1f).fillMaxWidth().clipToBounds().onGloballyPositioned { val p = it.positionInRoot(); surfaceOrigin = LiftPoint(p.x, p.y) }
            .threeFingerLift(source, landings, !locked, { next ->
                if (next.phase == LiftPhase.Lifted && feedback.phase == LiftPhase.Gathering) haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                if (next.phase == LiftPhase.Cancelled && feedback.phase != LiftPhase.Cancelled) cancellations++
                feedback = next
            }, ::submit, gestureGeneration)) {
            Image(if (origin == GestureStudyOrigin.Browse) lighthouse else lego, null, Modifier.fillMaxSize().blur(35.dp).alpha(.22f), contentScale = ContentScale.Crop)
            Column(Modifier.fillMaxWidth().align(Alignment.TopCenter).zIndex(2f).padding(top = 8.dp)) {
                Text("Living room", style = MaterialTheme.typography.titleLarge)
                Text("The Lego Movie · After hours", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedButton(onClick = { submit("now") }, enabled = !locked && origin != GestureStudyOrigin.Room,
                        modifier = Modifier.weight(1f).height(66.dp).onGloballyPositioned { gates = gates + ("now" to region(it)) },
                        colors = ButtonDefaults.outlinedButtonColors(containerColor = if (feedback.landingId == "now") Color(0xff255c64) else Color(0xff172e33))) { Text(if (origin == GestureStudyOrigin.Player) "Continue here" else "Now") }
                    if (origin == GestureStudyOrigin.Browse) OutlinedButton(onClick = { submit("next") }, enabled = !locked,
                        modifier = Modifier.weight(1f).height(66.dp).onGloballyPositioned { gates = gates + ("next" to region(it)) },
                        colors = ButtonDefaults.outlinedButtonColors(containerColor = if (feedback.landingId == "next") Color(0xff255c64) else Color(0xff172e33))) { Text("Next") }
                }
                if (origin == GestureStudyOrigin.Browse) Text("Now plays once · Next follows this film", style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(top = 6.dp))
            }
            Box(Modifier.align(Alignment.Center).size(210.dp, 270.dp).onGloballyPositioned { source = region(it) }) {
            Column(Modifier.align(Alignment.Center)
                .offset { if (operation != null) IntOffset.Zero else IntOffset(feedback.translation.x.roundToInt(), feedback.translation.y.roundToInt()) }
                .semantics {
                    contentDescription = if (origin == GestureStudyOrigin.Browse) "The Lighthouse" else "After hours viewing session, The Lego Movie"
                    customActions = if (locked) emptyList() else if (origin == GestureStudyOrigin.Room) listOf(CustomAccessibilityAction("Bring playback to this phone") { submit("phone"); true })
                        else if (origin == GestureStudyOrigin.Player) listOf(CustomAccessibilityAction("Continue on Living room") { submit("now"); true })
                        else listOf(CustomAccessibilityAction("Play once now on Living room") { submit("now"); true }, CustomAccessibilityAction("Play next on Living room") { submit("next"); true })
                }, horizontalAlignment = Alignment.CenterHorizontally) {
                Image(if (origin == GestureStudyOrigin.Browse) lighthouse else lego, null,
                    Modifier.width(138.dp).height(205.dp).clip(RoundedCornerShape(10.dp)).graphicsLayer { scaleX = if (feedback.phase == LiftPhase.Lifted || feedback.phase == LiftPhase.Aiming) 1.05f else 1f; scaleY = scaleX }, contentScale = ContentScale.Crop)
                Text(if (origin == GestureStudyOrigin.Browse) "The Lighthouse" else "The Lego Movie", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp))
                if (origin != GestureStudyOrigin.Browse) Text("1:53 · 45 sec behind live", style = MaterialTheme.typography.labelMedium)
            }
            }
            Column(Modifier.align(Alignment.BottomCenter).zIndex(2f).fillMaxWidth().padding(bottom = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                if (origin == GestureStudyOrigin.Room) OutlinedButton(onClick = { submit("phone") }, enabled = !locked,
                    modifier = Modifier.fillMaxWidth().height(60.dp).onGloballyPositioned { gates = gates + ("phone" to region(it)) }) { Text("Continue on this phone") }
                Text(phaseText, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 8.dp))
                if (operation == null) Text("Pull back or release outside to cancel", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (origin != GestureStudyOrigin.Browse) Text(if (operation?.mayStopSourcePlayback == true) "Source stopped · fixture" else "Source keeps playing · fixture", style = MaterialTheme.typography.labelSmall)
            }
        }
        HorizontalDivider()
        Text("Isolated outcomes", style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(top = 8.dp))
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            TextButton(onClick = ::acknowledge, enabled = operation?.phase == HandoffPhase.Pending) { Text("Ack") }
            TextButton(onClick = { operation = operation?.responseLost() }, enabled = operation?.phase == HandoffPhase.Pending) { Text("Lose reply") }
            TextButton(onClick = { roomFence = roomFence.copy(revision = roomFence.revision + 1); operation = operation?.targetChanged(roomFence) }, enabled = operation?.phase in setOf(HandoffPhase.Pending, HandoffPhase.Unknown)) { Text("Stale room") }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            TextButton(onClick = ::acknowledge, enabled = operation?.phase == HandoffPhase.Unknown) { Text("Check") }
            TextButton(onClick = { operation = null; feedback = LiftFeedback(); gestureGeneration++ }) { Text(if (operation?.phase == HandoffPhase.NeedsReview) "Fresh review" else "Reset fixture") }
        }
    }
    }
}
