package com.ferrex.android.core.admin

import com.ferrex.android.core.api.FerrexApiClient
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

// What the server tells about itself (crates/ferrex-console). A newer server may say more, so a
// choice stays the word it came as until somebody has to read it, and what is not said takes a
// default. Only the lists have to be there: without one, nobody knows that it is empty.

internal val ServerJson = Json(FerrexApiClient.DefaultJson) { coerceInputValues = true }

@Serializable
internal data class ServerHealth(
    val version: String = "",
    val started_at: String = "",
    /** Where browsers reach the server from other devices, if somebody has set it. */
    val address: String? = null,
    val needs: List<ServerNeed>,
)

/** Something that does not go away by itself. */
@Serializable
internal data class ServerNeed(
    val key: String = "",
    val weight: String = "",
    val since: String = "",
    val title: String = "",
    val detail: String = "",
    val remedy: JsonObject? = null,
) {
    /** A notice is good to know. Everything else needs somebody, also what only a newer app can weigh. */
    val calls: Boolean get() = weight != "notice"
}

/** What a phone can offer to do about a need. */
internal sealed interface ServerRemedy {
    data object LookAgain : ServerRemedy

    /** It is done on this page of the console, in the browser. One of [rights] opens it there. */
    data class Console(val page: String, val word: String, val rights: List<String>) : ServerRemedy

    companion object {
        /** Nothing, for a remedy that this app does not know. */
        fun of(remedy: JsonObject): ServerRemedy? = when (remedy.text("do")) {
            "look_again" -> LookAgain
            "open_setting" -> Console("settings", "Open setting", listOf("server:read_settings"))
            "open_library" -> if (remedy.text("id").isEmpty()) Console("libraries", "Add a library", listOf("libraries:create"))
                else Console("libraries", "Open library", AdminRights.LIBRARIES)
            "open_playback" -> Console("playback", "Open playback", listOf("server:read_settings"))
            "open_jobs" -> Console("jobs", "Open jobs", AdminRights.WORK)
            "open_backups" -> Console("backups", "Open backups", AdminRights.WORK)
            "open_review" -> Console("review", "Look at them", listOf("libraries:scan", "libraries:update"))
            "open_connections" -> Console("connections", "Open connections", emptyList())
            else -> null
        }
    }
}

/**
 * Where the browser finds a page of the console. Nothing for a direct connection, which only this
 * app can use, and for whatever else is no web address.
 */
internal fun consoleAddress(serverUrl: String, page: String? = null): String? =
    "${serverUrl.trimEnd('/')}/".toHttpUrlOrNull()?.newBuilder()?.fragment(page)?.build()?.toString()

@Serializable
internal data class ServerPlayback(val watching: List<ServerViewer>)

/** Somebody who watches something. */
@Serializable
internal data class ServerViewer(
    /** Goes back as it came to stop them. Servers that cannot stop anybody leave it out. */
    val key: JsonObject? = null,
    /** The image behind the title. */
    val backdrop: String? = null,
    val user: String = "",
    val device: String? = null,
    val title: String = "",
    /** In seconds, as their app last reported it. */
    val position: Double? = null,
    val duration: Double? = null,
    /** `Original`, `1080p HDR`, `Sound converted`. */
    val plays: String = "",
    val converted: Boolean = false,
    /** `TrueHD cannot be played there`. */
    val why: String? = null,
)

@Serializable
internal data class ServerLibraries(val all: List<ServerLibrary>)

@Serializable
internal data class ServerLibrary(
    val id: String = "",
    val name: String = "",
    val folders: List<ServerFolder> = emptyList(),
    /** The scan that is going on. */
    val scan: ServerScan? = null,
)

@Serializable
internal data class ServerFolder(val path: String = "")

@Serializable
internal data class ServerScan(
    /** `waiting`, `running` or `paused`. */
    val state: String = "",
    /** Folders it has looked into, of those it knows so far. */
    val done: Long = 0,
    val total: Long = 0,
    /** The folder it is in. */
    val now: String? = null,
)

/** What somebody wants of a scan, with the word on its button. */
internal enum class ScanOrder(val wire: String, val word: String) {
    Pause("pause", "Pause"),
    Resume("resume", "Go on"),
    Stop("stop", "Stop"),
}

@Serializable
internal data class ServerJobs(
    val work: List<ServerWork>,
    val failed: List<ServerFailure>,
    val regular: List<ServerTask>,
)

/** How much there is of one kind of work. */
@Serializable
internal data class ServerWork(
    val kind: String = "",
    val title: String = "",
    val running: Long = 0,
    val waiting: Long = 0,
)

/** Work that failed for the same reason. */
@Serializable
internal data class ServerFailure(
    /** Goes back as it came to have it tried again. */
    val which: JsonObject = JsonObject(emptyMap()),
    val title: String = "",
    val library: String = "",
    val count: Long = 0,
    val at: String = "",
    /** The reason in words, which an older server leaves to this app. */
    val why: String = "",
)

/** Something that happens again and again, such as the backup. */
@Serializable
internal data class ServerTask(val task: String = "", val title: String = "", val running: Boolean = false)
