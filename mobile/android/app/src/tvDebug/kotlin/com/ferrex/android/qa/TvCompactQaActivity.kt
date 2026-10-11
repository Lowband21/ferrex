package com.ferrex.android.qa

import android.os.Bundle
import android.content.Intent
import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.serialization.json.*
import java.io.File
import java.util.UUID

/** Isolated authored-data host for production leaves. No session, controller, HTTP or playback. */
class TvCompactQaActivity : ComponentActivity() {
    private data class Command(val sequence: Long, val name: String, val index: Int, val mode: String?)
    private var command by mutableStateOf<Command?>(null)
    private lateinit var journalWriter: TvQaJournalStore.Writer

    override fun onStart() {
        super.onStart()
        if (::journalWriter.isInitialized) journalWriter.start()
    }

    override fun onStop() {
        if (::journalWriter.isInitialized) journalWriter.stop()
        super.onStop()
    }

    override fun onDestroy() {
        // Dispose callbacks may run during super.onDestroy; retire this writer first.
        if (::journalWriter.isInitialized) journalWriter.close()
        super.onDestroy()
    }
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (!::journalWriter.isInitialized || !journalWriter.isCurrent()
            || intent.getStringExtra("invocation_id") != journalWriter.invocationId) return
        command = Command(intent.getLongExtra("command_sequence",SystemClock.elapsedRealtimeNanos()), intent.getStringExtra("command").orEmpty(), intent.getIntExtra("index", 0), intent.getStringExtra("mode"))
    }
    @OptIn(ExperimentalComposeUiApi::class)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val invocationId = intent.getStringExtra("invocation_id") ?: UUID.randomUUID().toString()
        journalWriter = journalStore(filesDir).claim(invocationId)
        val fixtureDir=File(filesDir,"compact-tv-preview")
        val fixtureFile=File(fixtureDir,"fixture.json")
        if(!fixtureFile.isFile) { setContent { Text("Missing explicit TV preview fixture") }; return }
        val rows=Json.parseToJsonElement(fixtureFile.readText()).jsonArray.map { it.jsonObject }
        if(rows.isEmpty()) { setContent { Text("Empty explicit TV preview fixture") }; return }
        val scene=intent.getStringExtra("scene") ?: "browse"
        val missing=intent.getBooleanExtra("missing_art",false)
        val cold=intent.getBooleanExtra("cold_metadata",false)
        val large=intent.getBooleanExtra("large_text",false)
        val longText=intent.getBooleanExtra("long_text",false)
        val scope=ServerCacheScope.from("https://compact-tv-preview.invalid","authored-preview")
        val resolutions=mutableMapOf<ImageRequestKey,ImageResolution>()
        fun image(row:JsonObject,field:String):ImageRequestKey? {
            if(missing) return null
            val path=row[field]?.jsonPrimitive?.contentOrNull ?: return null
            val file=File(fixtureDir,path)
            if(!file.isFile) return null
            val id=UUID.nameUUIDFromBytes((row.getValue("id").jsonPrimitive.content+":"+field).toByteArray()).toString()
            val key=ImageRequestKey(id,if(field=="poster") BrowseImageCategory.Poster else BrowseImageCategory.Backdrop)
            resolutions[key]=ImageResolution.Ready(key,file.toURI().toString(),"isolated-file-$field")
            return key
        }
        val sourceCards=rows.mapIndexed { index,row ->
            val id=UUID.nameUUIDFromBytes(row.getValue("id").jsonPrimitive.content.toByteArray()).toString()
            LibraryMediaCard("movie:preview:$id",row.getValue("title").jsonPrimitive.content + if(longText) " — An unusually long authored title to verify wrapping and retained actions" else "",
                "${row.getValue("year").jsonPrimitive.content} · ${row.getValue("runtime_minutes").jsonPrimitive.content}m",
                "Authored cinema preview",MediaRouteArgs(BrowseMediaType.Movie,id,"preview-library",BrowseSourceSurface.LibraryGrid),
                image(row,"poster"),null,row.getValue("year").jsonPrimitive.content,
                backdropKey=image(row,"backdrop"))
        }
        val count=intent.getIntExtra("member_count",sourceCards.size).coerceIn(1,10000)
        val cards=List(count) { index -> sourceCards[index % sourceCards.size].let { card ->
            if(index < sourceCards.size) card else card.copy(stableKey="${card.stableKey}:authored-occurrence-$index")
        } }
        val members=cards.mapIndexed { i,card -> CollectionMember("preview-occurrence-$i",CollectionMediaId("movie",card.route.mediaId),card.title,card.subtitle,i) }
        val byId=sourceCards.associateBy { it.route.mediaId }
        val summaries=sourceCards.zip(rows).associate { (card,row) -> card.stableKey to BrowseMediaPresentation(
            year=row.getValue("year").jsonPrimitive.content,runtimeMinutes=row.getValue("runtime_minutes").jsonPrimitive.int,
            genres=row["genres"]?.jsonArray?.map { it.jsonPrimitive.content }.orEmpty(),synopsis=row["synopsis"]?.jsonPrimitive?.contentOrNull) }
        val loader=ImageLoader.Builder(this).build()
        var action="none"
        var viewport="pending"
        var viewportWidth=0;var viewportHeight=0;var viewportDensity=0f;var viewportFontScale=0f
        var liveRequesters=0
        var indexIdentity=0
        var projectionCalls=0
        var renderedCommandSequence=0L
        var renderedMode="pending"
        var renderedCount=0
        val controlLayouts=mutableMapOf<String,TvCompactControlLayout>()
        val projectedOccurrences=mutableSetOf<String>()
        fun journal(focus:TvFocusRestorer,grid:androidx.compose.foundation.lazy.grid.LazyGridState) {
            val record=buildJsonObject {
                put("boundary","Isolated authored fixture; real TV leaves, focus, image rendering and callbacks. No authenticated production route/controller/playback acceptance.")
                put("invocation_id",journalWriter.invocationId)
                put("writer_id",journalWriter.writerId);put("app_pid",android.os.Process.myPid())
                put("scene",scene);put("action",action);put("viewport",viewport)
                put("rendered_command_sequence",renderedCommandSequence)
                put("view_mode",renderedMode);put("render_count",renderedCount)
                put("window_pixels",buildJsonArray { add(viewportWidth);add(viewportHeight) })
                put("density",viewportDensity);put("font_scale",viewportFontScale)
                put("window_dp",buildJsonArray { add(if(viewportDensity>0) viewportWidth/viewportDensity else 0f);add(if(viewportDensity>0) viewportHeight/viewportDensity else 0f) })
                put("focus_surface",focus.state.lastTarget(focus.screen)?.surface)
                put("focus_item",focus.state.lastTarget(focus.screen)?.item)
                put("first_visible",grid.firstVisibleItemIndex);put("scroll_offset",grid.firstVisibleItemScrollOffset)
                put("member_count",count);put("live_requesters",liveRequesters);put("index_identity",indexIdentity)
                put("projection_calls",projectionCalls);put("distinct_projected_occurrences",projectedOccurrences.size)
                put("visible_cells",grid.layoutInfo.visibleItemsInfo.size)
                put("control_layout_bounds",buildJsonArray {
                    controlLayouts.toSortedMap().forEach { (tag,layout) -> add(buildJsonObject {
                        put("tag",tag)
                        put("size_pixels",buildJsonArray { add(layout.sizePixels.width);add(layout.sizePixels.height) })
                        put("bounds_pixels",buildJsonArray {
                            add(layout.boundsPixels.left);add(layout.boundsPixels.top)
                            add(layout.boundsPixels.right);add(layout.boundsPixels.bottom)
                        })
                    }) }
                })
                put("monotonic_ns",SystemClock.elapsedRealtimeNanos())
            }.toString()
            journalWriter.publish(record)
        }
        setContent { FerrexTheme(tv=true) { ModernBrowseTypography {
            val normalDensity=LocalDensity.current
            val density=if(large) Density(normalDensity.density,1.3f) else normalDensity
            CompositionLocalProvider(LocalDensity provides density) {
                val focus=rememberTvFocusRestorer(TvGridFocusPolicy.SCREEN_GRID)
                val grid=rememberLazyGridState()
                var wide by remember { mutableStateOf(scene!="posters") }
                var detail by remember { mutableStateOf<CollectionMember?>(null) }
                var appliedCommandSequence by remember { mutableLongStateOf(0L) }
                val toolbarEntry=remember { androidx.compose.ui.focus.FocusRequester() }
                val memberEntry=remember { androidx.compose.ui.focus.FocusRequester() }
                LaunchedEffect(Unit) {
                    val index=intent.getIntExtra("restore_index",-1)
                    if(index in members.indices) focus.record(TvGridFocusPolicy.SURFACE_CARDS,if(scene=="browse") cards[index].stableKey else members[index].itemKey + if(wide) ":play" else "")
                }
                LaunchedEffect(command) {
                    command?.let { c ->
                        when(c.name) {
                        "jump" -> {
                            val index=c.index.coerceIn(members.indices)
                            action="Authored far restore $index"
                            grid.scrollToItem(0)
                            focus.record(TvGridFocusPolicy.SURFACE_CARDS,if(scene=="browse") cards[index].stableKey else members[index].itemKey + if(wide) ":play" else "")
                        }
                        "mode" -> { wide=c.mode!="posters"; action="Authored mode ${c.mode}" }
                        "recompose" -> { action="Authored recomposition ${c.sequence}" }
                        "toolbar" -> { toolbarEntry.requestFocus() }
                        }
                        // Explicitly invalidate this composition even for a no-op data recomposition.
                        appliedCommandSequence=c.sequence
                    }
                    journal(focus,grid)
                }
                val frameCommandSequence=appliedCommandSequence
                val frameMode=if(scene=="browse") "browse" else if(wide) "wide" else "posters"
                SideEffect {
                    renderedCommandSequence=frameCommandSequence;renderedMode=frameMode;renderedCount++
                    journal(focus,grid)
                }
                CompositionLocalProvider(LocalTvCompactControlBoundsObserver provides { tag,layout ->
                    if(layout==null) controlLayouts.remove(tag) else controlLayouts[tag]=layout
                    journal(focus,grid)
                }, LocalTvGridFocusObserver provides { observation ->
                    liveRequesters=observation.liveRequesters;indexIdentity=observation.indexIdentity;journal(focus,grid)
                }) {
                SelectedBackgroundHost(enabled=true, modifier=Modifier.semantics { testTagsAsResourceId = true }.onSizeChanged {
                    viewportWidth=it.width;viewportHeight=it.height;viewportDensity=density.density;viewportFontScale=density.fontScale
                    viewport="${it.width}x${it.height}px; density=${density.density}; dp=${it.width/density.density}x${it.height/density.density}; fontScale=${density.fontScale}; localFontScaleOverride=$large"
                    journal(focus,grid)
                }) {
                    if(detail!=null) {
                        BackHandler { detail=null }
                        SideEffect { liveRequesters=0;journal(focus,grid) }
                        // Reviewer-only intent panel, deliberately distinct from a real detail/player route.
                        Column(Modifier.fillMaxSize().padding(36.dp),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                            TvCompactText("Isolated action observation",TvCompactTextRole.Section)
                            TvCompactText(detail!!.title,TvCompactTextRole.Heading)
                            TvCompactText("$action. No production detail resolution or playback was performed.")
                            TvCompactButton("Return",{detail=null})
                        }
                    } else if(scene=="browse") {
                        val library=LibraryInfo("preview-library","Authored cinema preview",LibraryKind.Movies)
                        TvLibraryGridScreen(HomeLibraryTab.Movies,library,null,listOf(library),emptyList(),library.id,null,setOf(library.id),emptySet(),
                            {},{},{},MovieSortMode.TitleAsc,MovieFilterMode.All,{},{},MovieIndexUiState.Idle,IndexedMovieCards(cards,0,0),emptyList(),
                            cards.size,0,LibraryFreshness.Empty,"Retry",resolutions,loader,scope,focus,grid,
                            onSelect={card->action="Details ${card.route.mediaId}";detail=members.first { it.mediaId.id==card.route.mediaId }},
                            onSyncSelected={},onRetryAll={},onClearSelected={},onClearAll={},onChangeServer={},onResetConnection={},onOpenDiagnostics={},onBack={finish()})
                    } else {
                        Column(Modifier.fillMaxSize().padding(TvCompactGeometry.contentPadding),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                            TvCompactText("Strange company",TvCompactTextRole.Heading)
                            TvButtonRow(listOf(
                                TvButtonAction("wide","Wide",TvActionRole.Cache,selected=wide){wide=true},
                                TvButtonAction("posters","Posters",TvActionRole.Cache,selected=!wide){wide=false}),
                                focusRestorer=focus,surfaceKey="collection-view",compact=true,
                                entryFocusRequester=toolbarEntry,onMoveDown={runCatching {memberEntry.requestFocus();true}.getOrDefault(false)})
                            TvCollectionMemberGrid(members,cardForMember={ member ->
                                projectionCalls++;projectedOccurrences.add(member.itemKey)
                                if(cold) null else byId[member.mediaId.id]
                            },wide=wide,directoryPreview=false,
                                images=resolutions,imageLoader=loader,scope=scope,restorer=focus,grid=grid,
                                autoFocus=focus.state.lastTarget(focus.screen)?.surface!="collection-view",
                                onMember={action="Details ${it.itemKey}";detail=it},onPlay={action="Play ${it.itemKey}";detail=it},
                                presentation={summaries[it.stableKey]},playable={true},playLabel={"Play"},modifier=Modifier.weight(1f),
                                entryFocusRequester=memberEntry,onMoveUp={runCatching {toolbarEntry.requestFocus();true}.getOrDefault(false)})
                        }
                    }
                }
            }
                }
        } } }
    }
    companion object {
        private var store: TvQaJournalStore? = null
        @Synchronized private fun journalStore(directory: File): TvQaJournalStore =
            store ?: TvQaJournalStore(directory).also { store = it }
    }
}
