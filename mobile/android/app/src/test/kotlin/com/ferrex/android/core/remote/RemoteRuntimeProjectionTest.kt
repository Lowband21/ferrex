package com.ferrex.android.core.remote

import android.content.Context
import com.ferrex.android.core.api.*
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.EncryptedAuthStorage
import com.ferrex.android.core.playback.PlaybackSessionHost
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import okhttp3.OkHttpClient
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.UUID

@RunWith(RobolectricTestRunner::class)
@Config(manifest=Config.NONE,sdk=[28])
@OptIn(ExperimentalCoroutinesApi::class)
class RemoteRuntimeProjectionTest {
    private val dispatcher=StandardTestDispatcher()
    private fun id()=Id(UUID.randomUUID().toString())
    @Before fun main() { Dispatchers.setMain(dispatcher) }
    @After fun close() { Dispatchers.resetMain() }

    @Test fun newPlayReplacesTheFollowUsedByTheActualControllerUi()=runTest(dispatcher) {
        val context=RuntimeEnvironment.getApplication()
        val http=OkHttpClient()
        val config=ServerConfig()
        val credentials=AuthInterceptor()
        val storage=EncryptedAuthStorage { context.getSharedPreferences("runtime-projection",Context.MODE_PRIVATE) }
        val auth=AuthManager(FerrexApiClient(http,config),storage,config,credentials,
            TokenRefreshAuthenticator(config,credentials),"Synthetic phone","test",reconnectScope=backgroundScope)
        val host=PlaybackSessionHost(bind={ error("controller-only trace has no local launch") },
            changes=MutableStateFlow(Unit),makePlayer={ error("controller-only trace has no player") },ownerScope=backgroundScope)
        val runtime=RemoteRuntime(context,auth,credentials,host,http,backgroundScope) { null }
        try {
            // Keep the transport quiescent: submitting over an outage still replaces
            // the previous controller interaction before any server result arrives.
            val old=id()
            runtime.select(DeviceKey(id(),id()))
            runtime.follow(old)
            assertEquals(old,runtime.followed.value)
            assertTrue(runtime.play(Item(id(),Kind.Video)))
            assertNull("the UI StateFlow cannot retain the old followed session after a new Play",runtime.followed.value)
        } finally {
            runtime.close()
            host.close()
            http.dispatcher.executorService.shutdown()
            http.connectionPool.evictAll()
        }
    }
}
