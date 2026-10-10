package com.ferrex.android.core.di

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/** Services owned by one application process, never by a view or Activity. */
internal interface AndroidSessionServices : AutoCloseable {
    fun start()
    suspend fun initializeAuthentication()
}

/**
 * One graph and one auth initialization across Activity recreation and graph reentry.
 * close is explicit owner disposal (also used by tests), not an Activity lifecycle hook.
 */
internal class AndroidSessionRuntime<T : AndroidSessionServices>(
    private val createServices: (String) -> T,
    dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
) : AutoCloseable {
    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private var services: T? = null
    private var deviceName: String? = null
    private var closed = false

    @Synchronized
    fun getOrStart(deviceName: String): T {
        check(!closed) { "Android session runtime is closed" }
        services?.let {
            check(this.deviceName == deviceName) { "Android session runtime already belongs to another device identity" }
            return it
        }
        val created = createServices(deviceName)
        try {
            created.start()
        } catch (failure: Throwable) {
            try {
                created.close()
            } catch (cleanup: Throwable) {
                failure.addSuppressed(cleanup)
            }
            throw failure
        }
        this.deviceName = deviceName
        services = created
        scope.launch { created.initializeAuthentication() }
        return created
    }

    @Synchronized
    override fun close() {
        if (closed) return
        closed = true
        scope.cancel()
        services?.close()
    }
}
