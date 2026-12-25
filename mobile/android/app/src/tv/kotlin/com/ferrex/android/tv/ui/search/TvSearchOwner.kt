package com.ferrex.android.tv.ui.search

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import coil.ImageLoader
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.ui.home.rememberPhoneSearchPresentation
import com.ferrex.android.ui.search.PhoneSearchPresentation

/** TV retains the shared read owner, not a second search algorithm or executable route. */
internal class TvSearchViewModel : ViewModel() {
    private var repository: MediaSearchRepository? = null
    private var binding: RouteRestoreBinding? = null
    private var building = false
    private var controller: PhoneSearchController? = null
    var tab: PhoneSearchResultTab = PhoneSearchResultTab.Movies
        private set
    fun selectTab(value: PhoneSearchResultTab) { tab = value }
    private val lists = linkedMapOf<String, LazyListState>()
    val listFor: (String) -> LazyListState = { key ->
        lists.getOrPut(key) { LazyListState() }.also {
            if (lists.size > 24) lists.remove(lists.keys.first())
        }
    }

    fun attach(repository: MediaSearchRepository?, binding: RouteRestoreBinding?, buildCollections: Boolean = false): PhoneSearchController? {
        if (this.repository !== repository || building != buildCollections) {
            building = buildCollections
            controller?.close()
            lists.clear()
            this.repository = repository
            controller = repository?.let { repo -> PhoneSearchController(viewModelScope, repo, buildCollections = buildCollections) {
                this.binding == it.route && ContentAccessAuthority.isCurrent(it.scope)
            } }
        }
        if (this.binding != binding) {
            controller?.invalidate()
            lists.clear()
            tab = PhoneSearchResultTab.Movies
        }
        this.binding = binding
        return controller
    }
    override fun onCleared() { controller?.close() }
}

private class TvSearchVisit { var attached = true }

@Composable
internal fun rememberTvSearchPresentation(
    session: SignedInSession,
    scope: ServerCacheScope,
    repository: MediaSearchRepository?,
    imageRepository: ImageRepository?,
    imageLoader: ImageLoader?,
    query: String,
    onQuery: (String) -> Unit,
    visible: Boolean,
    viewCurrent: () -> Boolean,
    onOpen: (SearchDetailTarget) -> Unit,
): PhoneSearchPresentation {
    val authority by ContentAccessAuthority.state.collectAsState()
    val binding = RouteRestoreBinding.current(session, authority)
    val owner: TvSearchViewModel = viewModel()
    val controller = owner.attach(repository, binding)
    val visit = remember { TvSearchVisit() }
    DisposableEffect(visit) { onDispose { visit.attached = false } }
    var tabName by rememberSaveable(binding) {
        mutableStateOf(owner.tab.name)
    }
    return rememberPhoneSearchPresentation(
        shell = null, repository = repository, scope = scope, binding = binding,
        query = query, resultTab = PhoneSearchResultTab.valueOf(tabName), visible = visible,
        online = session.online,
        imageRepository = imageRepository, imageLoader = imageLoader,
        viewCurrent = { visit.attached && viewCurrent() }, onQuery = onQuery, onTab = { owner.selectTab(it); tabName = it.name },
        onOpenResult = onOpen, retainedController = controller, retainedList = owner.listFor,
    )
}
