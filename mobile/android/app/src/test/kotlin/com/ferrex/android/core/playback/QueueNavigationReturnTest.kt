@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback

import android.app.Application
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.navigation.AndroidNavigation
import com.ferrex.android.ui.player.QueueReturnOrigin
import com.ferrex.android.ui.player.completeQueueReturn
import com.ferrex.presentation.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[28],application=Application::class)
class QueueNavigationReturnTest {
    private fun id(n:Int)="00000000-0000-4000-8000-${n.toString().padStart(12,'0')}"
    private fun route(n:Int)=PlaybackRouteContract(id(100+n),id(n),BrowseMediaType.Episode,0.0,true,
        MediaRouteArgs(BrowseMediaType.Episode,id(n),id(90),BrowseSourceSurface.Search,seriesId=id(80),
            selectedSeasonId=id(if(n<3) 81 else 82),selectedEpisodeId=id(n)).toRouteString())
    private fun host(parent:CoroutineScope):PlaybackSessionHost {
        val scope=CoroutineScope(parent.coroutineContext+SupervisorJob(parent.coroutineContext[Job]))
        return PlaybackSessionHost({ route -> BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},
            preparationSource=PlaybackPreparationSource {ApiResult.Success(PreparedPlayback(route,"https://example.test/stream",0,60))}) },
            MutableStateFlow(Unit),{object:SessionPlayer {
                override val media3:androidx.media3.common.Player?=null
                override val positionMs=0L;override val durationMs=100_000L;override val playing=false
                override fun prepare(playback:PreparedPlayback) {};override fun listen(events:SessionPlayer.Events) {};override fun release() {}
            }},ownerScope=scope)
    }
    @Test fun crossSeasonBackAndFinalEofUseOneParentThenReturnToOriginalCallerOnPhoneAndTv()=runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            for(form in listOf(FormFactor.PHONE,FormFactor.TV)) for(finalEof in listOf(false,true)) {
                val host=host(backgroundScope)
                try {
                    val nav=AndroidNavigation(form) {Now(0uL,0)}
                    nav.bind(Authority("account","server",1u,1u));nav.permitted(listOf(id(90)))
                    nav.selectDestination(PhoneShellDestination.Search)
                    val original=nav.caller
                    assertTrue(nav.openDetail(nav.caller,MediaRouteArgs(BrowseMediaType.Episode,id(1),id(90),
                        BrowseSourceSurface.Search,seriesId=id(80),selectedSeasonId=id(81),selectedEpisodeId=id(1))))
                    val layer=requireNotNull(nav.playStarted(nav.caller));nav.playbackInstalled(layer)
                    assertTrue(host.launch(route(1)));runCurrent()
                    assertTrue(host.launch(route(3)));runCurrent() // Actual last source crosses into season 2.
                    val origin=QueueReturnOrigin(host.launchId,nav.caller,layer)
                    host.queueReturnOriginLaunch=host.launchId
                    val target=QueueSeriesReturn(id(80),id(82),id(3),id(90))
                    val row=QueueItem(id(3),id(3),"Last episode","S02 E01",null,100_000uL,0uL,false,false,true)
                    val queue=PlaybackQueueBinding(host,read={PlaybackQueueSnapshot(
                        QueueFacts(QueueSource.SERIES,"Series",id(3),1u,null,null,false,upNext=null,channelNextTurn=false),
                        listOf(row),returnTarget=target)},start={_,_,_->false})
                    host.queueBinding=queue;queue.refresh()
                    var stops=0;nav.stopPlayback={stops++;host.finish()}
                    if(finalEof) assertTrue(queue.ended(route(3))) else assertTrue(host.returnFromSeriesQueue())
                    val request=requireNotNull(host.queueReturnRequest.value)
                    assertTrue(completeQueueReturn(nav,origin,request,host))
                    assertNull(host.activeRoute);assertEquals(1,stops)
                    assertEquals(BrowseMediaType.Series,nav.detailRoute!!.mediaType)
                    assertEquals(id(82),nav.detailRoute!!.selectedSeasonId);assertEquals(id(3),nav.detailRoute!!.selectedEpisodeId)
                    assertEquals(2u,nav.view.depth)
                    nav.back(BackSource.EXPLICIT)
                    assertEquals(PhoneShellDestination.Search,nav.destination);assertNull(nav.detailRoute)
                    assertEquals(original,nav.caller);assertEquals(1,stops)
                } finally {host.close()}
            }
        } finally {Dispatchers.resetMain()}
    }
    /** The screens were built anew while a title that had ended still rested, and nobody remembers the page it came from. */
    @Test fun aReturnThatNobodyCanAnswerDoesNotKeepThePageBelowLocked()=runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val host=host(backgroundScope)
        try {
            val nav=AndroidNavigation {Now(0uL,0)}
            nav.bind(Authority("account","server",1u,1u));nav.permitted(listOf(id(90)))
            val layer=requireNotNull(nav.playStarted(nav.caller));nav.playbackInstalled(layer)
            assertTrue(host.launch(route(1)));runCurrent()
            host.requestQueueReturn(route(1),QueueSeriesReturn(id(80),id(81),id(1),id(90)))
            val request=requireNotNull(host.queueReturnRequest.value)
            // While the title is there, the page can still be captured.
            assertFalse(completeQueueReturn(nav,null,request,host))
            assertEquals(request,host.queueReturnRequest.value)
            host.finish()
            assertFalse(completeQueueReturn(nav,null,request,host))
            assertNull(host.queueReturnRequest.value)
        } finally {host.close();Dispatchers.resetMain()}
    }
    @Test fun staleReturnAfterReplacementNeitherNavigatesNorConsumesNewerReturn()=runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val host=host(backgroundScope)
        try {
            val nav=AndroidNavigation {Now(0uL,0)}
            nav.bind(Authority("account","server",1u,1u));nav.permitted(listOf(id(90)))
            val layer=requireNotNull(nav.playStarted(nav.caller));nav.playbackInstalled(layer)
            assertTrue(host.launch(route(1)));runCurrent()
            val old=QueueReturnOrigin(host.launchId,nav.caller,layer)
            host.requestQueueReturn(route(1),QueueSeriesReturn(id(80),id(81),id(1),id(90)))
            val stale=requireNotNull(host.queueReturnRequest.value)
            assertTrue(host.launch(route(3)));runCurrent()
            host.requestQueueReturn(route(3),QueueSeriesReturn(id(80),id(82),id(3),id(90)))
            val current=requireNotNull(host.queueReturnRequest.value)
            var stops=0;nav.stopPlayback={stops++;host.finish()}
            assertFalse(completeQueueReturn(nav,old,stale,host))
            assertEquals(current,host.queueReturnRequest.value);assertEquals(0,stops);assertNull(nav.detailRoute)
        } finally {host.close();Dispatchers.resetMain()}
    }
}
