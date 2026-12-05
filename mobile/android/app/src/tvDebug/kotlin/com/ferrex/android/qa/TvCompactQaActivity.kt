package com.ferrex.android.qa

import android.os.Bundle
import android.content.Intent
import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.key.*
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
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
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.launch
import java.io.File
import java.util.UUID

/** Isolated authored-data host for production leaves. No session, controller, HTTP or playback. */
class TvCompactQaActivity : ComponentActivity() {
    private data class Command(val sequence: Long, val name: String, val mode: String?)
    private var command by mutableStateOf<Command?>(null)
    private lateinit var journalWriter: TvQaJournalStore.Writer
    private var authoredScene = "browse"
    private var authoredActionPanel = false
    private var lastCommandSequence = 0L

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
            || intent.getStringExtra("invocation_id") != journalWriter.invocationId || authoredActionPanel) return
        val name = intent.getStringExtra("command").orEmpty()
        if (name !in setOf("mode", "recompose", "toolbar")) return
        if (name == "mode" && (authoredScene == "browse" || intent.getStringExtra("mode") !in setOf("wide", "posters"))) return
        if (name == "toolbar" && authoredScene == "browse") return
        val sequence=intent.getLongExtra("command_sequence",0L)
        if(sequence<=lastCommandSequence) return
        lastCommandSequence=sequence
        command = Command(sequence, name, intent.getStringExtra("mode"))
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
        require(scene in setOf("browse","wide","posters"))
        authoredScene=scene
        val initialBrowseMode = when (intent.getStringExtra("browse_mode") ?: "posters") {
            "posters" -> BrowseViewMode.Posters
            "wide" -> BrowseViewMode.Wide
            else -> error("Unknown authored Browse mode")
        }
        val missing=intent.getBooleanExtra("missing_art",false)
        val cold=intent.getBooleanExtra("cold_metadata",false)
        val large=intent.getBooleanExtra("large_text",false)
        val longText=intent.getBooleanExtra("long_text",false)
        // Production's caption strings (LibraryBrowseModels): "1990 • 92 min", and every third card in
        // the series form "1990 • 24 episode(s)", the longest details line a Browse card shows.
        val productionDetails=intent.getBooleanExtra("production_details",false)
        val uiRows=intent.getIntExtra("rows",TvUiScaleReferenceRows).coerceIn(TvHomeRowChoices)
        val emptyLibrary=intent.getBooleanExtra("empty_library",false)
        val hydrationDelay=intent.getIntExtra("hydration_delay_ms",2500)
        val entryDataDelay=intent.getIntExtra("entry_data_delay_ms",0)
        val automaticToolbar=intent.getBooleanExtra("automatic_toolbar_focus",false)
        require(hydrationDelay in 0..15000 && entryDataDelay in 0..15000)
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
                row.getValue("year").jsonPrimitive.content.let { year ->
                    val runtime=row.getValue("runtime_minutes").jsonPrimitive.content
                    when {
                        !productionDetails -> "$year · ${runtime}m"
                        index % 3 == 2 -> "$year • ${8 + index * 3} episode(s)"
                        else -> "$year • $runtime min"
                    }
                },
                "Authored cinema preview",MediaRouteArgs(BrowseMediaType.Movie,id,"preview-library",BrowseSourceSurface.LibraryGrid),
                image(row,"poster"),null,row.getValue("year").jsonPrimitive.content,
                backdropKey=image(row,"backdrop"))
        }
        val count=intent.getIntExtra("member_count",sourceCards.size).coerceIn(1,10000)
        val cards=List(count) { index -> sourceCards[index % sourceCards.size].let { card ->
            if(index < sourceCards.size) card else card.copy(stableKey="${card.stableKey}:authored-occurrence-$index")
        } }
        val members=cards.mapIndexed { i,card -> CollectionMember("preview-occurrence-$i",CollectionMediaId("movie",card.route.mediaId),card.title,card.subtitle,i) }
        val restoreIndex=intent.getIntExtra("restore_index",-1)
        require(restoreIndex == -1 || restoreIndex in members.indices)
        val restoreAction=intent.getStringExtra("restore_action") ?: if(scene=="wide") "play" else "details"
        require(restoreAction in setOf("play","details") && (restoreAction!="play" || scene=="wide" || scene=="browse" && initialBrowseMode==BrowseViewMode.Wide))
        val membersByKey=members.associateBy { it.itemKey }
        val authoredBrowseIndex=TvBrowseGridIndex(cards)
        val occurrenceKeys=members.map { it.itemKey }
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
        var renderedContent="pending"
        var actualFocusGroup="none"
        var dataPhase="pending"
        var retryRequests=0
        var retryCallbackSource="none"
        var retryStartedNs=0L
        var hydratedNs=0L
        var hydratedRetryGeneration=0
        var appliedRetryGeneration=0
        var navigationEvents=0
        var lastNavigationKey="none"
        var appliedCardCount=0
        var frameToken:Any?=null
        var lastEntryOwner:Any?=null
        var entryOwnerSequence=0
        val controlLayouts=mutableMapOf<String,TvCompactControlLayout>()
        val projectedOccurrences=mutableSetOf<String>()
        fun journal(focus:TvFocusRestorer,grid:LazyGridState) {
            val owner=focus.currentFocusEntry
            if(owner !== lastEntryOwner) { if(owner != null) entryOwnerSequence++;lastEntryOwner=owner }
            val focused=focus.state.lastTarget(focus.screen)
            val member=membersByKey[focused?.item?.removeSuffix(":play")]
            val browseCard=authoredBrowseIndex.items.getOrNull(authoredBrowseIndex.indexForAction(focused?.item) ?: -1)?.first
            val record=buildJsonObject {
                put("boundary","Isolated authored fixture; real TV leaves, focus, image rendering and callbacks. No authenticated production route/controller/playback acceptance.")
                put("invocation_id",journalWriter.invocationId)
                put("writer_id",journalWriter.writerId);put("app_pid",android.os.Process.myPid())
                put("scene",scene);put("action",action);put("viewport",viewport)
                put("qa_focus_contract",2)
                put("content_kind",renderedContent);put("actual_focus_group",actualFocusGroup)
                put("focus_fields_are_history",true)
                put("entry_active",owner!=null);put("entry_pending",focus.gridRestorationPending)
                put("entry_owner_sequence",if(owner==null) 0 else entryOwnerSequence)
                put("recovery_pending",focus.pendingGridRecovery!=null)
                put("seed_index",restoreIndex);put("seed_phase","before-entry")
                put("seed_action",restoreAction)
                put("late_jump_supported",false)
                put("data_phase",dataPhase);put("applied_card_count",appliedCardCount)
                put("retry_requests",retryRequests);put("retry_started_ns",retryStartedNs);put("hydrated_ns",hydratedNs)
                put("retry_callback_source",retryCallbackSource)
                put("hydrated_retry_generation",hydratedRetryGeneration);put("applied_retry_generation",appliedRetryGeneration)
                put("navigation_events",navigationEvents);put("last_navigation_key",lastNavigationKey)
                put("focused_media_id",member?.mediaId?.id ?: browseCard?.route?.mediaId)
                put("root_chrome","production TvNavigationShell; authored destination callbacks")
                put("collection_adapter","shared retention/anchor policies and production entry/cancellation; no normal root visit/authority acceptance")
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
            // The app at the rows choice (`--ei rows N`), as TvHomeScreen draws it.
            CompositionLocalProvider(LocalDensity provides density) { TvUiScaled(uiRows) {
                var qaSelection by remember { mutableStateOf(LibraryBrowseSelection()) }
                var qaEditorVisit by remember { mutableStateOf<String?>(null) }
                var qaRestoreOpener by remember { mutableStateOf(false) }
                val browseQuery=TvBrowseQuery("Movies","preview-library",qaSelection.applied.identityKey,"query-v1")
                val browseLayouts=remember {
                    TvBrowseLayoutRetention().also { retained ->
                        if(scene=="browse" && restoreIndex>=0) retained.layout(browseQuery,initialBrowseMode,authoredBrowseIndex).focus.record(
                            TvGridFocusPolicy.SURFACE_CARDS,authoredBrowseIndex.items[restoreIndex].second.renderKey +
                                if(restoreAction=="play") ":play" else "")
                    }
                }
                val browseMode=browseLayouts.mode(initialBrowseMode)
                val browseLayout=browseLayouts.layout(browseQuery,browseMode,authoredBrowseIndex)
                val browseFocus=browseLayout.focus
                val browseGrid=browseLayout.grid
                val collectionLayouts=remember {
                    val initial=if(scene=="posters") CollectionViewMode.Posters else CollectionViewMode.Wide
                    val item=if(scene!="browse" && restoreIndex>=0) members[restoreIndex].itemKey + (if(restoreAction=="play") ":play" else "") else null
                    TvCompactQaCollectionLayouts(CollectionAuthority(scope.canonicalServerUrl,"authored-preview","fixture-mode-owner"),
                        invocationId,initial,item)
                }
                val wide=collectionLayouts.mode==CollectionViewMode.Wide
                val focus=if(scene=="browse") browseFocus else collectionLayouts.current.focus
                val grid=if(scene=="browse") browseGrid else collectionLayouts.current.grid
                var detail by remember { mutableStateOf<CollectionMember?>(null) }
                var appliedCommandSequence by remember { mutableLongStateOf(0L) }
                val toolbarEntry=remember { FocusRequester() }
                val memberEntry=remember { FocusRequester() }
                val headerEntry=remember { FocusRequester() }
                val returnEntry=remember { FocusRequester() }
                val fixtureJobs=rememberCoroutineScope()
                var shownBrowseCards by remember { mutableStateOf(if(emptyLibrary) emptyList() else cards) }
                var browsePhase by remember { mutableStateOf(if(emptyLibrary) "empty" else "initial-ready") }
                var membersReady by remember { mutableStateOf(entryDataDelay==0) }
                var rootHasFocus by remember { mutableStateOf(false) }
                var bodyHasFocus by remember { mutableStateOf(false) }
                var returnHasFocus by remember { mutableStateOf(false) }
                var observedNavigation by remember { mutableIntStateOf(0) }
                val windowInfo=LocalWindowInfo.current
                fun hydrate(source:String) {
                    if(browsePhase=="pending") return
                    retryRequests++;retryStartedNs=SystemClock.elapsedRealtimeNanos()
                    retryCallbackSource=source
                    action="Authored $source callback $retryRequests"
                    browsePhase="pending"
                    fixtureJobs.launch {
                        delay(hydrationDelay.toLong())
                        shownBrowseCards=cards
                        hydratedNs=SystemClock.elapsedRealtimeNanos()
                        hydratedRetryGeneration=retryRequests
                        browsePhase="hydrated"
                    }
                }
                LaunchedEffect(Unit) {
                    if(entryDataDelay>0) {
                        delay(entryDataDelay.toLong())
                        membersReady=true
                        hydratedNs=SystemClock.elapsedRealtimeNanos()
                    }
                }
                LaunchedEffect(command) {
                    command?.let { c ->
                        when(c.name) {
                        "mode" -> { collectionLayouts.select(if(c.mode=="posters") CollectionViewMode.Posters else CollectionViewMode.Wide,occurrenceKeys);action="Authored mode ${c.mode}" }
                        "recompose" -> { action="Authored recomposition ${c.sequence}" }
                        "toolbar" -> { if(!runCatching { toolbarEntry.requestFocus();true }.getOrDefault(false)) return@LaunchedEffect }
                        }
                        // Explicitly invalidate this composition even for a no-op data recomposition.
                        appliedCommandSequence=c.sequence
                    }
                }
                val frameCommandSequence=appliedCommandSequence
                val frameMode=if(scene=="browse") browseMode.name.lowercase() else if(wide) "wide" else "posters"
                val frameContent=if(detail!=null) "action-panel" else if(scene=="browse") "browse" else "collection"
                val frameCardCount=if(scene=="browse") shownBrowseCards.size else if(membersReady) members.size else 0
                val framePhase=browsePhase
                val frameHydratedGeneration=hydratedRetryGeneration
                val token=remember(focus,grid,frameContent) { Any() }
                fun publish() {
                    if(frameToken!==token) return
                    actualFocusGroup=when {
                        !windowInfo.isWindowFocused -> "outside-main-window"
                        detail!=null && returnHasFocus -> "action-panel"
                        bodyHasFocus && detail==null -> "content"
                        rootHasFocus && detail==null -> "header"
                        else -> "none"
                    }
                    dataPhase=if(scene=="browse") browsePhase else if(membersReady) "members-ready" else "waiting-entry-data"
                    journal(focus,grid)
                }
                SideEffect {
                    if(frameToken!==token) { controlLayouts.clear();liveRequesters=0;indexIdentity=0 }
                    frameToken=token
                    renderedCommandSequence=frameCommandSequence;renderedMode=frameMode;renderedCount++
                    renderedContent=frameContent
                    appliedCardCount=frameCardCount
                    if(scene=="browse" && framePhase=="hydrated" && frameCardCount>0) appliedRetryGeneration=frameHydratedGeneration
                    authoredActionPanel=detail!=null
                    publish()
                }
                // Read-only observation sees actual history/input/data changes even before nodes attach.
                LaunchedEffect(focus,grid,token) {
                    snapshotFlow { listOf(focus.state,grid.firstVisibleItemIndex,grid.firstVisibleItemScrollOffset,
                        grid.layoutInfo.visibleItemsInfo.size,focus.gridRestorationPending,focus.pendingGridRecovery,
                        detail,browsePhase,membersReady,rootHasFocus,bodyHasFocus,returnHasFocus,observedNavigation,windowInfo.isWindowFocused) }
                        .collect { publish() }
                }
                CompositionLocalProvider(LocalTvCompactControlBoundsObserver provides { tag,layout ->
                    if(frameToken===token) {
                        if(layout==null) controlLayouts.remove(tag) else controlLayouts[tag]=layout
                        publish()
                    }
                }, LocalTvGridFocusObserver provides { observation ->
                    if(frameToken===token) { liveRequesters=observation.liveRequesters;indexIdentity=observation.indexIdentity;publish() }
                }) {
                SelectedBackgroundHost(enabled=true, modifier=Modifier.semantics { testTagsAsResourceId = true }.onSizeChanged {
                    viewportWidth=it.width;viewportHeight=it.height;viewportDensity=density.density;viewportFontScale=density.fontScale
                    viewport="${it.width}x${it.height}px; density=${density.density}; dp=${it.width/density.density}x${it.height/density.density}; fontScale=${density.fontScale}; localFontScaleOverride=$large"
                    publish()
                }) {
                    if(detail!=null) {
                        BackHandler { detail=null }
                        LaunchedEffect(Unit) { withFrameNanos { };returnEntry.requestFocus() }
                        // Reviewer-only intent panel, deliberately distinct from a real detail/player route.
                        Column(Modifier.fillMaxSize().padding(36.dp),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                            TvCompactText("Isolated action observation",TvCompactTextRole.Section)
                            TvCompactText(detail!!.title,TvCompactTextRole.Heading)
                            TvCompactText("$action. No production detail resolution or playback was performed.")
                            TvCompactButton("Return",{detail=null},Modifier.onFocusChanged { returnHasFocus=it.isFocused },
                                focusRequester=returnEntry,testTag="tv-qa-action-return")
                        }
                    } else {
                    Box(Modifier.fillMaxSize().onFocusChanged { rootHasFocus=it.hasFocus }.focusGroup()
                        .cancelTvFocusEntryOnNavigation(focus).onPreviewKeyEvent { event ->
                            if(event.type==KeyEventType.KeyDown && event.key in setOf(Key.DirectionUp,Key.DirectionDown,Key.DirectionLeft,Key.DirectionRight,Key.DirectionCenter,Key.Enter,Key.NumPadEnter,Key.Back,Key.Escape)) {
                                observedNavigation++;navigationEvents++;lastNavigationKey=event.key.toString()
                            }
                            false
                        }) {
                    TvNavigationShell(if(scene=="browse") "browse" else "collections",if(scene=="browse") "Authored cinema preview" else "Strange company",
                        enabled=true,modalVisible=qaEditorVisit!=null,headerFocus=headerEntry,
                        onDestination={ action="Authored navigation $it" },onDiagnostics={ action="Authored diagnostics" }) { rootPadding ->
                    Box(Modifier.fillMaxSize().onFocusChanged { bodyHasFocus=it.hasFocus }.focusGroup()) {
                    if(scene=="browse") {
                        val library=LibraryInfo("preview-library","Authored cinema preview",LibraryKind.Movies)
                        // Authored presentation only: no transport, authoritative query admission or playback is simulated.
                        val fixtureBinding = LibraryIndexBinding(com.ferrex.android.navigation.RouteRestoreBinding(
                            com.ferrex.android.navigation.RouteRestoreIdentity(scope.canonicalServerUrl, "authored-preview", "authored-preview", "authored-server"),
                            "authored-session", "authored-no-authority", 1, setOf(library.id)), 1, 1)
                        val fixtureCapabilities = LibraryIndexCapabilities(1, true, true, BrowseSortField.entries.map { it.wire }, BrowseFilterField.entries.map { it.capability }, 100000)
                        val fixture = ResolvedLibraryQueryIndex(fixtureBinding, library, qaSelection.applied, fixtureCapabilities,
                            LibraryIndexStamp("authored-preview", "authored-server", 1, 1, 1, 1), shownBrowseCards.map {
                                LibraryCatalogEntry(CollectionMediaId("movie", it.route.mediaId), library.id)
                            }, LibraryPartitionCount(shownBrowseCards.size, shownBrowseCards.size), 1)
                        val parsed = qaSelection.inputs?.parse(qaSelection.draft)
                        val fixtureState = LibraryBrowseControlsState(library, qaSelection, fixtureCapabilities,
                            draftError = parsed?.errors?.values?.firstOrNull(), inputErrors = parsed?.errors.orEmpty(), order = fixture)
                        fun closeQueryFixture() { qaEditorVisit = null; qaRestoreOpener = true }
                        val fixtureCallbacks = LibraryBrowseControlsCallbacks(
                            onDraftChange = { value ->
                                val inputs = qaSelection.inputs?.mergeTypedChanges(qaSelection.draft, value)
                                qaSelection = qaSelection.copy(draft = inputs?.parse(value)?.query ?: value, inputs = inputs)
                            },
                            onInput = { intent ->
                                val old = qaSelection.inputs ?: LibraryBrowseDraftInputs.from(qaSelection.draft)
                                val inputs = when (intent) {
                                    is BrowseDraftInputIntent.Text -> old.edit(intent.field, intent.value)
                                    is BrowseDraftInputIntent.Watch -> old.copy(watch = intent.choice)
                                }
                                qaSelection = qaSelection.copy(draft = inputs.parse(qaSelection.draft).query ?: qaSelection.draft, inputs = inputs)
                            },
                            onApply = { if (fixtureState.canApply) { qaSelection = qaSelection.copy(applied = qaSelection.draft); action = "Authored Apply callback; no server query"; closeQueryFixture() } },
                            onCancel = { qaSelection = LibraryBrowseSelection(qaSelection.applied, qaSelection.applied); action = "Authored Cancel callback"; closeQueryFixture() },
                            onClearFilters = { qaSelection = qaSelection.copy(draft = qaSelection.draft.copy(genres = emptyList(), yearRange = null, ratingRange = null, resolutionRange = null, watchStatus = null, search = null), inputs = null) },
                        )
                        val queryPresentation = TvBrowseQueryPresentation(fixtureState, fixture, qaEditorVisit != null, qaEditorVisit.orEmpty(), fixtureCallbacks,
                            onOpen = { qaEditorVisit = UUID.randomUUID().toString() }, restoreOpener = qaRestoreOpener, onOpenerRestored = { qaRestoreOpener = false })
                        TvLibraryGridScreen(HomeLibraryTab.Movies,library,null,listOf(library),emptyList(),library.id,null,setOf(library.id),emptySet(),
                            {},{},{},queryPresentation,IndexedMovieCards(shownBrowseCards,0,0),emptyList(),
                            shownBrowseCards.size,0,LibraryFreshness.Empty,"Retry",resolutions,loader,scope,focus,grid,
                            onSelect={card->action="Details ${card.route.mediaId}";detail=members[cards.indexOfFirst { it.stableKey==card.stableKey }]},
                            viewMode=browseMode,onViewModeChanged={browseLayouts.select(browseQuery,browseMode,it,authoredBrowseIndex)},
                            presentation={summaries[byId[it.route.mediaId]?.stableKey]},
                            onPlay={card->action="Authored Play ${card.route.mediaId}";detail=members[cards.indexOfFirst { it.stableKey==card.stableKey }]},
                            playable={true},playLabel={"Play"},
                            onSyncSelected={hydrate("Retry selected library")},onRetryAll={hydrate("Retry all libraries")},onClearSelected={},onClearAll={},onChangeServer={},onResetConnection={},onOpenDiagnostics={},
                            contentPadding=rootPadding)
                    } else {
                        Column(Modifier.fillMaxSize().padding(rootPadding).cancelTvFocusEntryOnNavigation(focus),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                            // This owner exists only while the displayed collection branch exists.
                            RememberTvFocusEntry(focus)
                            val entryOwner=focus.currentFocusEntry
                            LaunchedEffect(focus,entryOwner,automaticToolbar) {
                                if(automaticToolbar) { withFrameNanos { };toolbarEntry.requestFocus() }
                            }
                            val last=focus.restorationState.lastTarget(focus.screen)
                            TvButtonRow(listOf(
                                TvButtonAction("wide","Wide",TvActionRole.Cache,selected=wide){collectionLayouts.select(CollectionViewMode.Wide,occurrenceKeys)},
                                TvButtonAction("posters","Posters",TvActionRole.Cache,selected=!wide){collectionLayouts.select(CollectionViewMode.Posters,occurrenceKeys)}),
                                focusRestorer=focus,surfaceKey="collection-view",compact=true,
                                autoFocus=last?.surface=="collection-view",entryFocusRequester=toolbarEntry,
                                onMoveDown={runCatching {memberEntry.requestFocus();true}.getOrDefault(false)},
                                onMoveUp={runCatching {headerEntry.requestFocus();true}.getOrDefault(false)})
                            TvCollectionMemberGrid(if(membersReady) members else emptyList(),cardForMember={ member ->
                                projectionCalls++;projectedOccurrences.add(member.itemKey)
                                if(cold) null else byId[member.mediaId.id]
                            },wide=wide,directoryPreview=false,
                                images=resolutions,imageLoader=loader,scope=scope,restorer=focus,grid=grid,
                                autoFocus=last?.surface!="collection-view",
                                onMember={action="Details ${it.itemKey}";detail=it},onPlay={action="Play ${it.itemKey}";detail=it},
                                presentation={summaries[it.stableKey]},playable={true},playLabel={"Play"},modifier=Modifier.weight(1f),
                                entryFocusRequester=memberEntry,onMoveUp={runCatching {toolbarEntry.requestFocus();true}.getOrDefault(false)})
                        }
                    }
                    }
                    }
                    }
                    }
                }
            }
                }}
        } } }
    }
    companion object {
        private var store: TvQaJournalStore? = null
        @Synchronized private fun journalStore(directory: File): TvQaJournalStore =
            store ?: TvQaJournalStore(directory).also { store = it }
    }
}
