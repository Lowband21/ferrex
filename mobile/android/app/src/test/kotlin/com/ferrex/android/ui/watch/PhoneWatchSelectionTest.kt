package com.ferrex.android.ui.watch

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.watch.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

class PhoneWatchSelectionTest {
    private fun id(n: Int)="00000000-0000-4000-8000-${n.toString().padStart(12,'0')}"
    private val library=id(1)
    private val authority=CollectionAuthority("http://localhost:8080",id(2),"login","grant",1)
    private fun bundle(count: Int=2): DetailLoadResult.Series {
        val series=SeriesDetail(id(3),library,"Selected series",null,null,null,1,count,1,count,null,null,null,emptyList(),null,null,false,1234,DetailImageSet())
        val season=SeasonDetail(id(4),1,"Season 1",null,null,count,30,DetailImageSet())
        val episodes=(1..count).map { EpisodeDetail(id(100+it),library,series.id,1,it,"Episode $it",null,null,30,1234,id(1000+it),"episode.mkv",DetailImageSet(),seasonId=season.id) }
        val special=episodes.first().copy(id=id(99),seasonNumber=0)
        return DetailLoadResult.Series(MediaRouteArgs(BrowseMediaType.Series,series.id,library,BrowseSourceSurface.LibraryGrid),
            SeriesBundleDetail(series,listOf(season),mapOf(1 to episodes,0 to listOf(special)),EpisodesAvailability.Available(count+1)))
    }
    private class Transport {
        var previews=0;var writes=0;var scope:BulkWatchScope?=null
        val owner=BulkWatchController({ BulkWatchSession("fixture",{true},
            {previews++;scope=it.scope;GlobalWatchReply.Success(BulkWatchReceipt(2,2,0,7))},
            {_,_->writes++;GlobalWatchReply.Success(BulkWatchReceipt(2,2,0,8))}) }) {}
    }
    @Test fun indexSelectionResolvesExactlyItsSeriesWithAnEmptyLegacyCacheAndDeduplicatesEpisodes() = runTest {
        val detail=bundle();val selection=PhoneWatchSelection();selection.toggle(detail.route)
        selection.toggle(detail.route.copy(mediaType=BrowseMediaType.Episode,mediaId=detail.detail.episodes.first().id))
        val empty=LibraryRepositoryState()
        assertTrue(DetailCache.resolve(empty,detail.route) is DetailLoadResult.Missing)
        val calls=mutableListOf<CollectionMediaId>()
        val resolver=object:CollectionOccurrenceResolver {
            override suspend fun resolve(authority:CollectionAuthority,id:CollectionMediaId):ApiResult<DetailLoadResult> {
                assertEquals(this@PhoneWatchSelectionTest.authority,authority);calls+=id;return ApiResult.Success(detail)
            }
        }
        val transport=Transport()
        selection.request(transport.owner,true,{ target -> resolvePhoneWatchDetail(target,emptyList(),resolver,authority,{it==library},{true}) },{true})
        assertEquals(listOf(CollectionMediaId("series",detail.route.mediaId)),calls)
        assertEquals(BulkWatchState.Phase.Confirm,transport.owner.state.value.phase)
        assertEquals(detail.detail.episodes.filter { it.seasonNumber>0 }.map { MediaId(MediaId.Kind.Episode,WireUuid(it.id)) }.toSet(),(transport.scope as BulkWatchScope.Items).ids.toSet())
        assertEquals(1,transport.previews);assertEquals(0,transport.writes)
    }
    @Test fun retainedDetailHydrationIsReusedWithoutResolvingOrSyncingTheLibrary() = runTest {
        val detail=bundle();val selection=PhoneWatchSelection();selection.toggle(detail.route)
        val resolver=object:CollectionOccurrenceResolver {
            override suspend fun resolve(authority:CollectionAuthority,id:CollectionMediaId):ApiResult<DetailLoadResult> = error("Retained exact-authority metadata must be reused")
        }
        val transport=Transport()
        selection.request(transport.owner,false,{ target -> resolvePhoneWatchDetail(target,listOf(detail),resolver,authority,{it==library},{true}) },{true})
        assertEquals(1,transport.previews);assertEquals(BulkWatchState.Phase.Confirm,transport.owner.state.value.phase)
    }
    @Test fun delayedResolutionCannotPreviewAfterSelectionOrAccountChanges() = runTest {
        for (retireAccount in listOf(false,true)) {
            val detail=bundle();val selection=PhoneWatchSelection();selection.toggle(detail.route)
            val gate=CompletableDeferred<DetailLoadResult>();var current=true;val transport=Transport()
            val pending=async { runCatching {selection.request(transport.owner,true,{gate.await()},{current})} }
            runCurrent()
            if(retireAccount) current=false else selection.clear()
            gate.complete(detail)
            assertTrue(pending.await().isFailure)
            assertEquals(0,transport.previews);assertEquals(0,transport.writes)
        }
    }
    @Test fun expansionOverFiveHundredRejectsTheWholeSelectionBeforePreview() = runTest {
        val detail=bundle(501);val selection=PhoneWatchSelection();selection.toggle(detail.route);val transport=Transport()
        assertTrue(runCatching {selection.request(transport.owner,true,{detail},{true})}.isFailure)
        assertEquals(0,transport.previews);assertEquals(0,transport.writes)
    }
}
