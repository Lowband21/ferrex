package com.ferrex.android.core.detail

import com.ferrex.android.core.playback.PlayIntentPolicy
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.presentation.core.ActionRole
import com.ferrex.presentation.core.Availability
import com.ferrex.presentation.core.DetailAction
import com.ferrex.presentation.core.DetailActionKind
import com.ferrex.presentation.core.DetailEffect
import com.ferrex.presentation.core.DetailFacts
import com.ferrex.presentation.core.DetailKind
import com.ferrex.presentation.core.DetailPageView
import com.ferrex.presentation.core.PlaySubject
import com.ferrex.presentation.core.PlaybackFacts
import com.ferrex.presentation.core.RailActivation
import com.ferrex.presentation.core.Readiness
import com.ferrex.presentation.core.RecoveryKind
import com.ferrex.presentation.core.SectionFact
import com.ferrex.presentation.core.SectionKind
import com.ferrex.presentation.core.SectionState
import com.ferrex.presentation.core.StartRequest
import com.ferrex.presentation.core.WatchCommand
import com.ferrex.presentation.core.WatchFacts
import com.ferrex.presentation.ffi.detailPageView

/**
 * The Android host of the shared detail page (D10-D13). The mapper describes what it knows as
 * [DetailFacts]; Rust orders the actions, decides their availability and copy, and names what each
 * one plays. This file only maps that view onto [DetailPageAction] and the host's contracts.
 */
internal object DetailPageActions {
    /** One bridge call per page mapping. */
    fun view(
        kind: DetailKind,
        playback: PlaybackFacts,
        watch: WatchFacts?,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        recovery: List<RecoveryKind>,
        rails: List<DetailRail>,
    ): DetailPageView = detailPageView(facts(kind, playback, watch, networkActionsEnabled, networkActionMessage, recovery, rails))

    /** What the host knows about a page, as the shared projection and DetailPage controller read it. */
    fun facts(
        kind: DetailKind,
        playback: PlaybackFacts,
        watch: WatchFacts?,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        recovery: List<RecoveryKind>,
        rails: List<DetailRail>,
    ): DetailFacts = DetailFacts(
        kind = kind,
        playback = playback,
        watch = watch,
        save = null,
        readiness = Readiness(networkActionsEnabled, networkActionMessage, substrate = true),
        policy = PlayIntentPolicy.resume,
        mpv = false,
        recovery = recovery,
        sections = rails.map { rail -> SectionFact(rail.kind.section, rail.state.section(rail.items.size)) },
    )

    /**
     * A watch record's actions alone (D11): [facts] through the shared projection, each with its
     * Rust label, Availability and the command it carries out. One bridge call per change.
     */
    fun watchActions(
        kind: DetailKind,
        facts: WatchFacts,
        networkActionsEnabled: Boolean,
        networkActionMessage: String?,
        target: String,
    ): List<Pair<DetailPageAction, WatchCommand>> = watchActions(watchFacts(kind, facts, networkActionsEnabled, networkActionMessage), target)

    /** A watch record's facts alone, as its own DetailPage controller is shown them. */
    fun watchFacts(kind: DetailKind, watch: WatchFacts, networkActionsEnabled: Boolean, networkActionMessage: String?): DetailFacts =
        facts(kind, PlaybackFacts.NoPlayback, watch, networkActionsEnabled, networkActionMessage, recovery = emptyList(), rails = emptyList())

    /** [facts]' watch actions, each with the command it carries out. One bridge call per change. */
    fun watchActions(facts: DetailFacts, target: String): List<Pair<DetailPageAction, WatchCommand>> = detailPageView(facts)
        .actions.mapNotNull { action ->
            val command = (action.effect as? DetailEffect.Watch)?.command ?: return@mapNotNull null
            action.toHost(Contracts { _, _ -> null }, target, null)?.let { it to command }
        }

    /** The contract a Play effect starts, from the host's own route builders. */
    fun interface Contracts {
        fun contract(subject: PlaySubject, start: StartRequest): PlaybackRouteContract?
    }

    /** The view's actions as host actions, in Rust order. */
    fun actions(view: DetailPageView, contracts: Contracts, watchTarget: String?): List<DetailPageAction> =
        view.actions.mapNotNull { it.toHost(contracts, watchTarget, null) }

    /** The view's recovery actions as host actions, in Rust order. */
    fun recovery(view: DetailPageView, libraryId: String?): List<DetailPageAction> =
        view.recovery.mapNotNull { it.toHost(Contracts { _, _ -> null }, null, libraryId) }

    /** D13: how each rail kind's items respond. */
    fun railPolicy(view: DetailPageView, kind: DetailRailKind, fallback: DetailRailActivationPolicy): DetailRailActivationPolicy =
        view.sections.firstOrNull { it.kind == kind.section }?.activation?.let { activation ->
            when (activation) {
                RailActivation.OPEN_DETAIL -> DetailRailActivationPolicy.Navigate
                RailActivation.INERT -> DetailRailActivationPolicy.Disabled
            }
        } ?: fallback

    /** A rail kind's position in Rust section order; unlisted kinds keep their place last. */
    fun sectionIndex(view: DetailPageView, kind: DetailRailKind): Int =
        view.sections.indexOfFirst { it.kind == kind.section }.let { if (it < 0) Int.MAX_VALUE else it }

    private fun DetailAction.toHost(contracts: Contracts, watchTarget: String?, libraryId: String?): DetailPageAction? {
        val hostKind = when (val kind = kind) {
            DetailActionKind.Resume -> DetailPageActionKind.Resume
            DetailActionKind.StartOver -> DetailPageActionKind.StartOver
            DetailActionKind.Play, DetailActionKind.PlayAgain, DetailActionKind.PlayNext,
            DetailActionKind.PlayFromBeginning -> DetailPageActionKind.Play
            DetailActionKind.MarkWatched -> DetailPageActionKind.MarkWatched
            DetailActionKind.MarkUnwatched -> DetailPageActionKind.MarkUnwatched
            DetailActionKind.ClearProgress -> DetailPageActionKind.ClearProgress
            DetailActionKind.UndoWatch -> DetailPageActionKind.UndoWatch
            DetailActionKind.RetryWatch, DetailActionKind.RetryWatchWrite -> DetailPageActionKind.RetryWatch
            is DetailActionKind.Recovery -> when (kind.kind) {
                RecoveryKind.BACK -> DetailPageActionKind.Back
                RecoveryKind.RETRY_CACHE -> DetailPageActionKind.RetryCache
                RecoveryKind.CLEAR_SELECTED_CACHE -> DetailPageActionKind.ClearSelectedCache
                RecoveryKind.CLEAR_ALL_CACHE -> DetailPageActionKind.ClearAllCache
                RecoveryKind.CHANGE_SERVER -> DetailPageActionKind.ChangeServer
                RecoveryKind.RESET_CONNECTION -> DetailPageActionKind.ResetConnection
                RecoveryKind.DIAGNOSTICS -> DetailPageActionKind.Diagnostics
                RecoveryKind.HOME -> return null
            }
            // Android offers no MPV, and Save stays outside the model.
            DetailActionKind.PlayInMpv, DetailActionKind.SaveToCollection -> return null
        }
        val contract = (effect as? DetailEffect.Play)?.let { contracts.contract(it.subject, it.start) }
        val reason = (availability as? Availability.Disabled)?.reason?.en
        return DetailPageAction(
            source = kind,
            effect = effect,
            kind = hostKind,
            label = label.en,
            role = role.host,
            enabled = reason == null,
            disabledReason = reason,
            playbackContract = contract,
            targetId = when (hostKind) {
                DetailPageActionKind.Resume, DetailPageActionKind.Play, DetailPageActionKind.StartOver -> contract?.logicalMediaId
                DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched,
                DetailPageActionKind.ClearProgress, DetailPageActionKind.UndoWatch -> watchTarget
                DetailPageActionKind.ClearSelectedCache -> libraryId
                else -> null
            },
            targetWatched = when (hostKind) {
                DetailPageActionKind.MarkWatched -> true
                DetailPageActionKind.MarkUnwatched -> false
                else -> null
            },
        )
    }

    private val ActionRole.host: DetailActionRole
        get() = when (this) {
            ActionRole.PRIMARY -> DetailActionRole.Primary
            ActionRole.SECONDARY -> DetailActionRole.Secondary
            ActionRole.RETRY -> DetailActionRole.Retry
            ActionRole.CACHE -> DetailActionRole.Cache
            ActionRole.DESTRUCTIVE -> DetailActionRole.DestructiveReset
            ActionRole.DIAGNOSTICS -> DetailActionRole.Diagnostics
            ActionRole.BACK -> DetailActionRole.Back
        }

    private fun DetailRailState.section(count: Int): SectionState = when (this) {
        DetailRailState.Available -> SectionState.Available(count.toUInt())
        DetailRailState.Empty -> SectionState.Empty
        DetailRailState.Unavailable -> SectionState.Unavailable
    }

    /** The recovery kinds this route can carry out, from the cache's visibility rules. */
    fun recoveryKinds(route: com.ferrex.android.core.browse.MediaRouteArgs): List<RecoveryKind> {
        val visibility = DetailCache.recoveryActions(route)
        return buildList {
            add(RecoveryKind.BACK)
            if (visibility.retryCacheSync) add(RecoveryKind.RETRY_CACHE)
            if (visibility.clearSelectedCache) add(RecoveryKind.CLEAR_SELECTED_CACHE)
            add(RecoveryKind.CLEAR_ALL_CACHE)
            if (visibility.changeServer) add(RecoveryKind.CHANGE_SERVER)
            if (visibility.resetConnection) add(RecoveryKind.RESET_CONNECTION)
            add(RecoveryKind.DIAGNOSTICS)
        }
    }
}

/** The shared section each rail kind is. */
internal val DetailRailKind.section: SectionKind
    get() = when (this) {
        DetailRailKind.Seasons -> SectionKind.SEASONS
        DetailRailKind.Episodes -> SectionKind.EPISODES
        DetailRailKind.SiblingEpisodes -> SectionKind.SIBLING_EPISODES
        DetailRailKind.Cast -> SectionKind.CAST
        DetailRailKind.GuestCast -> SectionKind.GUEST_CAST
        DetailRailKind.Crew -> SectionKind.CREW
        DetailRailKind.Recommendations -> SectionKind.RECOMMENDATIONS
        DetailRailKind.Similar -> SectionKind.SIMILAR
    }
