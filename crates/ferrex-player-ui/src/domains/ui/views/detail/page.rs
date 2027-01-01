//! Desktop host for the shared detail page (D10-D13, D17).
//!
//! The desktop reads its repository and watch caches into `DetailFacts`, and
//! maps the Rust-ordered actions onto its own widgets and messages. Which
//! actions exist, their labels, whether they are enabled and why not, and
//! what each one starts all come from `ferrex_presentation::detail_page`.
//! A drawn action steps its page's `DetailPage` controller when pressed
//! ([`DetailPages`]), so a press on a stale view does nothing (I2).

use super::components::{
    action_row_width, action_row_width_beside, action_width, menu_width,
};
use crate::domains::ui::views::detail::DetailRailActivationPolicy;
use crate::{
    domains::ui::{
        channels::{ChannelsMessage, authoring::personal},
        collection_save::CollectionSaveMessage,
        messages::UiMessage,
        playback_ui::{PlaybackMessage, ordinary, plays_from, trailers},
        shell_ui::UiShellMessage,
        views::detail::{
            DetailAction, DetailActionMenuItem, DetailArtAspect,
            DetailLayoutPlan, DetailMetadataPill, layout_for_state,
        },
    },
    infra::design_tokens::SizeProvider,
    state::State,
};
use ferrex_model::{MediaID, SeriesID};
use ferrex_presentation::Availability;
use ferrex_presentation::detail_page::{
    self, ActionRole, DetailActionKind, DetailEffect, DetailPageView,
    EpisodeProgress, PlaySubject, RailActivation, RecoveryKind, SectionKind,
    WatchCommand, WatchFacts, WatchKnowledge,
};
use ferrex_presentation::play_intent::{ProgressFact, Readiness, StartRequest};
use ferrex_presentation::watch_bar::{
    BarControl, BarIcon, BarPlace, BarRoom, BarScope, BarSlot, BarWidths,
    WatchBar, watch_bar,
};
use ferrex_presentation::{
    Controller,
    detail_page::{DetailFacts, DetailPage, DetailPageEvent},
    navigation::VisitId,
};
use lucide_icons::Icon;

/// The header remains available on partial results. Reserve explicit
/// recovery buttons for a wholly missing page.
pub(crate) fn recovery_actions() -> Vec<DetailAction> {
    detail_page::recovery(
        detail_page::DetailKind::Missing,
        vec![RecoveryKind::Back, RecoveryKind::Home],
    )
    .into_iter()
    .filter_map(|action| {
        let id = if matches!(
            action.kind,
            DetailActionKind::Recovery {
                kind: RecoveryKind::Home
            }
        ) {
            "home"
        } else {
            "back"
        };
        let message = message(action.effect, &Targets::default(), None)?;
        Some(DetailAction::secondary(id, action.label.en, message))
    })
    .collect()
}

/// Which of a desktop detail's action sets a controller shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetailSite {
    /// A standard movie detail.
    Movie,
    /// A standard series, season or episode detail.
    Episodes,
    /// The selected season's menu.
    SeasonSelector(ferrex_model::SeasonID),
    /// The ten-foot detail's action shelf.
    TenFoot,
    /// The ten-foot selected season's playback controls.
    TenFootSeason,
}

/// One drawn press: the controller, and the view revision it was drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gate {
    visit: VisitId,
    site: DetailSite,
    revision: u64,
}

/// A press on a detail action, stepped as Activate before `then` (the
/// action's effect as the host's message) is carried out.
#[derive(Clone)]
pub struct DetailTap {
    gate: Gate,
    action: DetailActionKind,
    then: UiMessage,
}

impl DetailTap {
    /// The message the press runs once Rust returns the action's effect.
    #[cfg(test)]
    pub(crate) fn then(&self) -> &UiMessage {
        &self.then
    }
}

impl std::fmt::Debug for DetailTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "DetailTap({:?}, {:?}, {:?})",
            self.gate, self.action, self.then
        )
    }
}

#[derive(Debug)]
struct Site {
    site: DetailSite,
    page: DetailPage,
    facts: Option<DetailFacts>,
    view: DetailPageView,
    revision: u64,
}

/// The `DetailPage` controllers of the frame on top's visit (D17, I2), one
/// per site. A view shows its controller the facts behind the actions it
/// draws, when they change; a press carries the revision of the view it was
/// drawn in, and its message runs only when Rust returns the action's effect
/// for that revision. A new visit starts new controllers, so a press drawn
/// for a visit the user left has none to step.
#[derive(Debug, Default)]
pub struct DetailPages(std::sync::Mutex<(Option<VisitId>, Vec<Site>)>);

impl DetailPages {
    /// The view of `facts` for `site` and the gate its presses carry.
    fn show(
        &self,
        visit: VisitId,
        site: DetailSite,
        facts: &DetailFacts,
    ) -> (DetailPageView, Gate) {
        let mut pages = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (shown, sites) = &mut *pages;
        if *shown != Some(visit) {
            *shown = Some(visit);
            sites.clear();
        }
        let index = match sites.iter().position(|kept| kept.site == site) {
            Some(index) => index,
            None => {
                // Two seasons can project identical facts. A tap from the
                // previous menu must still lose its controller on a switch.
                if matches!(site, DetailSite::SeasonSelector(_)) {
                    sites.retain(|kept| {
                        !matches!(kept.site, DetailSite::SeasonSelector(_))
                    });
                }
                sites.push(Site {
                    site,
                    page: DetailPage::new(),
                    facts: None,
                    view: DetailPageView::default(),
                    revision: 0,
                });
                sites.len() - 1
            }
        };
        let kept = &mut sites[index];
        if kept.facts.as_ref() != Some(facts) {
            kept.facts = Some(facts.clone());
            let step = kept.page.step(
                DetailPageEvent::Show {
                    facts: facts.clone(),
                },
                crate::domains::ui::playback_ui::intent::now(),
            );
            kept.revision = step.revision;
            if let Some(view) = step.view {
                kept.view = view;
            }
        }
        (
            kept.view.clone(),
            Gate {
                visit,
                site,
                revision: kept.revision,
            },
        )
    }

    /// The gate of the view last shown at `site` in `visit`.
    fn gate(&self, visit: VisitId, site: DetailSite) -> Option<Gate> {
        let pages = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (shown, sites) = &*pages;
        (*shown == Some(visit))
            .then(|| sites.iter().find(|kept| kept.site == site))
            .flatten()
            .map(|kept| Gate {
                visit,
                site,
                revision: kept.revision,
            })
    }

    /// Step a press on `action` drawn under `gate`; true when Rust returned
    /// the action's effect for that view. A press drawn for a visit the user
    /// left has no controller to step.
    fn activate(&self, gate: Gate, action: DetailActionKind) -> bool {
        let mut pages = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (shown, sites) = &mut *pages;
        if *shown != Some(gate.visit) {
            return false;
        }
        let Some(kept) = sites.iter_mut().find(|kept| kept.site == gate.site)
        else {
            return false;
        };
        !kept
            .page
            .step(
                DetailPageEvent::Activate {
                    revision: gate.revision,
                    action,
                },
                crate::domains::ui::playback_ui::intent::now(),
            )
            .effects
            .is_empty()
    }
}

/// The gate of the view last shown at `site` for the frame on top, read
/// before an update shows the controller newer facts.
pub(crate) fn shown_gate(state: &State, site: DetailSite) -> Option<Gate> {
    let visit = state.domains.ui.state.navigation.view().top.visit;
    state.domains.ui.state.detail_pages.gate(visit, site)
}

/// A press on a slot showing Rust action `source`, made on the view `shown`
/// names: true when Rust returns the action's effect for that view (I2). A
/// slot with no Rust action (a host-only one) is the host's.
pub(crate) fn pressed(
    state: &State,
    shown: Option<Gate>,
    source: Option<DetailActionKind>,
) -> bool {
    let Some(action) = source else {
        return true;
    };
    shown.is_some_and(|gate| {
        state.domains.ui.state.detail_pages.activate(gate, action)
    })
}

/// The view a desktop detail draws for `facts` at `site`, shown to the
/// frame on top's controller, with the gate its presses carry.
pub(crate) fn shown(
    state: &State,
    site: DetailSite,
    facts: &DetailFacts,
) -> (DetailPageView, Gate) {
    let visit = state.domains.ui.state.navigation.view().top.visit;
    state.domains.ui.state.detail_pages.show(visit, site, facts)
}

/// `message`, pressed on `action` as drawn under `gate`.
pub(crate) fn gated(
    gate: Option<Gate>,
    action: DetailActionKind,
    message: Option<UiMessage>,
) -> Option<UiMessage> {
    let message = message?;
    Some(match gate {
        Some(gate) => UiMessage::DetailActivate(Box::new(DetailTap {
            gate,
            action,
            then: message,
        })),
        None => message,
    })
}

/// A press: its message runs only when the page's controller returns the
/// action's effect for the view it was drawn in (I2).
pub(crate) fn activate(
    state: &mut State,
    tap: DetailTap,
) -> crate::common::messages::DomainUpdateResult {
    use crate::common::messages::{DomainMessage, DomainUpdateResult};
    if !state
        .domains
        .ui
        .state
        .detail_pages
        .activate(tap.gate, tap.action)
    {
        return DomainUpdateResult::task(iced::Task::none());
    }
    DomainUpdateResult::task(iced::Task::done(DomainMessage::Ui(tap.then)))
}

/// D13: how a relationship rail's items respond, from the shared rule.
pub(crate) fn rail_policy(kind: SectionKind) -> DetailRailActivationPolicy {
    match detail_page::rail_activation(kind) {
        RailActivation::OpenDetail => DetailRailActivationPolicy::Navigate,
        RailActivation::Inert => DetailRailActivationPolicy::Disabled,
    }
}

/// Launch and network gate inputs (D8): the play-intent readiness.
pub(crate) fn readiness(state: &State) -> Readiness {
    crate::domains::ui::playback_ui::intent::readiness(state)
}

/// An item's progress from the desktop watch cache; unread until the cache
/// has loaded.
pub(crate) fn progress(state: &State, media: MediaID) -> ProgressFact {
    match state.domains.media.state.user_watch_state.as_ref() {
        Some(_) => crate::domains::ui::playback_ui::start::current_progress(
            state, media,
        ),
        None => ProgressFact::Unread,
    }
}

/// Where another device takes `media` up: where Play here would.
pub(crate) fn start_elsewhere(
    state: &State,
    media: MediaID,
) -> ferrex_remote_core::wire::From {
    use ferrex_presentation::play_intent::{StartChoice, start_choice};
    use ferrex_remote_core::wire::From;
    match start_choice(
        &progress(state, media),
        &crate::domains::ui::playback_ui::start::resume_policy(state),
    ) {
        StartChoice::Resume { position_ms } => From::At {
            us: position_ms * 1_000,
        },
        StartChoice::Beginning => From::Start,
    }
}

/// Whether the episodes' progress is known (D12): ready once the watch cache
/// has loaded, unavailable after its read failed, loading before.
pub(crate) fn episode_progress(state: &State) -> EpisodeProgress {
    if state.domains.media.state.user_watch_state.is_some() {
        EpisodeProgress::Ready
    } else if state.domains.ui.state.watch_status_unavailable {
        EpisodeProgress::Unavailable { message: None }
    } else {
        EpisodeProgress::Loading
    }
}

/// The verified global watch item for `media`, when every fence holds.
pub(crate) fn verified_watch_item(
    state: &State,
    media: MediaID,
) -> Option<&personal::model::GlobalItem> {
    let p = &state.domains.ui.state.channels.personal;
    let authority = p.authority.as_ref()?;
    if !state.is_authenticated
        || !state.domains.auth.state.is_authenticated
        || p.watch_error.is_some()
        || p.manual_needs_refresh(media)
        || p.pending_manual(media).is_some()
        || authority.epoch != state.domains.ui.state.channels.epoch
        || authority.server != state.server_url
        || authority.api_identity
            != std::sync::Arc::as_ptr(&state.api_service) as *const () as usize
        || crate::common::messages::ContentTaskAuthority::capture(state)
            .is_none_or(|current| !current.is_current(state))
        || p.watch_context != Some(media)
        || state
            .content_access
            .as_ref()
            .is_none_or(|grant| grant.account_id != authority.account_id)
    {
        return None;
    }
    p.global.get(&media)
}

/// The detail's manual watch state (D11), and the message that retries its
/// failed write.
pub(crate) struct PersonalWatch {
    pub(crate) facts: WatchFacts,
    retry: Option<UiMessage>,
}

/// Watch facts from the personal-channel state, when this detail is its
/// watch context. The toggle needs a verified record to know its direction;
/// Clear progress (D11) is offered while the watch cache holds progress or a
/// completion for the item.
pub(crate) fn personal_watch(
    state: &State,
    media: MediaID,
) -> Option<PersonalWatch> {
    let id = media.as_uuid();
    let server_progress = state
        .domains
        .media
        .state
        .user_watch_state
        .as_ref()
        .is_some_and(|watch| {
            watch.in_progress.contains_key(id) || watch.completed.contains(id)
        });
    personal_watch_facts(
        &state.domains.ui.state.channels.personal,
        media,
        verified_watch_item(state, media),
        server_progress,
    )
}

/// [`personal_watch`] over the personal-channel state, given the verified
/// record (if every fence holds) and whether the server holds progress that
/// Clear progress would remove.
pub(crate) fn personal_watch_facts(
    p: &personal::PersonalState,
    media: MediaID,
    verified: Option<&personal::model::GlobalItem>,
    server_progress: bool,
) -> Option<PersonalWatch> {
    use personal::{Message, model::WritePhase};
    if p.watch_context != Some(media) || p.authority.is_none() {
        return None;
    }
    let limits = p.limits.as_ref();
    let manual = limits.is_some_and(|limits| limits.manual_watch);
    if let Some(pending) = p.pending_manual(media) {
        let failed = pending.phase != WritePhase::Pending;
        return Some(PersonalWatch {
            facts: WatchFacts {
                knowledge: WatchKnowledge::Loading,
                pending: !failed,
                manual: manual && !failed,
                clear: false,
                undo: false,
                failed_write: failed,
            },
            retry: failed.then(|| {
                ChannelsMessage::Personal(Message::RetryWrite(
                    pending.command_id,
                ))
                .into()
            }),
        });
    }
    let knowledge = match verified {
        Some(item) => WatchKnowledge::Known {
            watched: item.watched,
            server_progress,
        },
        None if p
            .reads
            .in_flight(&personal::model::ReadTarget::Watch(media)) =>
        {
            WatchKnowledge::Loading
        }
        None => WatchKnowledge::Unavailable,
    };
    let known = matches!(knowledge, WatchKnowledge::Known { .. });
    Some(PersonalWatch {
        facts: WatchFacts {
            knowledge,
            pending: false,
            manual: manual && knowledge != WatchKnowledge::Unavailable,
            clear: true,
            undo: known
                && limits.is_some_and(|limits| limits.undo)
                && p.manual_receipt(media).is_some(),
            failed_write: false,
        },
        retry: None,
    })
}

/// A series page's watch facts (D11), from the watch cache and the series
/// write: the series counts as watched when every episode is completed. The
/// server's series route marks and unmarks it; it has no clear or undo.
pub(crate) fn series_watch(
    state: &State,
    series: ferrex_model::SeriesID,
) -> Option<PersonalWatch> {
    use crate::domains::ui::playback_ui::ordinary;
    use ferrex_presentation::play_intent::EpisodeWatch;
    let write = state
        .ordinary_playback
        .series_write
        .filter(|write| write.series == series);
    if let Some(write) = write {
        return Some(PersonalWatch {
            facts: WatchFacts {
                knowledge: WatchKnowledge::Loading,
                pending: !write.failed,
                manual: !write.failed,
                clear: false,
                undo: false,
                failed_write: write.failed,
            },
            retry: write.failed.then(|| {
                PlaybackMessage::Ordinary(ordinary::Message::MarkSeries(
                    series,
                    write.watched,
                ))
                .into()
            }),
        });
    }
    let rows =
        crate::domains::media::selectors::series_episode_rows(state, series)
            .into_iter()
            .flatten()
            .filter(|r| r.season_number > 0)
            .collect::<Vec<_>>();
    let knowledge = if state.domains.media.state.user_watch_state.is_none() {
        if state.domains.ui.state.watch_status_unavailable {
            WatchKnowledge::Unavailable
        } else {
            WatchKnowledge::Loading
        }
    } else if rows.is_empty() {
        WatchKnowledge::Unavailable
    } else {
        WatchKnowledge::Partial {
            watched: rows
                .iter()
                .filter(|row| row.watch == EpisodeWatch::Completed)
                .count() as u32,
            total: rows.len() as u32,
            in_progress: rows
                .iter()
                .filter(|row| row.watch == EpisodeWatch::InProgress)
                .count() as u32,
        }
    };
    let known = matches!(
        knowledge,
        WatchKnowledge::Known { .. } | WatchKnowledge::Partial { .. }
    );
    Some(PersonalWatch {
        facts: WatchFacts {
            knowledge,
            pending: false,
            manual: known,
            clear: false,
            undo: false,
            failed_write: false,
        },
        retry: None,
    })
}

/// A selected season's watch actions use that season UUID, including Specials.
pub(crate) fn season_watch(
    state: &State,
    season: ferrex_model::SeasonID,
) -> Option<PersonalWatch> {
    let episodes = state
        .domains
        .ui
        .state
        .repo_accessor
        .get_season_episodes(&season)
        .ok()?;
    let watch = state.domains.media.state.user_watch_state.as_ref()?;
    let total = episodes.len() as u32;
    let watched = episodes
        .iter()
        .filter(|e| watch.completed.contains(&e.id.0))
        .count() as u32;
    let in_progress = episodes
        .iter()
        .filter(|e| watch.in_progress.contains_key(&e.id.0))
        .count() as u32;
    Some(PersonalWatch {
        facts: WatchFacts {
            knowledge: WatchKnowledge::Partial {
                watched,
                total,
                in_progress,
            },
            pending: false,
            manual: total > 0,
            clear: false,
            undo: false,
            failed_write: false,
        },
        retry: None,
    })
}

/// The media each of the page's subjects names.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Targets {
    /// The page's own movie or episode.
    pub(crate) item: Option<MediaID>,
    /// The next episode.
    pub(crate) next: Option<MediaID>,
    /// The first episode.
    pub(crate) first: Option<MediaID>,
    /// The title Save opens.
    pub(crate) save: Option<MediaID>,
    /// The watch record watch actions act on.
    pub(crate) watch: Option<MediaID>,
    /// A series page whose next episode the server picks.
    pub(crate) series: Option<SeriesID>,
}

impl Targets {
    pub(crate) fn subject(&self, subject: PlaySubject) -> Option<MediaID> {
        match subject {
            PlaySubject::Item => self.item,
            PlaySubject::Next => self.next,
            PlaySubject::First => self.first,
        }
    }
}

/// The desktop message for an effect, or `None` when the host has no target.
pub(crate) fn message(
    effect: DetailEffect,
    targets: &Targets,
    watch: Option<&PersonalWatch>,
) -> Option<UiMessage> {
    use personal::Message;
    Some(match effect {
        DetailEffect::Play { subject, start, .. } => {
            let media = targets.subject(subject)?;
            match start {
                StartRequest::FromBeginning => {
                    PlaybackMessage::PlayMediaWithIdFromStart(media)
                }
                StartRequest::At { seconds } => {
                    PlaybackMessage::PlayMediaWithIdAt(media, seconds as f32)
                }
                StartRequest::Saved => PlaybackMessage::PlayMediaWithId(media),
            }
            .into()
        }
        DetailEffect::OpenSave => {
            CollectionSaveMessage::Open(targets.save?).into()
        }
        DetailEffect::Watch { command } => match (command, targets.watch) {
            (
                WatchCommand::Reload,
                Some(media @ (MediaID::Movie(_) | MediaID::Episode(_))),
            ) if watch.is_some() => {
                ChannelsMessage::Personal(Message::RefreshWatch(media)).into()
            }
            // A page without a personal watch record retries the watch cache.
            (WatchCommand::Reload, _) => {
                PlaybackMessage::Ordinary(ordinary::Message::RefreshWatch)
                    .into()
            }
            (WatchCommand::RetryWrite, _) => watch?.retry.clone()?,
            (
                WatchCommand::MarkWatched | WatchCommand::MarkUnwatched,
                Some(MediaID::Series(series)),
            ) => crate::domains::ui::bulk_watch::Message::Open(
                ferrex_core::domain::watch::BulkWatchScope::Series {
                    id: series.0,
                },
                command == WatchCommand::MarkWatched,
            )
            .into(),
            (
                WatchCommand::MarkWatched | WatchCommand::MarkUnwatched,
                Some(MediaID::Season(season)),
            ) => crate::domains::ui::bulk_watch::Message::Open(
                ferrex_core::domain::watch::BulkWatchScope::Season {
                    id: season.0,
                },
                command == WatchCommand::MarkWatched,
            )
            .into(),
            (WatchCommand::MarkWatched, Some(media)) => {
                ChannelsMessage::Personal(Message::Mark(media, true)).into()
            }
            (WatchCommand::MarkUnwatched, Some(media)) => {
                ChannelsMessage::Personal(Message::Mark(media, false)).into()
            }
            (WatchCommand::Undo, Some(media)) => {
                ChannelsMessage::Personal(Message::Undo(media)).into()
            }
            (WatchCommand::ClearProgress, Some(media)) => {
                PlaybackMessage::Ordinary(ordinary::Message::ClearProgress(
                    media,
                ))
                .into()
            }
            _ => return None,
        },
        DetailEffect::Recover { kind } => match kind {
            RecoveryKind::Back => UiShellMessage::NavigateBack.into(),
            RecoveryKind::Home => UiShellMessage::NavigateHome.into(),
            _ => return None,
        },
    })
}

/// One row of actions: its ids, of which the primary keeps the page's historic
/// one, and how it is drawn.
pub(crate) struct ActionRow {
    /// A silent recognition pass from this title.
    pub(crate) find: Option<DetailAction>,
    /// A paused start of the same target as the primary action.
    pub(crate) catch_up: Option<DetailAction>,
    /// What lies beside the title ([`trailer`]).
    pub(crate) trailer: Option<DetailAction>,
    pub(crate) primary: &'static str,
    /// The menu, which is open by this name.
    pub(crate) more: &'static str,
    /// A series keeps its scoped watch toggle beside Play and More.
    pub(crate) scoped: bool,
    /// The width it has; none where nothing is drawn.
    pub(crate) room: Option<RowRoom>,
}

pub(crate) fn find_place(
    state: &State,
    view: &DetailPageView,
    targets: &Targets,
    gate: Option<Gate>,
) -> Option<DetailAction> {
    let primary = view
        .actions
        .iter()
        .find(|a| a.role == ActionRole::Primary)?;
    let DetailEffect::Play { subject, .. } = primary.effect else {
        return None;
    };
    let offer = ordinary::finder::offer(state, targets.subject(subject)?)?;
    let id = "find-place";
    let label = "Find my place";
    let button = match (&primary.availability, offer) {
        (Availability::Enabled, Ok(message)) => DetailAction::secondary(
            id,
            label,
            gated(gate, primary.kind, Some(message.into()))?,
        ),
        (Availability::Disabled { reason }, _) => {
            DetailAction::disabled(id, label).with_subtitle(reason.en.clone())
        }
        (_, Err(reason)) => {
            DetailAction::disabled(id, label).with_subtitle(reason)
        }
    };
    Some(button.with_icon(Icon::Film))
}

pub(super) const CATCH_UP_ID: &str = "catch-up";

/// A controller-checked alternative to the displayed Play or Resume.
/// There is only one per page, never a second one on a season selector.
pub(crate) fn catch_up(
    state: &State,
    view: &DetailPageView,
    targets: &Targets,
    gate: Option<Gate>,
) -> Option<DetailAction> {
    let primary = view
        .actions
        .iter()
        .find(|a| a.role == ActionRole::Primary)?;
    let DetailEffect::Play { subject, start, .. } = primary.effect else {
        return None;
    };
    let position_ms = match (primary.kind, start) {
        (DetailActionKind::Resume, StartRequest::At { seconds }) => {
            ferrex_presentation::play_intent::ms_from_seconds(seconds)?
        }
        (DetailActionKind::Play | DetailActionKind::PlayNext, _) => 0,
        _ => return None,
    };
    let offer = ordinary::CatchUp::offer(
        state,
        targets.subject(subject)?,
        position_ms,
    )?;
    let id = CATCH_UP_ID;
    let label = "Catch me up";
    let button = match (&primary.availability, offer) {
        (Availability::Enabled, Ok(request)) => {
            let press = gated(
                gate,
                primary.kind,
                Some(PlaybackMessage::CatchUp(request).into()),
            )?;
            DetailAction::secondary(id, label, press)
        }
        (Availability::Disabled { reason }, _) => {
            DetailAction::disabled(id, label).with_subtitle(reason.en.clone())
        }
        (_, Err(reason)) => {
            DetailAction::disabled(id, label).with_subtitle(reason)
        }
    };
    Some(button.with_icon(Icon::History))
}

/// Reserve one host-only place. The desktop and couch render their own
/// History glyph and keep this control beside Play while both fit.
pub(crate) fn catch_up_slot(index: usize) -> BarSlot {
    BarSlot {
        index: index as u32,
        place: BarPlace::Other,
        icon: BarIcon::Restart,
        short: None,
    }
}

/// The last of the facts about a title that a source plays.
pub(crate) fn source(
    state: &State,
    media: MediaID,
) -> Option<DetailMetadataPill> {
    let (words, is_away) = plays_from::words(state, media)?;
    Some(DetailMetadataPill::source(words, is_away))
}

/// One trailer plays at once. Several share a menu that lists them.
pub(crate) fn trailer(state: &State, media: MediaID) -> Option<DetailAction> {
    let files = trailers::offered(state, media);
    let name = trailers::name(files);
    let action = match files {
        [] => return None,
        // Play beside it says why.
        _ if trailers::blocked(state).is_some() => {
            DetailAction::disabled("trailer", name)
        }
        [file] => {
            DetailAction::secondary("trailer", name, trailers::press(file))
        }
        files => {
            let lines = files.iter().map(|file| {
                let label = trailers::line(file);
                DetailActionMenuItem::new(label, trailers::press(file))
            });
            DetailAction::menu("trailer", name, lines.collect())
        }
    };
    Some(action.with_icon(Icon::Clapperboard))
}

/// The shared bar tells the controls of a row apart by their place, and has
/// none for a trailer. It gets the season's, which only an episode has.
pub(crate) fn trailer_slot(index: usize) -> BarSlot {
    BarSlot {
        index: index as u32,
        place: BarPlace::Season,
        icon: BarIcon::Play,
        short: None,
    }
}

/// The width a row has in the window, and the plan its controls are drawn by.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RowRoom {
    plan: DetailLayoutPlan,
    /// Beside the artwork, where a row stands that is no wider.
    beside: f32,
    width: f32,
}

impl RowRoom {
    /// A page's own row, beside or under its artwork.
    pub(crate) fn page(state: &State, aspect: DetailArtAspect) -> Self {
        let plan = layout_for_state(state, aspect);
        Self::of(plan, &state.domains.ui.state.size_provider)
    }

    fn of(plan: DetailLayoutPlan, sizes: &SizeProvider) -> Self {
        Self {
            beside: action_row_width_beside(&plan, sizes),
            width: action_row_width(&plan, sizes),
            plan,
        }
    }

    /// The room for `bar` once it gets another control while somebody looks at
    /// the page. A row beside the artwork stays there, so what plays does not
    /// move away.
    fn staying(self, bar: &WatchBar, width: impl Fn(&BarSlot) -> f32) -> Self {
        let more = (!bar.more.is_empty()).then(|| menu_width(&self.plan));
        let gap = self.plan.action_cluster.gap;
        let controls = bar.primary.iter().chain(&bar.inline);
        let taken = controls
            .chain(&bar.retries)
            .map(width)
            .chain(more)
            .map(|control| control + gap)
            .sum::<f32>()
            - gap;
        let stays = taken <= self.beside;
        Self {
            width: if stays { self.beside } else { self.width },
            ..self
        }
    }

    /// Leaves behind More what the row has no width for. A retry stays in the
    /// open beside it, so its width goes first.
    fn fit(&self, bar: WatchBar, width: impl Fn(&BarSlot) -> f32) -> WatchBar {
        let gap = self.plan.action_cluster.gap;
        let retries = bar
            .retries
            .iter()
            .map(|slot| width(slot) + gap)
            .sum::<f32>();
        let row = bar.primary.iter().chain(&bar.inline);
        let last = row.clone().map(|slot| slot.index as usize + 1).max();
        let mut controls = vec![0.0; last.unwrap_or_default()];
        for slot in row {
            controls[slot.index as usize] = width(slot).into();
        }
        bar.fit(&BarWidths {
            controls,
            more: menu_width(&self.plan).into(),
            gap: gap.into(),
            row: (self.width - retries).into(),
        })
    }
}

/// The icon each of the bar's controls has in every desktop view.
pub(crate) fn bar_icon(icon: BarIcon) -> Icon {
    match icon {
        BarIcon::Play => Icon::Play,
        BarIcon::Restart => Icon::RotateCcw,
        BarIcon::Save => Icon::Bookmark,
        BarIcon::MarkWatched | BarIcon::MarkUnwatched => Icon::CircleCheck,
        BarIcon::Clear => Icon::X,
        BarIcon::Undo => Icon::Undo2,
        BarIcon::Retry => Icon::RefreshCw,
        BarIcon::Season => Icon::Layers,
        BarIcon::Devices => Icon::Cast,
        BarIcon::Follow => Icon::MonitorPlay,
        BarIcon::Preview => Icon::Film,
        BarIcon::Reminder => Icon::History,
    }
}

pub(crate) const RETRY_WATCH_ID: &str = "retry-watch";

fn action_id(row: &ActionRow, kind: DetailActionKind, index: usize) -> String {
    match kind {
        DetailActionKind::StartOver => format!("{}-from-start", row.primary),
        DetailActionKind::SaveToCollection => "save-to-collection".into(),
        DetailActionKind::RetryWatch => RETRY_WATCH_ID.into(),
        DetailActionKind::Recovery {
            kind: RecoveryKind::Back,
        } => "back".into(),
        DetailActionKind::Recovery {
            kind: RecoveryKind::Home,
        } => "home".into(),
        _ if index == 0 => row.primary.into(),
        other => format!("{}-{other:?}", row.primary).to_lowercase(),
    }
}

/// One Rust action as a desktop button: enabled with its message, or
/// disabled with its reason as the subtitle (I4).
fn button(
    action: &ferrex_presentation::detail_page::DetailAction,
    id: String,
    on_press: Option<UiMessage>,
) -> DetailAction {
    let label = action.label.en.clone();
    let mut button = match (&action.availability, on_press) {
        (Availability::Enabled, Some(message))
            if action.role == ActionRole::Primary =>
        {
            DetailAction::primary(id, label, message)
        }
        (Availability::Enabled, Some(message)) => {
            DetailAction::secondary(id, label, message)
        }
        // Over before it could be read, and the row keeps its shape.
        (Availability::Disabled { reason }, _)
            if reason.key == detail_page::copy::WATCH_LOADING.0 =>
        {
            DetailAction::disabled(id, label)
        }
        (Availability::Disabled { reason }, _) => {
            // Keep the reason in the target without squeezing a full
            // diagnostic into a line meant for the episode or position.
            use detail_page::copy;
            let explanation =
                if [copy::UNPLAYABLE_SEASON.0, copy::UNPLAYABLE_SERIES.0]
                    .contains(&reason.key.as_str())
                {
                    "No playable episodes"
                } else if [copy::UNPLAYABLE_MOVIE.0, copy::UNPLAYABLE_EPISODE.0]
                    .contains(&reason.key.as_str())
                {
                    "No playable file"
                } else {
                    &reason.en
                };
            DetailAction::disabled(id, label).with_subtitle(explanation)
        }
        (Availability::Enabled, None) => DetailAction::disabled(id, label),
    };
    if action.role == ActionRole::Primary && button.on_press.is_none() {
        button = button.with_icon(Icon::Play);
    }
    button
}

/// A page's Rust actions and the host's own `extras`, placed as
/// every client places them ([`watch_bar`]): what plays first, a few controls
/// beside it, the rest and what the row has no width for in one menu, and a
/// failed read's or write's retry in the open.
pub(crate) fn standard_actions(
    view: &DetailPageView,
    targets: &Targets,
    watch: Option<&PersonalWatch>,
    row: &ActionRow,
    scope: BarScope,
    extras: Vec<(BarControl, DetailAction)>,
    gate: Option<Gate>,
) -> Vec<DetailAction> {
    let press = |action: &detail_page::DetailAction| {
        gated(gate, action.kind, message(action.effect, targets, watch))
    };
    let (controls, mut buttons): (Vec<_>, Vec<_>) = view
        .actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let id = action_id(row, action.kind, index);
            let button = button(action, id, press(action));
            let control = BarControl::Action {
                kind: action.kind,
                enabled: button.on_press.is_some(),
            };
            (control, button)
        })
        .chain(extras)
        .unzip();
    let mut bar = watch_bar(&controls, scope, BarRoom::Wide);
    // Give recognition the adjacent place. On older servers the existing
    // recap keeps it. Avoid a third competing start on a wide page.
    if row.find.is_some()
        && let Some(recap) = &row.catch_up
    {
        bar.more.insert(0, catch_up_slot(buttons.len()));
        buttons.push(recap.clone());
    }
    if let (Some(extra), Some(primary)) =
        (row.find.as_ref().or(row.catch_up.as_ref()), &bar.primary)
    {
        let inline = row.room.is_none_or(|room| {
            let width = |slot: &BarSlot| {
                action_width(&buttons[slot.index as usize], &room.plan)
            };
            let gap = room.plan.action_cluster.gap;
            let retries =
                bar.retries.iter().map(|s| width(s) + gap).sum::<f32>();
            width(primary)
                + retries
                + action_width(extra, &room.plan)
                + menu_width(&room.plan)
                + 2.0 * gap
                <= room.width
        });
        let slot = catch_up_slot(buttons.len());
        buttons.push(extra.clone());
        if inline {
            bar.inline.insert(0, slot);
        } else {
            bar.more.insert(0, slot);
        }
    }
    let trailer = row.trailer.as_ref().map(|trailer| {
        buttons.push(trailer.clone());
        trailer_slot(buttons.len() - 1)
    });
    // In the row a control has its icon, and its short name if it has one.
    // What the shared bar does not know has brought its own.
    let drawn = |slot: &BarSlot| {
        let index = slot.index as usize;
        let mut button = buttons[index].clone();
        if index < controls.len() {
            button = button.with_icon(bar_icon(slot.icon));
        }
        if let Some(short) = slot.short.as_ref()
            && !(row.scoped && slot.place == BarPlace::Toggle)
        {
            button.label = short.en.clone();
        }
        button
    };
    let mut room = row.room;
    if row.scoped
        && let Some(space) = &mut room
        && let Some(toggle) =
            bar.inline.iter().find(|s| s.place == BarPlace::Toggle)
    {
        // Keep the series controls in one row beside the poster whenever
        // they fit. A recap or Find my place can also live in More.
        let width = |slot: &BarSlot| {
            action_width(&drawn(slot), &space.plan)
                + space.plan.action_cluster.gap
        };
        let reserved = bar
            .primary
            .iter()
            .chain(&bar.retries)
            .map(width)
            .sum::<f32>()
            + width(toggle)
            + menu_width(&space.plan);
        if reserved <= space.beside {
            space.width = space.beside;
        }
        if bar.inline.first().is_some_and(|extra| {
            extra.place == BarPlace::Other
                && reserved + width(extra) > space.width
        }) {
            bar.more.insert(0, bar.inline.remove(0));
        }
    }
    // Whether More is there without the trailer.
    let mut had_menu = true;
    if let Some(slot) = trailer {
        if let Some(space) = room {
            let width =
                |slot: &BarSlot| action_width(&drawn(slot), &space.plan);
            let before = space.fit(bar.clone(), width);
            had_menu = !before.more.is_empty();
            room = Some(space.staying(&before, width));
        }
        let recap = bar
            .inline
            .first()
            .is_some_and(|first| first.place == BarPlace::Other);
        bar.inline.insert(usize::from(recap), slot);
    }
    if let Some(room) = &room {
        bar = room.fit(bar, |slot| action_width(&drawn(slot), &room.plan));
    }
    let mut actions = bar
        .primary
        .iter()
        .chain(&bar.inline)
        .map(drawn)
        .collect::<Vec<_>>();
    let menu = bar
        .more
        .iter()
        .flat_map(|slot| {
            let button = buttons[slot.index as usize].clone();
            if !button.menu_items.is_empty() {
                return button.menu_items;
            }
            vec![match button.on_press {
                Some(message) => {
                    DetailActionMenuItem::new(button.label, message)
                }
                None => DetailActionMenuItem::disabled(
                    button.label,
                    button.subtitle.unwrap_or_default(),
                ),
            }]
        })
        .collect::<Vec<_>>();
    if !menu.is_empty() {
        let mut more = DetailAction::menu(row.more, "More", menu);
        // A trailer that has no room itself brings More in the place of Save.
        // It is as wide then, so the row does not move.
        more.narrow = had_menu
            || bar.inline.iter().any(|slot| slot.place == BarPlace::Season);
        actions.push(more);
    }
    actions.extend(bar.retries.iter().map(drawn));
    for action in &view.recovery {
        actions.push(button(
            action,
            action_id(row, action.kind, 1),
            press(action),
        ));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D11 on the standard series page: the shared set offers Mark watched
    /// or Mark unwatched by the record, sent through the server's series
    /// route, and "Updating…" while that write is in flight.
    #[test]
    fn series_watch_actions_reach_the_series_route() {
        let series = SeriesID(Uuid::from_u128(0x55));
        let project = |watch: &PersonalWatch| {
            detail_page::project(&DetailFacts {
                kind: DetailKind::Series,
                playback: PlaybackFacts::NoPlayback,
                watch: Some(watch.facts),
                save: None,
                readiness: Readiness {
                    network_actions: true,
                    network_message: None,
                    substrate: true,
                },
                policy: Default::default(),
                mpv: false,
                recovery: Vec::new(),
                sections: Vec::new(),
            })
        };
        let targets = Targets {
            watch: Some(MediaID::Series(series)),
            ..Default::default()
        };
        for (watched, kind, mark) in [
            (false, DetailActionKind::MarkWatched, true),
            (true, DetailActionKind::MarkUnwatched, false),
        ] {
            let watch = PersonalWatch {
                facts: WatchFacts {
                    knowledge: WatchKnowledge::Known {
                        watched,
                        server_progress: false,
                    },
                    pending: false,
                    manual: true,
                    clear: false,
                    undo: false,
                    failed_write: false,
                },
                retry: None,
            };
            let view = project(&watch);
            let action = view.action(kind).expect("the toggle is offered");
            assert_eq!(action.availability, Availability::Enabled);
            assert!(matches!(
                message(action.effect, &targets, Some(&watch)),
                Some(UiMessage::BulkWatch(crate::domains::ui::bulk_watch::Message::Open(
                    ferrex_core::domain::watch::BulkWatchScope::Series{id},value
                ))) if id == series.0 && value == mark
            ));
            assert!(view.action(DetailActionKind::ClearProgress).is_none());
        }
        let pending = PersonalWatch {
            facts: WatchFacts {
                knowledge: WatchKnowledge::Loading,
                pending: true,
                manual: true,
                clear: false,
                undo: false,
                failed_write: false,
            },
            retry: None,
        };
        let view = project(&pending);
        assert!(view.actions.iter().any(|action| action.label.en
            == "Updating…"
            && matches!(action.availability, Availability::Disabled { .. })));
    }
    use ferrex_model::MovieID;
    use ferrex_presentation::detail_page::{
        DetailFacts, DetailKind, PlaybackFacts, SaveFacts,
    };
    use uuid::Uuid;

    /// What the row of a film shows in a window of this size, what waits
    /// behind More, and whether the row is too wide to stand beside the
    /// artwork.
    fn film_row(
        begun: bool,
        width: f32,
        height: f32,
        scale: f32,
        trailers: usize,
    ) -> (Vec<String>, Vec<String>, bool) {
        use crate::{
            domains::ui::views::detail::{
                DetailInterfaceMode, DetailLayoutInput, solve_detail_layout,
            },
            infra::{
                constants::layout::{calculations::ScaledLayout, grid},
                design_tokens::{ScalingContext, SizeProvider},
            },
        };
        use ferrex_presentation::play_intent::ProgressRow;
        let media = MediaID::Movie(MovieID(Uuid::from_u128(0x78)));
        let watch = PersonalWatch {
            facts: WatchFacts {
                knowledge: WatchKnowledge::Known {
                    watched: false,
                    server_progress: begun,
                },
                pending: false,
                manual: true,
                clear: true,
                undo: false,
                failed_write: false,
            },
            retry: None,
        };
        let progress = if begun {
            ProgressFact::Recorded {
                row: ProgressRow::from_seconds(522.0, 7_200.0, false, false),
            }
        } else {
            ProgressFact::Absent
        };
        let view = detail_page::project(&DetailFacts {
            kind: DetailKind::Movie,
            playback: PlaybackFacts::Item {
                progress,
                playable: true,
            },
            watch: Some(watch.facts),
            save: Some(SaveFacts {
                network_gated: false,
            }),
            readiness: Readiness {
                network_actions: true,
                network_message: None,
                substrate: true,
            },
            policy: Default::default(),
            mpv: false,
            recovery: Vec::new(),
            sections: Vec::new(),
        });
        let targets = Targets {
            item: Some(media),
            save: Some(media),
            watch: Some(media),
            ..Default::default()
        };
        let sizes =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        let plan = solve_detail_layout(DetailLayoutInput::from_runtime(
            width,
            height,
            50.0,
            DetailInterfaceMode::Desktop,
            &sizes,
            &ScaledLayout::new(sizes.scale, grid::EFFECTIVE_SPACING),
        ));
        let room = RowRoom::of(plan, &sizes);
        let lines = (1..=trailers).map(|n| {
            let label = format!("Trailer {n} · 2:31");
            DetailActionMenuItem::new(label, UiMessage::NoOp)
        });
        let trailer = match trailers {
            0 => None,
            1 => Some(DetailAction::secondary(
                "trailer",
                "Trailer",
                UiMessage::NoOp,
            )),
            _ => {
                Some(DetailAction::menu("trailer", "Trailers", lines.collect()))
            }
        };
        let mut actions = standard_actions(
            &view,
            &targets,
            Some(&watch),
            &ActionRow {
                find: None,
                catch_up: None,
                trailer: trailer
                    .map(|action| action.with_icon(Icon::Clapperboard)),
                primary: "play",
                more: "more",
                scoped: false,
                room: Some(room),
            },
            BarScope::Title,
            Vec::new(),
            None,
        );
        let gaps = plan.action_cluster.gap * (actions.len() - 1) as f32;
        let drawn = actions
            .iter()
            .map(|action| action_width(action, &plan))
            .sum::<f32>()
            + gaps;
        assert!(
            drawn <= room.width || actions.len() == 2,
            "{width}x{height} at {scale}: {drawn} in {}",
            room.width
        );
        let more = actions.pop_if(|action| action.label == "More");
        let menu = more.map(|more| more.menu_items).unwrap_or_default();
        (
            actions.into_iter().map(|action| action.label).collect(),
            menu.into_iter().map(|item| item.label).collect(),
            drawn > room.beside,
        )
    }

    /// Whatever the window's size and scale, the row is one line: Play first,
    /// More last, and every other control in one of them. A wide window shows
    /// them all; a narrow one gives up saving first and the watched toggle
    /// last.
    #[test]
    fn the_windows_row_never_wraps_and_never_loses_a_control() {
        let (wide, menu, _) = film_row(true, 1280.0, 720.0, 1.0, 0);
        let resume = detail_page::resume_label(522_000).en;
        let all = [resume.as_str(), "Start over", "Save", "Mark watched"];
        assert_eq!(wide, all);
        assert_eq!(menu, ["Clear progress"]);
        for (width, height) in [
            (480.0, 900.0),
            (640.0, 480.0),
            (800.0, 600.0),
            (900.0, 1600.0),
            (1024.0, 768.0),
            (1280.0, 720.0),
            (1366.0, 768.0),
            (1920.0, 1080.0),
            (3440.0, 1440.0),
        ] {
            for scale in [0.75, 1.0, 1.5, 2.0] {
                let (shown, menu, _) = film_row(true, width, height, scale, 0);
                assert_eq!(shown[0], all[0]);
                assert_eq!(shown.len() + menu.len(), all.len() + 1);
                let gone = |label: &str| !shown.iter().any(|s| s == label);
                assert!(gone("Save") || !gone("Start over"));
                assert!(gone("Start over") || !gone("Mark watched"));
                assert_eq!(
                    gone("Save"),
                    menu.iter().any(|label| label == "Save to collection")
                );
            }
        }
    }

    /// Trailers come once the server has answered, and somebody may be about
    /// to press Play. They stand right beside it, or one by one behind More,
    /// and the row stays on the side of the artwork where it is.
    #[test]
    fn trailers_that_come_late_do_not_move_play() {
        let windows = (480..=2200_u16).step_by(40).flat_map(|width| {
            let heights = (400..=1080_u16).step_by(80);
            heights.map(move |height| (f32::from(width), f32::from(height)))
        });
        for (width, height) in windows {
            for scale in [0.75, 1.0, 1.1, 1.25, 1.5, 2.0, 3.0] {
                for begun in [true, false] {
                    let row =
                        |count| film_row(begun, width, height, scale, count);
                    let (before, waiting, below) = row(0);
                    for (count, name) in [(1, "Trailer"), (3, "Trailers")] {
                        let (shown, menu, moved) = row(count);
                        let place = format!("{width}x{height} at {scale}");
                        assert_eq!(moved, below, "{place}: {shown:?}");
                        assert_eq!(shown[0], before[0]);
                        let inline = shown.iter().any(|label| label == name);
                        assert!(!inline || shown[1] == name, "{place}");
                        let behind = menu
                            .iter()
                            .filter(|label| label.starts_with("Trailer"))
                            .count();
                        assert_eq!(behind, if inline { 0 } else { count });
                        assert_eq!(
                            shown.len() + menu.len() - behind,
                            before.len() + waiting.len() + usize::from(inline)
                        );
                    }
                }
            }
        }
    }

    /// D11 on desktop: with saved progress on the server, Clear progress is in
    /// the shared action set and sends the ordinary-playback clear; without
    /// it there is nothing to clear.
    #[test]
    fn clear_progress_reaches_the_desktop_executor() {
        let media = MediaID::Movie(MovieID(Uuid::from_u128(0x77)));
        let mut p = personal::PersonalState::default();
        p.authority = Some(personal::model::Authority {
            epoch: Uuid::new_v4(),
            account_id: Uuid::new_v4(),
            server: "http://fixture.invalid".into(),
            api_identity: 1,
        });
        p.watch_context = Some(media);
        let item = personal::model::GlobalItem {
            media_id: media,
            canonical_key: "movie:fixture".into(),
            watched: false,
            completion_count: 0,
            revision: 1,
        };
        let project = |watch: &PersonalWatch| {
            detail_page::project(&DetailFacts {
                kind: DetailKind::Movie,
                playback: PlaybackFacts::NoPlayback,
                watch: Some(watch.facts),
                save: None,
                readiness: Readiness {
                    network_actions: true,
                    network_message: None,
                    substrate: true,
                },
                policy: Default::default(),
                mpv: false,
                recovery: Vec::new(),
                sections: Vec::new(),
            })
        };
        let watch = personal_watch_facts(&p, media, Some(&item), true).unwrap();
        let view = project(&watch);
        let clear = view
            .action(DetailActionKind::ClearProgress)
            .expect("Clear progress is offered");
        assert_eq!(clear.availability, Availability::Enabled);
        let targets = Targets {
            watch: Some(media),
            ..Default::default()
        };
        assert!(matches!(
            message(clear.effect, &targets, Some(&watch)),
            Some(UiMessage::Playback(PlaybackMessage::Ordinary(
                ordinary::Message::ClearProgress(cleared)
            ))) if cleared == media
        ));
        let nothing =
            personal_watch_facts(&p, media, Some(&item), false).unwrap();
        assert!(
            project(&nothing)
                .action(DetailActionKind::ClearProgress)
                .is_none()
        );
    }
}
