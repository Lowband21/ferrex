package com.ferrex.android.core.playback

import android.content.Context
import android.content.SharedPreferences
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged

/** The network that this device uses, each time that it is another one. */
internal fun networks(context: Context): Flow<Network> = callbackFlow {
    val connectivity = context.applicationContext.getSystemService(ConnectivityManager::class.java)
    val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) { trySend(network) }
    }
    connectivity.registerDefaultNetworkCallback(callback)
    awaitClose { connectivity.unregisterNetworkCallback(callback) }
}.distinctUntilChanged()

/**
 * The most bits a second that playback may take on mobile data. Off until the viewer sets it: the original plays
 * there too. A preference of this device, excluded from backup and device transfer.
 */
internal class MobileDataLimit(context: Context) {
    private val app = context.applicationContext
    private val preferences = app.getSharedPreferences("mobile-data-limit-v1", Context.MODE_PRIVATE)

    fun read(): Long? = preferences.getLong(KEY, 0).takeIf { it > 0 }
    fun write(bitsPerSecond: Long?) = preferences.edit().putLong(KEY, bitsPerSecond ?: 0).apply()

    /** What is allowed on the connection in use, null for everything. */
    val allowed: Flow<Long?> get() = combine(chosen, costly) { limit, costs -> limit.takeIf { costs } }.distinctUntilChanged()

    private val chosen: Flow<Long?> get() = callbackFlow {
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> trySend(read()) }
        preferences.registerOnSharedPreferenceChangeListener(listener)
        trySend(read())
        awaitClose { preferences.unregisterOnSharedPreferenceChangeListener(listener) }
    }

    /** Whether this device uses mobile data, its own or that of a phone it is connected to. */
    private val costly: Flow<Boolean> get() = callbackFlow {
        val connectivity = app.getSystemService(ConnectivityManager::class.java)
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
                trySend(networkCapabilities.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) ||
                    !networkCapabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED))
            }
        }
        connectivity.registerDefaultNetworkCallback(callback)
        awaitClose { connectivity.unregisterNetworkCallback(callback) }
    }

    private companion object { const val KEY = "bits-per-second" }
}
