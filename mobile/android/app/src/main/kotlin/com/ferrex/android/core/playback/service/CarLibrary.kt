@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.connectivity.CatalogRequestHandle
import com.ferrex.connectivity.CatalogTarget
import com.ferrex.connectivity.CatalogTitle
import java.util.UUID

/** The browser sees random handles. No title in a second login, lease,
 * source path or URL can be selected by submitting an arbitrary media ID. */
internal class CarHandles<T>(private val limit: Int = 256) {
    private val visible = LinkedHashMap<String, T>()
    fun offer(value: T): String {
        if (visible.size == limit) visible.remove(visible.keys.first())
        return UUID.randomUUID().toString().also { visible[it] = value }
    }
    fun read(key: String): T? = visible[key]
    fun clear() = visible.clear()
}

internal fun carWindow(page: Int, size: Int, count: Int): IntRange {
    if (page < 0 || size < 1 || count < 1) return IntRange.EMPTY
    val start = page.toLong() * size
    if (start >= count) return IntRange.EMPTY
    return start.toInt() until minOf(start + size, count.toLong()).toInt()
}

/** Main-dispatcher only. Each owner has one grant, one library and one
 * session. Paginated results remain bounded even with legacy controllers. */
internal class CarLibrary(private val owner: MusicSession) {
    private data class Node(
        val view: String, val container: CatalogTarget? = null, val next: CatalogRequestHandle? = null,
        val song: CatalogTitle? = null,
    )
    private val handles = CarHandles<Node>()
    private var lastPage: Pair<String, List<MediaItem>>? = null
    val rootId = UUID.randomUUID().toString()

    private fun item(id: String, title: String, playable: Boolean = false): MediaItem =
        MediaItem.Builder().setMediaId(id).setMediaMetadata(
            MediaMetadata.Builder().setTitle(title).setIsBrowsable(!playable).setIsPlayable(playable)
                .setMediaType(if (playable) MediaMetadata.MEDIA_TYPE_MUSIC else MediaMetadata.MEDIA_TYPE_FOLDER_MIXED)
                .build()
        ).build()

    fun root() = item(rootId, "Music")
    fun close() { handles.clear(); lastPage = null }
    private fun active() = owner.carLibrary() === this

    suspend fun children(id: String, page: Int, size: Int): List<MediaItem> {
        require(active())
        val nodes = if (id == rootId) {
            listOf("albums", "artists", "songs", "genres").map { view ->
                item(handles.offer(Node(view)), view.replaceFirstChar(Char::uppercase))
            }
        } else if (page > 0 && lastPage?.first == id) {
            requireNotNull(lastPage).second
        } else {
            val node = requireNotNull(handles.read(id))
            require(node.song == null)
            val (titles, next) = owner.browser.carPage(node.view, node.container, node.next)
            require(active())
            buildList {
                for (title in titles) {
                    if (!title.available) continue
                    val child = when (title.kind) {
                        "music.recording" -> if (node.view == "album" || node.view == "songs")
                            Node("play", song = title) else continue
                        "music.release" -> Node("album", title.target)
                        "music.artist", "music.genre" -> Node("songs", title.target)
                        else -> continue
                    }
                    add(item(handles.offer(child), title.title, child.song != null))
                }
                if (next != null) add(item(handles.offer(node.copy(next = next)), "More"))
            }.also { lastPage = id to it }
        }
        return carWindow(page, size, nodes.size).map { nodes[it] }
    }

    suspend fun resolve(id: String): MediaItem? {
        if (!active()) return null
        val song = handles.read(id)?.song ?: return null
        val current = owner.browser.carSong(song) ?: return null
        return item(id, current.title, true).takeIf { active() && handles.read(id)?.song == song }
    }

    fun play(id: String) {
        val song = handles.read(id)?.song ?: return
        if (!active() || !owner.insert(owner.browser.state.value.visit, listOf(song), true)) return
        owner.finish(CatalogCommand.Step())
    }
}
