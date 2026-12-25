package com.ferrex.android.ui.admin

import com.ferrex.android.core.admin.AdminPermissions
import com.ferrex.android.core.admin.AdminRights
import com.ferrex.android.core.admin.ScanOrder
import com.ferrex.android.core.admin.ServerFailure
import com.ferrex.android.core.admin.ServerHealth
import com.ferrex.android.core.admin.ServerJobs
import com.ferrex.android.core.admin.ServerLibrary
import com.ferrex.android.core.admin.ServerLoss
import com.ferrex.android.core.admin.ServerNeed
import com.ferrex.android.core.admin.ServerPart
import com.ferrex.android.core.admin.ServerPlayback
import com.ferrex.android.core.admin.ServerScan
import com.ferrex.android.core.admin.ServerTrouble
import com.ferrex.android.core.admin.ServerViewer
import com.ferrex.android.core.admin.ServerWork
import com.ferrex.android.core.admin.text
import java.text.DateFormat
import java.time.Instant
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import java.util.Date
import java.util.Locale
import java.util.TimeZone

// These are the sentences of the console (crates/ferrex-console), so that the phone, the browser
// and the desktop say the same about a server.

/** Times as people say them, seen from now. */
internal class ServerClock(now: Long, private val zone: ZoneId = ZoneId.systemDefault(),
    private val hours: (ZonedDateTime) -> String = ::shortTime) {
    private val now = Instant.ofEpochMilli(now).atZone(zone)

    private fun read(time: String): ZonedDateTime? =
        runCatching { OffsetDateTime.parse(time).atZoneSameInstant(zone) }.getOrNull()

    /** `19:42` today, `yesterday 19:42`, `Monday 19:42` in the last week, and otherwise `3 December`. */
    fun say(time: String): String = read(time)?.let { said(it) } ?: time

    private fun said(at: ZonedDateTime): String = when (ChronoUnit.DAYS.between(at.toLocalDate(), now.toLocalDate())) {
        0L -> hours(at)
        1L -> "yesterday ${hours(at)}"
        in 2L..6L -> "${WEEKDAY.format(at)} ${hours(at)}"
        else -> (if (at.year == now.year) DAY else DAY_AND_YEAR).format(at)
    }

    fun since(time: String): String = "since ${say(time)}"
    fun since(time: Long): String = "since ${said(Instant.ofEpochMilli(time).atZone(zone))}"

    /** `4 days`: how long ago something began, in the largest unit that fits. */
    fun lasting(time: String): String? {
        val seconds = ChronoUnit.SECONDS.between(read(time) ?: return null, now).coerceAtLeast(0)
        val (count, unit) = when {
            seconds >= 86_400 -> seconds / 86_400 to "day"
            seconds >= 3_600 -> seconds / 3_600 to "hour"
            seconds >= 60 -> seconds / 60 to "minute"
            else -> seconds to "second"
        }
        return many(count, unit, "${unit}s")
    }

    private companion object {
        val WEEKDAY: DateTimeFormatter = DateTimeFormatter.ofPattern("EEEE", Locale.ENGLISH)
        val DAY: DateTimeFormatter = DateTimeFormatter.ofPattern("d MMMM", Locale.ENGLISH)
        val DAY_AND_YEAR: DateTimeFormatter = DateTimeFormatter.ofPattern("d MMMM uuuu", Locale.ENGLISH)
    }
}

/** As the phone writes times, with 12 or 24 hours. */
private fun shortTime(at: ZonedDateTime): String = DateFormat.getTimeInstance(DateFormat.SHORT)
    .apply { timeZone = TimeZone.getTimeZone(at.zone) }.format(Date.from(at.toInstant()))

/** `1 film`, `3,412 films`. */
internal fun many(count: Long, one: String, more: String): String =
    "${String.format(Locale.ENGLISH, "%,d", count)} ${if (count == 1L) one else more}"

/** Small numbers read better as words. */
private fun number(count: Int): String =
    listOf("No", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine").getOrNull(count) ?: "$count"

/** `Two things need you`. */
internal fun needsYou(count: Int): String =
    if (count == 1) "One thing needs you" else "${number(count)} things need you"

/** What the Server page has for somebody with these rights. */
internal fun AdminPermissions.serverPage(): String = when {
    hasAny(AdminRights.VIEWERS) -> "How it is, who is watching and what it does"
    hasAny(AdminRights.WORK) -> "How it is and what it does"
    else -> "Which scans are running"
}

/** The one sentence above everything else. A notice does not call for anybody. */
internal fun ServerHealth.summary(): String {
    val calls = needs.count { it.calls }
    return when {
        needs.isEmpty() -> "Everything is well."
        calls == 0 -> "Running."
        else -> "Running. ${needsYou(calls)}."
    }
}

/** `Running for 4 days · Version 0.208.0`. */
internal fun ServerHealth.about(clock: ServerClock): String = listOfNotNull(
    clock.lasting(started_at)?.let { "Running for $it" },
    version.takeIf { it.isNotBlank() }?.let { "Version $it" },
).joinToString(" · ")

/** Since when, and what it means. */
internal fun ServerNeed.said(clock: ServerClock): String =
    if (since.isBlank()) detail else "${clock.since(since).replaceFirstChar { it.uppercase() }}. $detail"

/** One person with two screens is one person. */
internal fun ServerPlayback.summary(): String = when (val people = watching.map { it.user }.distinct().size) {
    0 -> "Nobody is watching"
    1 -> "One person is watching"
    else -> "$people people are watching"
}

/** `Anna · Living room`, or just the name on a device without one. */
internal fun ServerViewer.who(): String = listOfNotNull(user, device?.takeIf { it.isNotBlank() }).joinToString(" · ")

/** How far they are, from 0 to 1. */
internal fun ServerViewer.share(): Float? {
    val (at, all) = (position ?: return null) to (duration ?: return null)
    return if (all > 0.0) (at / all).coerceIn(0.0, 1.0).toFloat() else null
}

/** `0:42:10 of 1:57:00`. */
internal fun ServerViewer.place(): String? {
    fun said(seconds: Double): String {
        val whole = seconds.coerceAtLeast(0.0).toLong()
        return String.format(Locale.ENGLISH, "%d:%02d:%02d", whole / 3_600, whole / 60 % 60, whole % 60)
    }
    return "${said(position ?: return null)} of ${said(duration ?: return null)}"
}

internal fun ServerViewer.stopQuestion(): String = "Stop $title?"
internal fun ServerViewer.stopConsequence(): String =
    "$user sees that an administrator stopped it, and can start it again in a minute."

/** `Scanning, 312 of 1,204 folders`. */
internal fun ServerScan.status(): String {
    val far = "${String.format(Locale.ENGLISH, "%,d", done)} of ${many(total, "folder", "folders")}"
    return when (state) {
        "waiting" -> "The scan begins"
        "running" -> if (total == 0L) "Looking for folders" else "Scanning, $far"
        "paused" -> "Paused at $far"
        // A newer server knows more than these three. The numbers hold for all of them.
        else -> far
    }
}

/** How far it is, from 0 to 1. Nobody knows at first. */
internal fun ServerScan.share(): Float? = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else null

/** What can be done about it, the first thing first. */
internal fun ServerScan.orders(): List<ScanOrder> = when (state) {
    "waiting", "running" -> listOf(ScanOrder.Pause, ScanOrder.Stop)
    "paused" -> listOf(ScanOrder.Resume, ScanOrder.Stop)
    else -> emptyList()
}

/** What the button does, for whoever hears it without the row around it. */
internal fun ScanOrder.about(library: ServerLibrary): String = when (this) {
    ScanOrder.Pause -> "Pause the scan of ${library.name}"
    ScanOrder.Resume -> "Go on with the scan of ${library.name}"
    ScanOrder.Stop -> "Stop the scan of ${library.name}"
}

/** What the scan looks at, without the part of the path that all its folders share. */
internal fun ServerLibrary.looksAt(): String? {
    val now = scan?.now?.takeIf { it.isNotBlank() } ?: return null
    val rest = folders.firstNotNullOfOrNull { folder ->
        now.takeIf { it.startsWith(folder.path + "/") }?.removePrefix(folder.path + "/")
    }
    return rest?.takeIf { it.isNotEmpty() } ?: now
}

/** Work besides the scans, which are listed by their library where they are known. */
internal fun ServerJobs.others(scans: Boolean): List<ServerWork> =
    work.filter { it.running + it.waiting > 0 && !(scans && it.kind == "scan") }

/** `3 running, 41 waiting`. */
internal fun ServerWork.numbers(): String = listOfNotNull(
    running.takeIf { it > 0 }?.let { "${String.format(Locale.ENGLISH, "%,d", it)} running" },
    waiting.takeIf { it > 0 }?.let { "${String.format(Locale.ENGLISH, "%,d", it)} waiting" },
).joinToString(", ")

/** `14 jobs failed`, if any did. */
internal fun ServerJobs.failures(): String? =
    failed.sumOf { it.count }.takeIf { it > 0 }?.let { "${many(it, "job", "jobs")} failed" }

/** Why it failed. An older server names some reasons only by a code. */
internal fun ServerFailure.reason(): String = why.ifBlank {
    when (val code = which.text("reason")) {
        "media_match_ambiguous" -> "Several titles fit the name equally well"
        "media_match_not_found" -> "No title fits the name"
        "media_identity_conflict" -> "Its ids belong to different titles"
        "episode_address_not_found" -> "The name has no episode number"
        else -> code.ifBlank { title }
    }
}

/** `Getting details in Films · 14 times, last 18:12`. */
internal fun ServerFailure.about(clock: ServerClock): String =
    "$title in $library · ${many(count, "time", "times")}, last ${clock.say(at)}"

/** Why a part has nothing, or nothing newer. Nothing if all is as it should be. */
internal fun ServerPart<*>.why(): String? = when {
    missing -> "This server cannot do that yet"
    trouble == ServerTrouble.Failed -> "This could not be read. The server is asked again in a moment."
    trouble == ServerTrouble.NotUnderstood ->
        "The server and this app do not understand each other. Update the older one."
    else -> null
}

/** An older server has none, but a proxy in front of a new one can say the same. */
internal fun noConsole(address: String): String =
    "The server shows no console at ${address.trimEnd('/')}, where settings, backups, people and logs would be. " +
        "It may need an update, or a proxy in front of it may let only the apps through."

/** Why there is no way to the console from here. Whoever can change that is told how. */
internal fun AdminPermissions.noWebAddress(): String {
    val way = "This app reaches the server through a direct connection, which no browser can use. " +
        "Open the console on a computer in its network"
    return if (has("server:update_settings")) "$way and set the server's web address under Network. Then it opens from here too."
        else "$way."
}

internal fun ServerLoss.said(clock: ServerClock): String =
    if (since == null) "The server does not answer. This fills in as soon as it is back."
    else "The server does not answer ${clock.since(since)}. This is how it was then."
