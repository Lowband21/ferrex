package com.ferrex.android.core.image

import java.lang.ref.WeakReference
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

internal sealed interface PosterSeedMemoValue {
    data object Idle : PosterSeedMemoValue
    data class Pending(val claim: Long) : PosterSeedMemoValue
    data class Ready(val seed: PosterSeed) : PosterSeedMemoValue
    data class NoResult(val reason: String, val deferred: Boolean = false) : PosterSeedMemoValue
}

/** A permit contains a pure scope/loader fence, never a bitmap, Activity or UI callback. */
internal class PosterSeedPermit(private val authorityCurrent: () -> Boolean) {
    private val active = AtomicBoolean(true)
    fun current(): Boolean = active.get() && authorityCurrent()
    fun close() { active.set(false) }
}

/** One cache entry owns one versioned calculation; the memo never owns its bitmap. */
internal class PosterSeedMemo(val bitmapGeneration: Int) {
    val version = PosterSeedReducer.VERSION
    private val lock = Any()
    private val permits = mutableListOf<WeakReference<PosterSeedPermit>>()
    private var sequence = 0L
    private val mutable = MutableStateFlow<PosterSeedMemoValue>(PosterSeedMemoValue.Idle)
    val state: StateFlow<PosterSeedMemoValue> = mutable.asStateFlow()

    fun attach(permit: PosterSeedPermit) = synchronized(lock) {
        prune()
        // A fresh occurrence cannot authorize work after every prior permit expired or left.
        if (permits.isEmpty() && mutable.value is PosterSeedMemoValue.Pending) mutable.value = PosterSeedMemoValue.Idle
        permits += WeakReference(permit)
    }

    fun release(permit: PosterSeedPermit) = synchronized(lock) {
        permit.close()
        if (!hasPermit() && mutable.value is PosterSeedMemoValue.Pending) mutable.value = PosterSeedMemoValue.Idle
    }

    fun claim(): Long? = synchronized(lock) {
        val value = mutable.value
        if (!hasPermit() || value is PosterSeedMemoValue.Pending || value is PosterSeedMemoValue.Ready ||
            (value is PosterSeedMemoValue.NoResult && !value.deferred)) return@synchronized null
        (++sequence).also { mutable.value = PosterSeedMemoValue.Pending(it) }
    }

    fun current(claim: Long): Boolean = synchronized(lock) {
        (mutable.value as? PosterSeedMemoValue.Pending)?.claim == claim && hasPermit()
    }

    fun complete(claim: Long, value: PosterSeedMemoValue) = synchronized(lock) {
        if ((mutable.value as? PosterSeedMemoValue.Pending)?.claim == claim) {
            mutable.value = if (hasPermit()) value else PosterSeedMemoValue.Idle
        }
    }

    fun abandon(claim: Long) = synchronized(lock) {
        if ((mutable.value as? PosterSeedMemoValue.Pending)?.claim == claim) mutable.value = PosterSeedMemoValue.Idle
    }

    private fun prune() { permits.removeAll { it.get()?.current() != true } }
    private fun hasPermit(): Boolean { prune(); return permits.isNotEmpty() }
}

internal const val POSTER_SEED_MEMO_EXTRA = "ferrex.posterSeed.v1"

/** Never mutate the incoming extras map or drop Coil's sampled/disk-key metadata. */
internal fun posterSeedEntryExtras(extras: Map<String, Any>, generation: Int): Map<String, Any> =
    extras + (POSTER_SEED_MEMO_EXTRA to PosterSeedMemo(generation))
