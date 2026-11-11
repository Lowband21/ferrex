package com.ferrex.android.qa

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import com.ferrex.android.core.collections.*
import com.ferrex.android.tv.ui.TvHomeScreen
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import java.io.File

/** Isolated TV-only host. All navigation, actions and focus are production components. */
class TvCollectionSaveQaActivity : ComponentActivity() {
    private val jobs=CoroutineScope(SupervisorJob()+Dispatchers.Main.immediate)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val fixture=CollectionSaveQaFixture(this,intent.getBooleanExtra("loss_first_save",false))
        val controller=CollectionSaveController(fixture.memberships,jobs)
        controller.scope(fixture.authority); controller.bind(fixture.session.authority)
        var navigation="initializing"
        fun journal(state:CollectionSaveState) {
            val data=buildJsonObject {
                put("boundary","Isolated in-memory membership transport; production TVHome/detail/focus/grid/Save adapter and shared authority. No live writes.")
                put("navigation",navigation)
                put("add_attempts",fixture.memberships.adds.size);put("remove_attempts",fixture.memberships.removes.size)
                put("revision",fixture.memberships.revision)
                put("members",JsonArray(fixture.memberships.members.map{JsonPrimitive(it.mediaId.itemKey)}))
                put("operations",JsonArray(state.save.recent.asReversed().map{op->buildJsonObject {
                    put("id",op.op.toString());put("title",op.title);put("phase",op.phase.name.lowercase());put("status",op.status.short)
                    put("can_undo",state.layer?.takeIf{it.id==op.op}?.actions?.any{it.kind==com.ferrex.presentation.core.SaveActionKind.UNDO}==true)
                    put("destination",op.destination?.let(::JsonPrimitive) ?: JsonNull)
                }}))
                put("inspection",state.inspection?.navigationId?.let(::JsonPrimitive) ?: JsonNull)
                put("visible_operation",state.layer?.takeIf{it.operation}?.id?.toString()?.let(::JsonPrimitive) ?: JsonNull)
                put("chooser",state.layer?.takeIf{!it.operation}?.id?.toString()?.let(::JsonPrimitive) ?: JsonNull)
            }
            File(filesDir,"tv-collection-save-001-journal.json").writeText(data.toString())
        }
        jobs.launch {
            fixture.repository.refreshLibraries(fixture.cacheScope)
            fixture.repository.syncMovieLibrary(fixture.cacheScope,fixture.movieLibrary,fixture.libraries)
            fixture.repository.syncSeriesLibrary(fixture.cacheScope,fixture.seriesLibrary,fixture.libraries)
        }
        jobs.launch { controller.state.collect(::journal) }
        setContent { FerrexTheme(tv=true) {
            TvHomeScreen(state=fixture.session,libraryRepository=fixture.repository,libraryIndexTransport=fixture.indices,
                imageRepository=fixture.images,imagePipeline=fixture.imagePipeline,collectionSaveController=controller,
                onSignOut={},onChangeServer={},onResetConnection={},onRetryConnection={},
                onCollectionNavigationObserved={navigation=it;journal(controller.state.value)})
        } }
    }
    override fun onDestroy() { jobs.cancel();super.onDestroy() }
}
