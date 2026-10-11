package com.ferrex.android.core.appearance

import android.content.Context
import com.ferrex.android.core.appearance.background.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.concurrent.ThreadLocalRandom

internal const val DEFAULT_TRANSPORTED = "08293e68257a642e2b90430449835298baa674b28287a168c49dd34f65dce6ac"
internal const val DEFAULT_NORMAL = "acae977e1b5f6874689c058af5be6b2106834d1cea209aef14c3e04abe267982"
internal const val DEFAULT_REDUCED = "ddb55483c9e4995f808c7207c4fbc455e48a2f7788a79e129feb6558381b1d91"

data class BackgroundPatternInfo(
    val structure: StructureRecipe, val identity: String, val transported: String, val selectionRevision: Long,
)
data class BackgroundRecoveryInfo(val operationId: String, val candidate: BackgroundPatternInfo,
    val priorAvailable: Boolean, val location: BackgroundManifestLocation, val legacy: Boolean)
data class BackgroundCandidateInfo(val epoch: Long, val pattern: BackgroundPatternInfo, val renderedHue: Int? = null)
data class BackgroundRuntimeState(
    val scope: String, val initialized: Boolean = false, val hue: Int = 0, val huePending: Boolean = false,
    val selected: BackgroundPatternInfo? = null, val candidate: BackgroundCandidateInfo? = null,
    val selectedImage: BackgroundImageHandle? = null, val candidateImage: BackgroundImageHandle? = null,
    val selectedRenderedHue: Int? = null, val candidateRenderedHue: Int? = null,
    val selectedFallback: Boolean = false,
    val initializationRetryAvailable: Boolean = false,
    val displayedPattern: BackgroundPatternInfo? = null, val observedSelection: BackgroundPatternInfo? = null,
    val recovery: BackgroundRecoveryInfo? = null, val priorSelectionUnavailable: Boolean = false,
    val hueSave: BackgroundSaveOutcome? = null, val patternSave: BackgroundSaveOutcome? = null,
    val acceptedUse: Boolean = false, val completedRows: Int = 0, val totalRows: Int = 0, val issue: String? = null,
)

internal data class BackgroundPatternIntent(val epoch: Long, val structure: StructureRecipe)
internal data class BackgroundDesired(val hue: Int? = null, val hueEpoch: Long = 0, val patternEpoch: Long = 0, val pattern: BackgroundPatternIntent? = null, val retryEpoch: Long = 0)
internal data class BackgroundUse(val patternEpoch: Long, val identity: String, val expectedSelectionRevision: Long)
internal data class BackgroundReconcile(val kind: BackgroundRecordKind, val operationId: String, val retry: Boolean)

internal sealed interface BackgroundEvent {
    data class InitializationFailed(val selected: BackgroundPatternInfo, val message: String) : BackgroundEvent
    data class PatternRecovery(val restore: BackgroundRestore) : BackgroundEvent
    data class Restored(val restore: BackgroundRestore, val selected: BackgroundPatternInfo) : BackgroundEvent
    data class Candidate(val epoch: Long, val pattern: BackgroundPatternInfo, val hue: Int) : BackgroundEvent
    data class Image(val target: BackgroundTarget, val patternEpoch: Long, val hueEpoch: Long, val patternIdentity: String, val hue: Int, val handle: BackgroundImageHandle, val fallback: Boolean = false, val bundledFallback: Boolean = false) : BackgroundEvent
    data class Saved(val outcome: BackgroundSaveOutcome, val hueEpoch: Long? = null, val pattern: BackgroundPatternRecord? = null, val selectionChanged: Boolean = false) : BackgroundEvent
    data class Progress(val epoch: Long, val completed: Int, val total: Int) : BackgroundEvent
    data class Failure(val target: BackgroundTarget, val epoch: Long, val message: String) : BackgroundEvent
}

/** Retained Application owner. Its synchronized metadata contains no mutable numerical owners. */
internal class BackgroundRepository(
    val scope: String,
    workerFactory: ((BackgroundEvent) -> Boolean) -> BackgroundWorker,
    private val seed: () -> Long = { ThreadLocalRandom.current().nextLong(0x1_0000_0000L) },
) : AutoCloseable {
    private val mutable = MutableStateFlow(BackgroundRuntimeState(scope))
    val state: StateFlow<BackgroundRuntimeState> = mutable.asStateFlow()
    private var desired = BackgroundDesired()
    private var started = false
    private var closed = false
    private val worker = workerFactory(::event)

    @Synchronized fun start() {
        check(!closed)
        if (started) return
        started = true
        worker.submit(desired)
        worker.start()
    }

    @Synchronized fun setHue(hue: Int) {
        check(!closed); require(hue in 0..65535)
        desired = desired.copy(hue = hue, hueEpoch = Math.addExact(desired.hueEpoch, 1))
        mutable.value = mutable.value.copy(hue = hue, huePending = true, hueSave = null,
            candidate = mutable.value.candidate?.copy(renderedHue = null), issue = null)
        worker.submit(desired)
    }

    @Synchronized fun regenerate(): Boolean {
        check(!closed)
        if (mutable.value.acceptedUse) return false
        val epoch = Math.addExact(desired.patternEpoch, 1)
        val recipe = StructureRecipe.create(seed()) // Exactly one draw per accepted explicit intent.
        desired = desired.copy(patternEpoch = epoch, pattern = BackgroundPatternIntent(epoch, recipe))
        mutable.value = mutable.value.copy(candidate = null, candidateImage = null, candidateRenderedHue = null,
            patternSave = null, completedRows = 0, totalRows = 0, issue = null)
        worker.submit(desired)
        return true
    }

    @Synchronized fun cancelCandidate(): Boolean {
        check(!closed)
        if (mutable.value.acceptedUse) return false
        desired = desired.copy(patternEpoch = Math.addExact(desired.patternEpoch, 1), pattern = null)
        mutable.value = mutable.value.copy(candidate = null, candidateImage = null, candidateRenderedHue = null, completedRows = 0, totalRows = 0)
        worker.submit(desired)
        return true
    }

    @Synchronized fun useCandidate(expectedIdentity: String): Boolean {
        check(!closed)
        val current = mutable.value
        val candidate = current.candidate ?: return false
        if (current.displayedPattern?.identity != current.selected?.identity || current.displayedPattern?.selectionRevision != current.selected?.selectionRevision) return false
        if (current.acceptedUse || candidate.pattern.identity != expectedIdentity || candidate.renderedHue != current.hue) return false
        if (!worker.acceptUse(BackgroundUse(candidate.epoch, expectedIdentity, current.selected?.selectionRevision ?: 0))) return false
        mutable.value = current.copy(acceptedUse = true, patternSave = null)
        return true
    }

    @Synchronized fun checkOperation(kind: BackgroundRecordKind, id: String) { check(!closed); worker.reconcile(BackgroundReconcile(kind, id, false)) }
    @Synchronized fun retryOperation(kind: BackgroundRecordKind, id: String) { check(!closed); worker.reconcile(BackgroundReconcile(kind, id, true)) }
    @Synchronized fun retryWork() {
        check(!closed)
        desired = desired.copy(retryEpoch = Math.addExact(desired.retryEpoch, 1))
        mutable.value = mutable.value.copy(issue = null)
        worker.submit(desired)
    }

    @Synchronized private fun event(event: BackgroundEvent): Boolean {
        if (closed) return false
        val current = mutable.value
        mutable.value = when (event) {
            is BackgroundEvent.InitializationFailed -> current.copy(initialized = false, initializationRetryAvailable = true,
                selected = event.selected,
                selectedImage = current.selectedImage.takeIf { current.selected?.identity == event.selected.identity },
                selectedRenderedHue = current.selectedRenderedHue.takeIf { current.selected?.identity == event.selected.identity }, issue = event.message)
            is BackgroundEvent.Restored -> current.copy(initialized = true, initializationRetryAvailable = false,
                hue = desired.hue ?: event.restore.hue?.hue ?: 0, selected = event.selected.takeUnless { event.restore.priorUnavailable },
                observedSelection = event.restore.observedPattern?.info(), recovery = event.restore.recovery?.info(),
                priorSelectionUnavailable = event.restore.priorUnavailable,
                selectedImage = current.selectedImage.takeIf { current.selected?.identity == event.selected.identity },
                selectedRenderedHue = current.selectedRenderedHue.takeIf { current.selected?.identity == event.selected.identity },
                hueSave = event.restore.pending.firstOrNull { it.kind == BackgroundRecordKind.Hue },
                patternSave = event.restore.pending.firstOrNull { it.kind == BackgroundRecordKind.Pattern },
                acceptedUse = event.restore.pending.any { it.kind == BackgroundRecordKind.Pattern && it.status != BackgroundSaveStatus.Durable },
                issue = event.restore.issues.firstOrNull())
            is BackgroundEvent.PatternRecovery -> current.copy(observedSelection = event.restore.observedPattern?.info(),
                recovery = event.restore.recovery?.info(), priorSelectionUnavailable = event.restore.priorUnavailable)
            is BackgroundEvent.Candidate -> {
                if (desired.pattern?.epoch != event.epoch || event.hue != current.hue) return false
                current.copy(candidate = BackgroundCandidateInfo(event.epoch, event.pattern), completedRows = 0, totalRows = 0)
            }
            is BackgroundEvent.Image -> {
                val identity = if (event.target == BackgroundTarget.Selected) current.selected?.identity else current.candidate?.pattern?.identity
                if ((identity != event.patternIdentity && !(current.priorSelectionUnavailable && event.bundledFallback && event.target == BackgroundTarget.Selected)) || (!event.fallback && (event.hueEpoch != desired.hueEpoch || event.hue != current.hue))) return false
                if (event.target == BackgroundTarget.Candidate && event.patternEpoch != desired.pattern?.epoch) return false
                if (event.target == BackgroundTarget.Selected) current.copy(selectedImage = event.handle,
                    selectedRenderedHue = event.hue.takeUnless { event.bundledFallback }, selectedFallback = event.bundledFallback,
                    displayedPattern = current.selected)
                else current.copy(candidateImage = event.handle, candidateRenderedHue = event.hue,
                    candidate = current.candidate?.copy(renderedHue = event.hue))
            }
            is BackgroundEvent.Saved -> {
                if (event.outcome.kind == BackgroundRecordKind.Hue) {
                    if (event.hueEpoch != null && event.hueEpoch != desired.hueEpoch) return false
                    current.copy(hueSave = event.outcome, huePending = false)
                } else if (event.selectionChanged && event.outcome.status == BackgroundSaveStatus.Durable && event.pattern != null) {
                    desired = desired.copy(pattern = null)
                    worker.submit(desired)
                    current.copy(selected = event.pattern.info(), observedSelection = event.pattern.info(), recovery = null,
                        priorSelectionUnavailable = false, candidate = null, candidateImage = null,
                        candidateRenderedHue = null, patternSave = event.outcome, acceptedUse = false)
                } else current.copy(patternSave = event.outcome)
            }
            is BackgroundEvent.Progress -> {
                if (event.epoch != desired.pattern?.epoch) return false
                current.copy(completedRows = event.completed, totalRows = event.total)
            }
            is BackgroundEvent.Failure -> {
                if (event.target == BackgroundTarget.Candidate && event.epoch != desired.patternEpoch) return false
                current.copy(issue = event.message)
            }
        }
        return true
    }

    @Synchronized override fun close() { if (!closed) { closed = true; worker.close() } }
    internal fun awaitStopped(milliseconds: Long = 5000) = worker.awaitStopped(milliseconds)

    companion object {
        fun android(context: Context): BackgroundRepository {
            val application = context.applicationContext
            val scope = application.packageName
            return BackgroundRepository(scope, { events -> BackgroundWorker(scope = scope,
                storeFactory = { checkpoint -> BackgroundStore({ application.noBackupFilesDir.toPath().resolve("appearance/v1") }, scope, checkpoint = checkpoint) },
                asset = { name, length -> application.assets.open(name).use { input ->
                    val bytes = ByteArray(length); var offset = 0
                    while (offset < length) { val count = input.read(bytes, offset, length - offset); require(count > 0) { "Truncated background asset" }; offset += count }
                    require(input.read() == -1) { "Oversized background asset" }; bytes
                } }, events = events,
            ) })
        }
    }
}

internal fun BackgroundPatternRecord.info() = BackgroundPatternInfo(structure, structureIdentity, transported, revision)

internal fun BackgroundPatternRecovery.info() = BackgroundRecoveryInfo(operationId, candidate.info(), !priorUnavailable, location, legacy)
