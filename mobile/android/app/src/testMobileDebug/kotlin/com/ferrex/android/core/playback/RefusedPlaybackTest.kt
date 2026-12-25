package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.CH_MEDIA
import com.ferrex.android.core.channels.ChannelPlaybackContext
import com.ferrex.android.core.channels.channelBinding
import com.ferrex.android.core.channels.personalTicket
import com.ferrex.android.core.di.AcknowledgedChannelStreamPreparation
import com.ferrex.android.core.di.ChannelStreamCredentials
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The server gives no ticket. Then its name for the reason decides, since a 403 alone is taken for a sign-in that has ended. */
@OptIn(ExperimentalCoroutinesApi::class)
class RefusedPlaybackTest {
    private val route = PlaybackRouteContract("a0000000-0000-0000-0000-000000000001", CH_MEDIA, BrowseMediaType.Episode, null, true, "")

    /** What becomes of a refusal for this [reason] on both ways to a ticket: for a film, and for a channel. */
    private suspend fun refused(reason: String): List<ApiResult<*>> = MockWebServer().use { server ->
        repeat(2) { server.enqueue(MockResponse().setResponseCode(403).setHeader("X-Media-Error", reason)) }
        val film = OkHttpPlaybackTicketTransport(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) })
        val channel = AcknowledgedChannelStreamPreparation { ChannelStreamCredentials("token") { true } }
        val context = ChannelPlaybackContext.Personal(channelBinding(server.url("/").toString()), 3, 2, personalTicket())
        listOf(film.fetchTicket(route.targetMediaId), channel.prepare(context, route, null))
    }

    @Test fun anAccountThatMayNotPlayReadsThatAtOnce() = runTest {
        for (answer in refused("playback-not-allowed")) {
            var asked = 0
            val controller = PlaybackController(route, object : PlaybackTicketTransport {
                override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> {
                    asked++
                    return answer as ApiResult.HttpError
                }
            }, PlaybackStreamUrlFactory(ServerConfig().apply { setUrl("https://ferrex.example") }), null, scope = this, onSessionInvalidated = {})
            controller.prepare()
            advanceUntilIdle()
            val failure = (controller.state.value as PlaybackPlayerState.Error).failure
            assertEquals("This account may not play films. An administrator of this server can allow it.", failure.message)
            assertFalse("nobody has to sign in again", failure.isAuthFailure)
            assertTrue("an administrator can allow it meanwhile", failure.userRetryable)
            assertEquals("asking again comes to the same", 1, asked)
        }
    }

    @Test fun aFileThatTheServerCannotReadIsNoEndedSignIn() = runTest {
        for (answer in refused("file-inaccessible"))
            assertEquals(PlaybackFailureKind.InaccessibleFile, PlaybackFailureMapper.fromApiResult(answer).kind)
    }
}
