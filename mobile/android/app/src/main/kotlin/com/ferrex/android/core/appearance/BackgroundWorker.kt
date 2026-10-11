package com.ferrex.android.core.appearance

import com.ferrex.android.core.appearance.background.*
import kotlinx.serialization.json.*
import java.nio.ByteBuffer
import java.util.UUID
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

internal interface BackgroundTask<T> : AutoCloseable {
    fun advance(): BackgroundProgress
    fun finish(): T
}
internal data class BackgroundMaterialPixels(val normal: ByteArray, val reduced: ByteArray, val normalHash: String, val reducedHash: String)
internal interface BackgroundEngine {
    fun structure(recipe: StructureRecipe): BackgroundTask<TransportedSource>
    fun material(source: TransportedSource, hue: Int): BackgroundTask<BackgroundMaterialPixels>
}

/** The only thread allowed to touch jobs, borrowed owners, file records or bitmap pixel setters. */
internal class BackgroundWorker(
    private val scope: String,
    private val storeFactory: (() -> Unit) -> BackgroundStore,
    private val asset: (String, Int) -> ByteArray,
    private val events: (BackgroundEvent) -> Boolean,
    private val bitmapFactory: () -> BackgroundBitmapAdapter = { BackgroundBitmapAdapter() },
    engineFactory: ((String, Int) -> ByteArray) -> BackgroundEngine = { KernelBackgroundEngine(it) },
    private val clock: () -> Long = System::nanoTime,
    private val deadlineNanos: Long = TimeUnit.SECONDS.toNanos(20),
) : AutoCloseable {
    private val desired = AtomicReference(BackgroundDesired())
    private val use = AtomicReference<BackgroundUse?>(null)
    private val hueCheck = AtomicReference<BackgroundReconcile?>(null)
    private val patternCheck = AtomicReference<BackgroundReconcile?>(null)
    private val wake = ArrayBlockingQueue<Unit>(1)
    private val started = AtomicBoolean(false)
    private val closed = AtomicBoolean(false)
    private val stopped = CountDownLatch(1)
    private val executor = Executors.newSingleThreadExecutor { runnable -> Thread(runnable, "FerrexBackground").apply { isDaemon = true } }
    private val engine by lazy { engineFactory(asset) }
    private lateinit var store: BackgroundStore
    private lateinit var bitmaps: BackgroundBitmapAdapter
    private lateinit var selected: BackgroundPatternRecord
    private var selectedSource: TransportedSource? = null
    private var candidateSource: TransportedSource? = null
    private var candidate: BackgroundPatternRecord? = null
    private var candidateEpoch: Long = -1
    private var selectedRenderedHue: Int? = null
    private var selectedDisplay: BackgroundDisplayRecord? = null
    private var heldBeforeDisplay: BackgroundDisplayRecord? = null
    private var patternOperationPending = false
    private var pendingPatternOperation: String? = null
    private var candidateRenderedHue: Int? = null
    private var storedHue: BackgroundHueRecord? = null
    private var persistedHueEpoch = -1L
    private var heldHue: HueWrite? = null
    private var handledRetryEpoch = 0L
    private var initializationFallbackIdentity: String? = null
    private var failedSelected: String? = null
    private var failedCandidate: String? = null
    private var active: Active? = null
    private var heldUse: BackgroundPatternRecord? = null
    private var lastPatternEpoch = -1L
    private var invalidPattern = false

    /** Only a proven unpublished attempt may live here; uncertain writes belong to the journal. */
    private data class HueWrite(val hue: Int, val epoch: Long, val expectedRevision: Long, val operationId: String)

    private data class Active(val target: BackgroundTarget, val epoch: Long, val hueEpoch: Long, val hue: Int,
        val structureIdentity: String, val start: Long, val structure: BackgroundTask<TransportedSource>? = null,
        val material: BackgroundTask<BackgroundMaterialPixels>? = null, var lastProgress: Int = 0)

    fun submit(value: BackgroundDesired) { if (!closed.get()) { desired.set(value); wake.offer(Unit) } }
    fun acceptUse(value: BackgroundUse): Boolean = !closed.get() && use.compareAndSet(null, value).also { if (it) wake.offer(Unit) }
    fun reconcile(value: BackgroundReconcile) { if (!closed.get()) { (if (value.kind == BackgroundRecordKind.Hue) hueCheck else patternCheck).set(value); wake.offer(Unit) } }
    fun start() {
        check(!closed.get())
        if (started.compareAndSet(false, true)) executor.execute(::run)
    }
    override fun close() {
        if (closed.compareAndSet(false, true)) {
            wake.offer(Unit)
            executor.shutdown()
            if (!started.get()) stopped.countDown()
        }
    }
    fun awaitStopped(milliseconds: Long): Boolean = stopped.await(milliseconds, TimeUnit.MILLISECONDS)

    private fun run() {
        try {
            var ready = false
            var initializationAttemptEpoch: Long? = null
            while (!closed.get()) {
                if (!ready) {
                    val retryEpoch = desired.get().retryEpoch
                    if (initializationAttemptEpoch == retryEpoch) { wake.take(); continue }
                    initializationAttemptEpoch = retryEpoch
                    try {
                        if (!::store.isInitialized) store = storeFactory { check(!closed.get()) { "Background owner stopped" } }
                        if (!::bitmaps.isInitialized) bitmaps = bitmapFactory()
                        initialize()
                        ready = true
                        initializationFallbackIdentity = null
                    } catch (failure: Exception) {
                        if (!closed.get()) initializationFailed(failure)
                    }
                    continue
                }
                try { if (!step()) wake.take() }
                catch (failure: Exception) {
                    val task = active; cancelActive()
                    val value = desired.get(); val target = task?.target ?: BackgroundTarget.Selected
                    val stale = task != null && ((task.material != null && task.hueEpoch != value.hueEpoch) ||
                        (task.target == BackgroundTarget.Candidate && task.epoch != value.pattern?.epoch))
                    if (!stale) fail(target, value, failure.message ?: failure.javaClass.simpleName)
                }
            }
        } finally { cancelActive(); executor.shutdown(); stopped.countDown() }
    }

    private fun initializationFailed(failure: Exception) {
        if (!::selected.isInitialized) selected = defaultRecord(scope).copy(revision = 0)
        val message = "Background initialization failed: ${failure.message}; retryWork can retry initialization"
        events(BackgroundEvent.InitializationFailed(selected.info(), message))
        if (::bitmaps.isInitialized && initializationFallbackIdentity != selected.structureIdentity) {
            try {
                render(BackgroundTarget.Selected, defaultPixels(BackgroundVariant.Normal), DEFAULT_NORMAL, 0,
                    desired.get(), fallback = true, bundledFallback = true)
                if (!closed.get()) initializationFallbackIdentity = selected.structureIdentity
            } catch (fallback: Exception) {
                events(BackgroundEvent.Failure(BackgroundTarget.Selected, 0, "$message; bundled fallback unavailable: ${fallback.message}"))
            }
        }
    }

    private fun initialize() {
        var restore = store.restore()
        storedHue = restore.hue
        invalidPattern = restore.patternWorkBlocked
        selected = restore.pattern ?: defaultRecord(store.scope).copy(revision = 0)
        if (restore.pattern == null && !restore.priorUnavailable && !invalidPattern && restore.pending.none { it.kind == BackgroundRecordKind.Pattern }) {
            val normal = defaultPixels(BackgroundVariant.Normal); val reduced = defaultPixels(BackgroundVariant.Reduced)
            store.protect(setOf(DEFAULT_NORMAL, DEFAULT_REDUCED, DEFAULT_TRANSPORTED))
            store.writeBlob(ByteBuffer.wrap(normal), DEFAULT_NORMAL); store.writeBlob(ByteBuffer.wrap(reduced), DEFAULT_REDUCED)
            val outcome = store.commitPattern(defaultRecord(store.scope), 0, defaultWithoutTransport = true)
            restore = store.restore()
            selected = restore.pattern ?: selected
            if (outcome.status != BackgroundSaveStatus.Durable && restore.pending.none { it.kind == BackgroundRecordKind.Pattern }) {
                throw IllegalStateException("Default publication was not completed: ${outcome.message}")
            }
            if (outcome.status != BackgroundSaveStatus.Durable) restore = restore.copy(issues = restore.issues + "Default publication: ${outcome.message}")
        }
        refreshPattern(restore, publish = false)
        events(BackgroundEvent.Restored(restore, selected.info()))
        val display = restore.recovery?.display
        val variant = display?.variant ?: BackgroundVariant.Normal
        val cache = restore.cache
        val choices = buildList {
            if (cache != null) add(BackgroundDisplayRecord(selected.structureIdentity, selected.revision,
                if (variant == BackgroundVariant.Normal) cache.normal else cache.reduced, cache.material, variant))
            add(display ?: BackgroundDisplayRecord(selected.structureIdentity, selected.revision, selected.normal, selected.material))
        }
        var pixels: ByteArray? = null
        var restoredDisplay: BackgroundDisplayRecord? = null
        if (!restore.priorUnavailable) for (choice in choices) {
            val verified = runCatching { store.readBlob(choice.image) }.getOrNull() ?: continue
            pixels = verified; restoredDisplay = choice; break
        }
        if (pixels == null) {
            events(BackgroundEvent.Failure(BackgroundTarget.Selected, 0, "Saved prior image unavailable; bundled fallback displayed"))
            pixels = defaultPixels(BackgroundVariant.Normal)
        }
        val restored = restoredDisplay
        val bundled = restored == null || restored.bundledFallback
        render(BackgroundTarget.Selected, pixels, restored?.image ?: DEFAULT_NORMAL, if (bundled) 0 else restored!!.material.hueTurnU16, desired.get(),
            fallback = true, bundledFallback = bundled, variant = restored?.variant ?: BackgroundVariant.Normal,
            materialAlgorithm = if (bundled) BACKGROUND_MATERIAL_ALGORITHM else restored!!.material.algorithm)
        updateProtection()
    }

    private fun refreshPattern(restore: BackgroundRestore, publish: Boolean = true) {
        invalidPattern = restore.patternWorkBlocked
        pendingPatternOperation = restore.recovery?.operationId
        patternOperationPending = restore.pending.any { it.kind == BackgroundRecordKind.Pattern && it.status != BackgroundSaveStatus.Durable }
        restore.recovery?.let { heldUse = it.candidate }
        if (publish) events(BackgroundEvent.PatternRecovery(restore))
    }

    private fun step(): Boolean {
        val value = desired.get()
        hueCheck.getAndSet(null)?.let { reconcileOperation(it); return true }
        patternCheck.getAndSet(null)?.let { reconcileOperation(it); return true }
        if (handledRetryEpoch != value.retryEpoch) {
            handledRetryEpoch = value.retryEpoch
            heldHue?.takeIf { it.epoch == value.hueEpoch }?.let { attempt ->
                if (store.restore().pending.none { it.kind == BackgroundRecordKind.Hue }) {
                    reconcileOperation(BackgroundReconcile(BackgroundRecordKind.Hue, attempt.operationId, true))
                    return true
                }
            }
        }
        if (value.hue != null && persistedHueEpoch != value.hueEpoch) {
            val attempt = HueWrite(value.hue, value.hueEpoch, storedHue?.revision ?: 0, operation())
            val outcome = store.persistHue(attempt.hue, attempt.expectedRevision, attempt.operationId)
            if (outcome.status == BackgroundSaveStatus.NotPublished && outcome.operationId == attempt.operationId) heldHue = attempt
            else if (heldHue?.operationId != outcome.operationId || outcome.status != BackgroundSaveStatus.Blocked) heldHue = null
            if (outcome.status == BackgroundSaveStatus.Durable) storedHue = store.restore().hue
            persistedHueEpoch = value.hueEpoch
            events(BackgroundEvent.Saved(outcome, hueEpoch = value.hueEpoch))
            return true
        }
        use.getAndSet(null)?.let { accepted ->
            val record = candidate
            if (record == null || candidateEpoch != accepted.patternEpoch || record.structureIdentity != accepted.identity || selected.revision != accepted.expectedSelectionRevision) {
                events(BackgroundEvent.Saved(BackgroundSaveOutcome(BackgroundRecordKind.Pattern, operation(), BackgroundSaveStatus.NotPublished, message = "Candidate changed before acceptance")))
            } else {
                heldUse = record.copy(revision = Math.addExact(selected.revision, 1), operationId = operation())
                heldBeforeDisplay = selectedDisplay
                updateProtection()
                val outcome = commitHeldPattern()
                if (outcome.status == BackgroundSaveStatus.Durable) applySelection(heldUse!!, outcome)
                else { events(BackgroundEvent.Saved(outcome)); refreshPattern(store.restore()) }

            }
            return true
        }
        if (value.patternEpoch != lastPatternEpoch && heldUse == null && !patternOperationPending) {
            if (active?.target == BackgroundTarget.Candidate) cancelActive()
            candidate = null; candidateSource = null; candidateRenderedHue = null; candidateEpoch = value.pattern?.epoch ?: -1
            bitmaps.drop(BackgroundTarget.Candidate); lastPatternEpoch = value.patternEpoch
            updateProtection()
        }
        val hue = value.hue ?: storedHue?.hue ?: 0
        val selectedKey = "${selected.structureIdentity}:$hue:${value.hueEpoch}:${value.retryEpoch}"
        val candidateKey = "${value.patternEpoch}:$hue:${value.hueEpoch}:${value.retryEpoch}"
        val selectedDirty = !invalidPattern && selectedRenderedHue != hue && failedSelected != selectedKey
        val task = active
        if (task != null) {
            val changed = if (task.target == BackgroundTarget.Selected) task.structureIdentity != selected.structureIdentity
            else value.pattern?.epoch != task.epoch || value.pattern.structure.identitySha256() != task.structureIdentity
            val staleMaterial = task.material != null && (task.hueEpoch != value.hueEpoch || task.hue != hue)
            val materialPriority = task.target == BackgroundTarget.Candidate && task.structure != null && selectedDirty
            if (changed || staleMaterial || materialPriority) { cancelActive(); return true }
            if (clock() - task.start >= deadlineNanos) throw IllegalStateException("Background publication deadline exceeded")
            val progress = task.structure?.advance() ?: task.material!!.advance()
            if (progress is BackgroundProgress.Pending && progress.completedRows - task.lastProgress >= 144) {
                task.lastProgress = progress.completedRows
                events(BackgroundEvent.Progress(task.epoch, progress.completedRows, progress.totalRows))
            }
            if (progress == BackgroundProgress.Complete) {
                if (task.structure != null) structureReady(task, task.structure.finish())
                else materialReady(task, task.material!!.finish())
                active = null
            }
            return true
        }
        if (selectedDirty) {
            if (selectedSource == null) loadOrStart(BackgroundTarget.Selected, selected.structure, selected.transported, value, hue)
            else startMaterial(BackgroundTarget.Selected, selectedSource!!, value, hue)
            return true
        }
        val pattern = value.pattern
        if (pattern != null && heldUse == null && !patternOperationPending && failedCandidate != candidateKey) {
            if (candidateSource == null) loadOrStart(BackgroundTarget.Candidate, pattern.structure, null, value, hue)
            else if (candidateRenderedHue != hue) startMaterial(BackgroundTarget.Candidate, candidateSource!!, value, hue)
            else return false
            return true
        }
        return false
    }

    private fun loadOrStart(target: BackgroundTarget, recipe: StructureRecipe, expected: String?, value: BackgroundDesired, hue: Int) {
        recipe.validate()
        if (expected != null) {
            val restored = runCatching { requireMemory(2L * BACKGROUND_RGBA_BYTES); TransportedSource.restore(recipe, store.readBlob(expected), expected) }.getOrNull()
            if (restored != null) { selectedSource = restored; return }
        }
        requireMemory(10L * 1024 * 1024)
        val start = clock()
        active = Active(target, value.pattern?.epoch ?: 0, value.hueEpoch, hue, recipe.identitySha256(), start, structure = engine.structure(recipe))
    }

    private fun startMaterial(target: BackgroundTarget, source: TransportedSource, value: BackgroundDesired, hue: Int) {
        if (target == BackgroundTarget.Selected) require(selected.material.algorithm == BACKGROUND_MATERIAL_ALGORITHM) { "Unsupported saved material algorithm" }
        requireMemory(2L * BACKGROUND_RGBA_BYTES)
        val start = clock()
        active = Active(target, value.pattern?.epoch ?: 0, value.hueEpoch, hue, source.recipe.identitySha256(), start, material = engine.material(source, hue))
    }

    private fun structureReady(task: Active, source: TransportedSource) {
        if (task.target == BackgroundTarget.Selected) {
            require(source.sha256 == selected.transported) { "Saved structure hash cannot be reproduced" }
            selectedSource = source
        } else {
            val intent = desired.get().pattern
            if (intent?.epoch != task.epoch || intent.structure.identitySha256() != task.structureIdentity) return
            candidateSource = source; candidateEpoch = task.epoch
        }
        updateProtection(extra = setOf(source.sha256))
        store.writeBlob(source.rgba(), source.sha256)
    }

    private fun materialReady(task: Active, pixels: BackgroundMaterialPixels) {
        val value = desired.get()
        val hue = value.hue ?: storedHue?.hue ?: 0
        fun current(): Boolean {
            val now = desired.get()
            return !closed.get() && task.hueEpoch == now.hueEpoch && task.hue == (now.hue ?: storedHue?.hue ?: 0) &&
                (task.target != BackgroundTarget.Candidate || now.pattern?.epoch == task.epoch)
        }
        if (!current()) return
        require(backgroundSha256(pixels.normal) == pixels.normalHash && backgroundSha256(pixels.reduced) == pixels.reducedHash)
        updateProtection(setOf(pixels.normalHash, pixels.reducedHash))
        store.writeBlob(ByteBuffer.wrap(pixels.normal), pixels.normalHash)
        store.writeBlob(ByteBuffer.wrap(pixels.reduced), pixels.reducedHash)
        if (!current()) return
        checkDeadline(task.start)
        if (task.target == BackgroundTarget.Candidate) {
            val source = candidateSource!!
            candidate = BackgroundPatternRecord(scope = store.scope, revision = selected.revision + 1, operationId = "candidate-${task.epoch}", structure = source.recipe,
                structureIdentity = task.structureIdentity, transported = source.sha256, material = MaterialRecipe.create(hue), normal = pixels.normalHash, reduced = pixels.reducedHash)
            if (!events(BackgroundEvent.Candidate(task.epoch, candidate!!.info(), hue))) return
        } else {
            runCatching { store.cacheMaterial(BackgroundMaterialCache(scope = store.scope, selectionRevision = selected.revision,
                structureIdentity = selected.structureIdentity, material = MaterialRecipe.create(hue), normal = pixels.normalHash, reduced = pixels.reducedHash), hue, pendingPatternOperation, ::current) }
                .onFailure { if (current()) events(BackgroundEvent.Failure(task.target, task.epoch, "Material cache not saved: ${it.message}")) }
        }
        if (!current()) return
        val variant = if (task.target == BackgroundTarget.Selected) selectedDisplay?.variant ?: BackgroundVariant.Normal else BackgroundVariant.Normal
        render(task.target, if (variant == BackgroundVariant.Normal) pixels.normal else pixels.reduced,
            if (variant == BackgroundVariant.Normal) pixels.normalHash else pixels.reducedHash, hue, value, start = task.start, variant = variant)
        updateProtection()
    }

    private fun checkDeadline(start: Long) { check(clock() - start < deadlineNanos) { "Background publication deadline exceeded" } }
    private fun render(target: BackgroundTarget, bytes: ByteArray, hash: String, hue: Int, value: BackgroundDesired, fallback: Boolean = false, bundledFallback: Boolean = false, start: Long? = null, variant: BackgroundVariant = BackgroundVariant.Normal, materialAlgorithm: String = BACKGROUND_MATERIAL_ALGORITHM) {
        val patternId = if (target == BackgroundTarget.Selected) selected.structureIdentity else candidate!!.structureIdentity
        fun current(): Boolean {
            start?.let(::checkDeadline)
            val now = desired.get()
            return !closed.get() && (fallback || (now.hueEpoch == value.hueEpoch && (now.hue ?: storedHue?.hue ?: 0) == hue)) &&
                (target != BackgroundTarget.Candidate || now.pattern?.epoch == value.pattern?.epoch)
        }
        val handle = bitmaps.make(ByteBuffer.wrap(bytes), "$patternId:$hash", ::current) ?: return
        if (events(BackgroundEvent.Image(target, value.pattern?.epoch ?: 0, value.hueEpoch, patternId, hue, handle, fallback, bundledFallback))) {
            bitmaps.adopt(target, handle)
            if (target == BackgroundTarget.Selected) {
                selectedRenderedHue = hue.takeUnless { bundledFallback }
                selectedDisplay = BackgroundDisplayRecord(selected.structureIdentity, selected.revision, hash,
                    MaterialRecipe(materialAlgorithm, hue), variant, bundledFallback)
            }
            else candidateRenderedHue = hue
        } else bitmaps.discard()
    }

    private fun applySelection(record: BackgroundPatternRecord, outcome: BackgroundSaveOutcome) {
        cancelActive()
        selected = record
        selectedSource = candidateSource?.takeIf { it.recipe.identitySha256() == record.structureIdentity }
        candidateSource = null; candidate = null
        val hue = candidateRenderedHue
        candidateRenderedHue = null; selectedRenderedHue = null
        heldUse = null; heldBeforeDisplay = null
        patternOperationPending = false; pendingPatternOperation = null; invalidPattern = false
        events(BackgroundEvent.Saved(outcome, pattern = record, selectionChanged = true))
        val handle = bitmaps.promoteCandidate()
        if (handle != null && hue != null) {
            events(BackgroundEvent.Image(BackgroundTarget.Selected, 0, desired.get().hueEpoch, record.structureIdentity, hue, handle, fallback = true))
            selectedRenderedHue = hue
            selectedDisplay = BackgroundDisplayRecord(record.structureIdentity, record.revision, record.normal, record.material)
        } else {
            // A restored journal has no RAM candidate. Display its verified saved pixels even
            // when a historical algorithm cannot be generated by this version.
            val pixels = runCatching { store.readBlob(record.normal) }.getOrNull()
            if (pixels != null) render(BackgroundTarget.Selected, pixels, record.normal, record.material.hueTurnU16, desired.get(), fallback = true, materialAlgorithm = record.material.algorithm)
            else {
                events(BackgroundEvent.Failure(BackgroundTarget.Selected, 0, "Selected image unavailable; bundled fallback displayed"))
                render(BackgroundTarget.Selected, defaultPixels(BackgroundVariant.Normal), DEFAULT_NORMAL, 0, desired.get(), fallback = true, bundledFallback = true)
            }
        }
        updateProtection()
    }

    private fun commitHeldPattern(): BackgroundSaveOutcome {
        val record = requireNotNull(heldUse)
        return try {
            val display = requireNotNull(heldBeforeDisplay) { "Actual prior displayed image is unavailable" }
            if (display.bundledFallback) {
                requireMemory(2L * BACKGROUND_RGBA_BYTES)
                store.writeBlob(ByteBuffer.wrap(defaultPixels(display.variant)), display.image)
            }
            store.commitPattern(record, record.revision - 1, beforeDisplay = display)
        } catch (failure: Exception) {
            BackgroundSaveOutcome(BackgroundRecordKind.Pattern, record.operationId, BackgroundSaveStatus.NotPublished, message = failure.message)
        }
    }

    private fun reconcileOperation(request: BackgroundReconcile) {
        val hueAttempt = heldHue?.takeIf { request.kind == BackgroundRecordKind.Hue && it.operationId == request.operationId }
        var outcome = if (hueAttempt != null && store.restore().pending.none { it.kind == BackgroundRecordKind.Hue }) {
            if (request.retry) store.persistHue(hueAttempt.hue, hueAttempt.expectedRevision, hueAttempt.operationId)
            else BackgroundSaveOutcome(BackgroundRecordKind.Hue, request.operationId, BackgroundSaveStatus.NotPublished,
                message = "Exact hue operation was not published; explicit retry is available")
        } else store.reconcile(request.kind, request.operationId, request.retry, selectedDisplay)
        if (request.kind == BackgroundRecordKind.Pattern && request.retry && outcome.status == BackgroundSaveStatus.Blocked &&
            outcome.message in listOf("Operation is not pending", "Operation identity changed") && heldUse?.operationId == request.operationId) outcome = commitHeldPattern()
        if (outcome.status == BackgroundSaveStatus.Durable) {
            val restore = store.restore()
            if (request.kind == BackgroundRecordKind.Pattern && restore.observedPattern?.operationId == request.operationId) {
                if (selected != restore.observedPattern) applySelection(restore.observedPattern, outcome)
                // Cleanup of an already selected operation must never promote or clear
                // a later candidate, especially an accepted Use held behind cleanup.
                else if (heldUse == null) events(BackgroundEvent.Saved(outcome))
            }
            else if (request.kind == BackgroundRecordKind.Hue) {
                if (heldHue?.operationId == request.operationId) heldHue = null
                storedHue = restore.hue
                val current = desired.get()
                persistedHueEpoch = if (storedHue?.hue == current.hue) current.hueEpoch else -1
                if (storedHue?.hue == current.hue) events(BackgroundEvent.Saved(outcome, hueEpoch = current.hueEpoch))
            }
        } else {
            if (hueAttempt != null && outcome.status != BackgroundSaveStatus.NotPublished) heldHue = null
            events(BackgroundEvent.Saved(outcome, hueEpoch = if (request.kind == BackgroundRecordKind.Hue) desired.get().hueEpoch else null))
            if (request.kind == BackgroundRecordKind.Pattern) refreshPattern(store.restore())
        }
    }

    private fun fail(target: BackgroundTarget, value: BackgroundDesired, message: String) {
        val hue = value.hue ?: storedHue?.hue ?: 0
        if (target == BackgroundTarget.Selected) failedSelected = "${selected.structureIdentity}:$hue:${value.hueEpoch}:${value.retryEpoch}"
        else failedCandidate = "${value.patternEpoch}:$hue:${value.hueEpoch}:${value.retryEpoch}"
        events(BackgroundEvent.Failure(target, value.patternEpoch, message))
    }
    private fun cancelActive() { active?.structure?.close(); active?.material?.close(); active = null }
    private fun updateProtection(extra: Set<String> = emptySet()) {
        val hashes = extra.toMutableSet()
        hashes.addAll(listOf(selected.transported, selected.normal, selected.reduced))
        selectedDisplay?.let { hashes.add(it.image) }; heldBeforeDisplay?.let { hashes.add(it.image) }
        candidateSource?.let { hashes.add(it.sha256) }
        candidate?.let { hashes.addAll(listOf(it.transported, it.normal, it.reduced)) }
        heldUse?.let { hashes.addAll(listOf(it.transported, it.normal, it.reduced)) }
        store.protect(hashes)
    }
    private fun requireMemory(extra: Long) {
        val raw = (if (selectedSource != null) BACKGROUND_RGBA_BYTES else 0).toLong() + (if (candidateSource != null) BACKGROUND_RGBA_BYTES else 0)
        val accounted = raw + BACKGROUND_RGBA_BYTES + BackgroundTables.RETAINED_BYTES + extra + bitmaps.trackedBytes + 2L * BACKGROUND_RGBA_BYTES + BackgroundStore.METADATA_RESERVE_BYTES
        require(accounted <= 96L * 1024 * 1024) { "Background live allocation admission failed" }
        val runtime = Runtime.getRuntime()
        require(runtime.maxMemory() - (runtime.totalMemory() - runtime.freeMemory()) >= extra + 8L * 1024 * 1024) { "Application heap headroom unavailable" }
    }
    private fun defaultPixels(variant: BackgroundVariant): ByteArray {
        val metadata = asset("background-default/source-flow-fixed-v1/manifest.json", DEFAULT_MANIFEST_BYTES)
        require(backgroundSha256(metadata) == "26767366bd9defc1bf6a6850fd656e92d1ce3f1221ad734a4839d09155049b78") { "Default manifest does not match" }
        val manifest = Json.parseToJsonElement(metadata.decodeToString()).jsonObject
        require(manifest.getValue("width").jsonPrimitive.int == BACKGROUND_WIDTH && manifest.getValue("height").jsonPrimitive.int == BACKGROUND_HEIGHT)
        val name = if (variant == BackgroundVariant.Normal) "normal.rgba" else "reduced.rgba"
        val expected = if (variant == BackgroundVariant.Normal) DEFAULT_NORMAL else DEFAULT_REDUCED
        val spec = manifest.getValue("files").jsonObject.getValue(name).jsonObject
        require(spec.getValue("bytes").jsonPrimitive.int == BACKGROUND_RGBA_BYTES && spec.getValue("sha256").jsonPrimitive.content == expected)
        return asset("background-default/source-flow-fixed-v1/$name", BACKGROUND_RGBA_BYTES).also {
            validateBackgroundRgba(it); require(backgroundSha256(it) == expected)
        }
    }
    private fun operation() = UUID.randomUUID().toString()
    companion object {
        // Frozen product manifest is bounded and read with exact byte length by Android's asset port.
        internal const val DEFAULT_MANIFEST_BYTES = 577
        internal fun defaultRecord(scope: String) = BackgroundPatternRecord(scope = scope, revision = 1, operationId = "bundled-default-v1",
            structure = StructureRecipe.create(104729), structureIdentity = StructureRecipe.create(104729).identitySha256(), transported = DEFAULT_TRANSPORTED,
            material = MaterialRecipe.create(0), normal = DEFAULT_NORMAL, reduced = DEFAULT_REDUCED)
    }
}

internal class KernelBackgroundEngine(private val asset: (String, Int) -> ByteArray) : BackgroundEngine {
    private val source by lazy { CanonicalSource.fromRgba(asset("source-flow-fixed-v1/source.rgba", BACKGROUND_RGBA_BYTES)) }
    private val tables by lazy {
        val files = BackgroundTables.FILES
        val values = files.keys.map { asset("source-flow-fixed-v1/$it", files.getValue(it).first) }
        BackgroundTables.fromBytes(values[0], values[1], values[2], values[3])
    }
    override fun structure(recipe: StructureRecipe): BackgroundTask<TransportedSource> {
        var job: SourceFlowV1.StructureJob? = SourceFlowV1.newJob(recipe, source, tables)
        return object : BackgroundTask<TransportedSource> {
            override fun advance() = job!!.advance(1)
            override fun finish() = job!!.finish().also { job = null }
            override fun close() { job = null }
        }
    }
    override fun material(source: TransportedSource, hue: Int): BackgroundTask<BackgroundMaterialPixels> {
        val job = BackgroundMaterial.newJob(source, MaterialRecipe.create(hue), tables)
        return object : BackgroundTask<BackgroundMaterialPixels> {
            override fun advance() = job.advance(1)
            override fun finish(): BackgroundMaterialPixels {
                val result = job.finish(); val (normal, reduced) = result.takeRgba()
                return BackgroundMaterialPixels(normal, reduced, result.normalSha256, result.reducedSha256)
            }
            override fun close() { job.close() }
        }
    }
}
