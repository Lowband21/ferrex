package com.ferrex.android.qa

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.*
import com.ferrex.android.ui.home.PhoneHomeScreen
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.ResponseBody.Companion.toResponseBody
import java.io.File
import java.util.UUID

/** Separate debug process: no real auth dependencies, no network-capable metadata/image transports. */
class CollectionSaveQaActivity : ComponentActivity() {
    private val fixtureScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val fixture = CollectionSaveQaFixture(this, intent.getBooleanExtra("loss_first_save", false), intent.getStringExtra("collection_title") ?: "Strange company")
        val controller = CollectionSaveController(fixture.memberships, fixtureScope)
        controller.bind(fixture.authority)
        fixtureScope.launch {
            fixture.repository.refreshLibraries(fixture.cacheScope)
            fixture.repository.syncSeriesLibrary(fixture.cacheScope, fixture.seriesLibrary, fixture.libraries)
        }
        fixtureScope.launch { controller.state.collect { fixture.writeJournal(it) } }
        setContent {
            FerrexTheme {
                PhoneHomeScreen(
                    state = fixture.session, libraryRepository = fixture.repository, libraryIndexTransport = fixture.indices,
                    imageRepository = fixture.images, imagePipeline = fixture.imagePipeline,
                    collectionSaveController = controller,
                    onSignOut = {}, onChangeServer = {}, onResetConnection = {}, onRetryConnection = {},
                    onCollectionNavigationObserved = { fixture.navigation = it; fixture.writeJournal(controller.state.value) },
                )
            }
        }
    }
    override fun onDestroy() { fixtureScope.cancel(); super.onDestroy() }
}

internal class CollectionSaveQaFixture(private val activity: ComponentActivity, loseFirstSave: Boolean, title: String = "Strange company") {
    val session = SessionState.Authenticated("https://collection-save-preview.invalid", CurrentUser("636f6c6c-7361-7000-8000-000000000999", "isolated-preview"), false, sessionKey = "collection-save-debug-001", loginGeneration = "collection-save-debug-001")
    val movieLibrary = LibraryInfo("636f6c6c-6c69-7000-8000-000000000001", "Movies", LibraryKind.Movies)
    val seriesLibrary = LibraryInfo("636f6c6c-6c69-7000-8000-000000000002", "Series", LibraryKind.Series)
    val libraries = listOf(movieLibrary, seriesLibrary)
    val cacheScope = collectionSaveQaScope(session.serverUrl, session.user.id, libraries)
    val authority = checkNotNull(CollectionAuthority.fromVerifiedSession(session.serverUrl, session.user.id, session.sessionKey))
    val rows = Json.parseToJsonElement(activity.assets.open("collection-save-001/catalog.json").bufferedReader().readText()).jsonObject.getValue("media").jsonArray.map { it.jsonObject }
    private val libraryFixture = CollectionSaveQaLibrary(rows, libraries)
    val repository = LibraryRepository(libraryFixture, LibraryDiskCache(File(activity.cacheDir, "collection-save-001/metadata")))
    val indices = object : LibraryIndexTransport {
        private val movies = rows.filter { it.getValue("kind").jsonPrimitive.content == "movie" }
        override fun isCurrent(binding: LibraryIndexBinding) = binding == LibraryIndexBinding.current(session, com.ferrex.android.core.contentaccess.ContentAccessAuthority.state.value)
        override suspend fun capabilities(binding: LibraryIndexBinding) = LibraryIndexResult.Success(
            LibraryIndexCapabilities(1, true, true, listOf("title", "release_date"), listOf("media_type"), 100_000))
        override suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest): LibraryIndexResult<LibraryCatalogResponse> {
            if (!isCurrent(binding) || request.library_id != movieLibrary.id) return LibraryIndexResult.Failure("Fixture authority changed")
            if (request.filters.rating_range != null || request.filters.sort !in listOf("title", "release_date")) return LibraryIndexResult.Unsupported("Fixture has no rating or addition history")
            val sorted = movies.sortedWith(if (request.filters.sort == "release_date") compareByDescending { it.getValue("year").jsonPrimitive.int } else compareBy { it.getValue("title").jsonPrimitive.content })
            val query = buildJsonObject {
                put("expression", JsonNull); put("search", JsonNull)
                putJsonObject("filters") {
                    put("media_type", "movie"); putJsonArray("library_ids") { add(movieLibrary.id) }; put("genres", JsonArray(emptyList()))
                    put("year_range", JsonNull); put("rating_range", JsonNull); put("resolution_range", JsonNull); put("watch_status", JsonNull)
                }
                putJsonObject("sort") { put("primary", request.filters.sort); put("order", request.filters.order); put("secondary", JsonNull) }
            }
            return LibraryIndexResult.Success(LibraryCatalogResponse(1, request.request_id,
                LibraryIndexStamp(session.user.id, binding.route.identity.serverId, binding.policy, binding.corpus, 1, 0),
                sorted.map { LibraryCatalogEntry(CollectionSaveQaLibrary.mediaId(it), movieLibrary.id) }, sorted.indices.toList(), emptyList(),
                LibraryPartitionCounts(LibraryPartitionCount(movies.size, sorted.size), LibraryPartitionCount(0, 0)), true, query))
        }
    }
    private val imageCache = ImageDiskCache(File(activity.cacheDir, "collection-save-001/images"))
    private val iidAssets = rows.associate { CollectionSaveQaLibrary.posterId(it) to it.getValue("asset").jsonPrimitive.content }
    val images = ImageRepository(object : ImageManifestTransport {
        override suspend fun fetchManifest(keys: Collection<ImageRequestKey>) = LibrarySyncResult.Success(keys.map {
            ImageManifestRecord(it, if (it.iid in iidAssets) ManifestImageStatus.Ready(it.iid) else ManifestImageStatus.Failed("No fixture artwork"))
        })
    }, imageCache)
    private val imageClient = OkHttpClient.Builder().addInterceptor { chain ->
        val token = chain.request().url.pathSegments.last()
        val asset = iidAssets[token]
        val bytes = asset?.let { activity.assets.open("collection-save-001/$it").use { file -> file.readBytes() } }
        Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).message("Isolated asset")
            .code(if (bytes == null) 404 else 200).body((bytes ?: byteArrayOf()).toResponseBody("image/jpeg".toMediaType())).build()
    }.build()
    val imagePipeline = FerrexImagePipeline(activity, imageClient, imageCache)
    val memberships = CollectionSaveQaMemberships(authority, rows, loseFirstSave, title)
    var navigation: String = "initializing"
    fun writeJournal(state: CollectionSaveState) {
        val data = buildJsonObject {
            put("boundary", "Isolated in-memory membership transport; production PhoneHomeScreen, metadata repository, detail, cards, Save controller and gallery. No live writes.")
            put("navigation", navigation)
            put("add_attempts", memberships.adds.size); put("remove_attempts", memberships.removes.size)
            put("revision", memberships.revision)
            put("members", JsonArray(memberships.members.map { JsonPrimitive(it.mediaId.itemKey) }))
            put("operations", JsonArray(state.save.recent.asReversed().map { op -> buildJsonObject {
                put("id", op.op.toString()); put("title", op.title); put("destination", op.destination?.let(::JsonPrimitive) ?: JsonNull)
                put("phase", collectionSaveQaPhase(op.state)); put("status", op.status.short)
                put("can_undo", state.layer?.takeIf { it.id == op.op }?.actions?.any { it.kind == com.ferrex.presentation.core.SaveActionKind.UNDO } == true)
            } }))
            put("inspection", state.inspection?.collectionId?.let(::JsonPrimitive) ?: JsonNull)
            put("visible_operation", state.layer?.takeIf { it.operation }?.id?.toString()?.let(::JsonPrimitive) ?: JsonNull)
        }
        val file = File(activity.filesDir, "collection-save-001-journal.json")
        file.writeText(data.toString())
    }
}

internal class CollectionSaveQaMemberships(private val authority: CollectionAuthority, rows: List<JsonObject>, private var loseFirstSave: Boolean, title: String = "Strange company") : CollectionTransport {
    private val destination = CollectionSummary(CollectionIdentity("636f6c6c-6465-7000-8000-000000000001"), title, "manual", CollectionOwner("user", authority.userId), CollectionVersion(1))
    val members = mutableListOf<CollectionMember>()
    var revision = 1L
    val adds = mutableListOf<CollectionAddRequest>()
    val removes = mutableListOf<CollectionRemoveRequest>()
    private val titles = rows.associate { CollectionSaveQaLibrary.mediaId(it) to it.getValue("title").jsonPrimitive.content }
    init {
        val seed = rows.first { it.getValue("study_ref").jsonPrimitive.content == "movie-11" }
        val media = CollectionSaveQaLibrary.mediaId(seed)
        members += CollectionMember(media.itemKey, media, titles.getValue(media), position = 0)
    }
    override suspend fun destinations(authority: CollectionAuthority): ApiResult<List<CollectionSummary>> {
        delay(150); return if (authority == this.authority) ApiResult.Success(listOf(destination.copy(version = CollectionVersion(revision)))) else ApiResult.HttpError(401, "Session changed")
    }
    override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> {
        delay(150); return if (authority == this.authority && collectionId == destination.identity.id) ApiResult.Success(CollectionSnapshot(collectionId, members.toList(), revision)) else ApiResult.HttpError(404, "Not found")
    }
    override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> {
        delay(300)
        if (authority != this.authority) return ApiResult.HttpError(401, "Session changed")
        if (collectionId != destination.identity.id) return ApiResult.HttpError(404, "Not found")
        adds += request
        if (request.expectedRevision != revision) return ApiResult.HttpError(409, "Conflict")
        val media = request.items.single().mediaId
        val present = members.any { it.mediaId == media }
        if (!present) { members += CollectionMember(media.itemKey, media, titles.getValue(media), position = members.size); revision++ }
        if (loseFirstSave) { loseFirstSave = false; return ApiResult.NetworkError("Response lost after commit") }
        return ApiResult.Success(CollectionAddResponse(collectionId, listOf(CollectionAddResult(media.itemKey, if (present) "already_present" else "added")), CollectionVersion(revision)))
    }
    override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> {
        delay(300)
        if (authority != this.authority) return ApiResult.HttpError(401, "Session changed")
        if (collectionId != destination.identity.id) return ApiResult.HttpError(404, "Not found")
        removes += request
        if (request.expectedRevision != revision) return ApiResult.HttpError(409, "Conflict")
        val removed = request.itemKeys.filter { key -> members.any { it.itemKey == key } }
        members.removeAll { it.itemKey in removed }
        if (removed.isNotEmpty()) revision++
        return ApiResult.Success(CollectionRemoveResponse(collectionId, removed, request.itemKeys - removed.toSet(), CollectionVersion(revision)))
    }
}

/** The shared controller's layer state as one QA journal word (Settled shows its outcome). */
internal fun collectionSaveQaPhase(state: com.ferrex.presentation.core.LayerState): String = when (state) {
    is com.ferrex.presentation.core.LayerState.Settled -> state.outcome.javaClass.simpleName
    else -> state.javaClass.simpleName
}
