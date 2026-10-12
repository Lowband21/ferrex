package com.ferrex.android.qa

import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.home.HomeFeatureCard
import com.ferrex.android.core.home.HomeFeatureRow
import com.ferrex.android.core.home.HomeFeatureState
import com.ferrex.android.core.home.HomePresentationActions
import com.ferrex.android.core.home.HomeRowDestination
import com.ferrex.android.core.home.HomeRowKind
import com.ferrex.android.core.home.HomeRowState
import com.ferrex.android.core.home.HomeStatus
import com.ferrex.android.core.home.ContinueDetailsAvailability
import com.ferrex.android.core.home.HomeContinueCaption
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.core.watch.ContinueWatchingProgressState

/** Pure authored data/callback cases. No controller, admission, API or playback launch. */
internal enum class AuthoredHomeActionMode(val wireName: String) {
    Full("full"),
    NoPlayCallback("no-play-callback"),
    NoRowCallback("no-row-callback"),
    NoTargets("no-targets"),
    NoDetailsRoute("no-details-route"),
    NoDetailsOrPlayRoute("no-details-or-play-route"),
    Legacy("legacy"),
    ;

    companion object {
        fun from(value: String) = entries.firstOrNull { it.wireName == value }
            ?: error("Unknown authored Home action mode: $value")
    }
}

/** Explicit caption inputs, separate from route/callback capabilities and the artwork variant. */
internal enum class AuthoredContinueCaptionCase(val wireName: String) {
    Existing("existing"),
    AbsentResume("absent-resume"),
    AbsentProgress("absent-progress"),
    LongResume("long-resume"),
    ActualSubtitle("actual-subtitle"),
    ;

    companion object {
        fun from(value: String) = entries.firstOrNull { it.wireName == value }
            ?: error("Unknown authored Continue caption case: $value")
    }
}

private const val AUTHORED_HANDMADE_COLLECTION = "636f6c6c-7171-7000-8000-000000000003"

internal fun authoredPhoneHomeState(
    cards: Map<String, LibraryMediaCard>,
    mode: AuthoredHomeActionMode,
    longContinueTitle: Boolean = false,
    captionCase: AuthoredContinueCaptionCase = AuthoredContinueCaptionCase.Existing,
): HomeFeatureState {
    fun item(slug: String, progress: Float? = null, resume: String? = null): HomeFeatureCard {
        val source = cards.getValue(slug)
        // Stress only the caption; the authored occurrence, route, artwork and callbacks stay exact.
        val original = if (longContinueTitle && progress != null && slug == "fantastic-mr-fox") {
            source.copy(title = "${source.title} — Restored international edition with an intentionally long title")
        } else source
        val detailsAvailable = mode !in listOf(AuthoredHomeActionMode.NoDetailsRoute, AuthoredHomeActionMode.NoDetailsOrPlayRoute) || progress == null
        // Preserve the old stress input verbatim for attribution. Phone051 consumes the
        // typed availability below; this legacy combined subtitle is not parsed or shortened.
        val card = if (detailsAvailable) original else original.copy(subtitle = "Details unavailable in authored fixture")
        val progressLabel = if (captionCase == AuthoredContinueCaptionCase.AbsentProgress) ""
            else progress?.let { "${(it * 100).toInt()}% watched" }.orEmpty()
        val suppliedResume = when (captionCase) {
            AuthoredContinueCaptionCase.AbsentResume, AuthoredContinueCaptionCase.AbsentProgress -> null
            AuthoredContinueCaptionCase.LongResume -> if (slug == "fantastic-mr-fox" && progress != null) "Resume · 123456:23:18" else resume
            else -> resume
        }
        val actualSubtitle = when {
            captionCase == AuthoredContinueCaptionCase.ActualSubtitle && progress != null ->
                "Part 2 · Restored international edition with an intentionally long actual subtitle"
            detailsAvailable -> original.subtitle
            else -> null // This original unavailable fixture supplied only a local status, not a service subtitle.
        }
        return HomeFeatureCard(card, card.route.takeIf { detailsAvailable }, ContinueWatchingCard(
            card.stableKey, card.title, card.subtitle, progressLabel,
            progress, ContinueWatchingProgressState.InProgress, card.imageKey, card.route),
            playRoute = card.route.takeIf { progress != null && mode !in listOf(AuthoredHomeActionMode.NoTargets, AuthoredHomeActionMode.NoDetailsOrPlayRoute) },
            playLabel = "Resume".takeIf { progress != null }, resumeLabel = suppliedResume,
            continueCaption = HomeContinueCaption(
                if (detailsAvailable) ContinueDetailsAvailability.Available else ContinueDetailsAvailability.Unavailable,
                actualSubtitle,
            ))
    }
    val destinationsAvailable = mode != AuthoredHomeActionMode.NoTargets
    return HomeFeatureState(HomeStatus.Ready, "Home", "Authored source043", listOf(
        HomeFeatureRow("authored-continue", "Continue watching", "Authored progress only", HomeRowKind.ContinueWatching, HomeRowState.Ready,
            listOf(item("fantastic-mr-fox", .27f, "Resume · 23:18"), item("arrival", .35f, "Resume · 41:06"), item("spirited-away", .10f, "Resume · 12:40"))),
        HomeFeatureRow("authored-strange", "Strange company", "", HomeRowKind.Collection, HomeRowState.Ready,
            listOf(item("lighthouse"), item("arrival"), item("annihilation")),
            HomeRowDestination.Collections.takeIf { destinationsAvailable }),
        HomeFeatureRow("authored-handmade", "Handmade worlds", "", HomeRowKind.Collection, HomeRowState.Ready,
            listOf(item("fantastic-mr-fox"), item("spirited-away"), item("grand-budapest-hotel")),
            HomeRowDestination.Collection(AUTHORED_HANDMADE_COLLECTION, "Handmade worlds").takeIf { destinationsAvailable }),
    ))
}

internal fun authoredPhoneHomeActions(home: HomeFeatureState, mode: AuthoredHomeActionMode, record: (String) -> Unit): HomePresentationActions? {
    if (mode == AuthoredHomeActionMode.Legacy) return null
    return HomePresentationActions(
        onDetails = { row, item -> record("home-details:$row:$item") },
        onPlay = if (mode == AuthoredHomeActionMode.NoPlayCallback) null else { row, item ->
            val target = home.rows.first { it.key == row }.items.first { it.card.stableKey == item }
            check(target.playRoute != null) { "Authored Play fired without a target" }
            record("home-play:$row:$item")
        },
        onOpenRow = if (mode == AuthoredHomeActionMode.NoRowCallback) null else { row ->
            when (val destination = home.rows.first { it.key == row }.destination) {
                HomeRowDestination.Collections -> record("home-row:$row:collections")
                is HomeRowDestination.Collection -> record("home-row:$row:collection:${destination.collectionId}")
                null -> error("Authored See all fired without a destination")
            }
        },
        // Phone Manage Home has no approved native screen; no unrelated replacement.
        onManage = null,
    )
}
