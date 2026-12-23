//! Desktop host for the shared detail page (D10-D13, D17).
//!
//! The desktop reads its repository and watch caches into `DetailFacts`, and
//! maps the Rust-ordered actions onto its own widgets and messages. Which
//! actions exist, their labels, whether they are enabled and why not, and
//! what each one starts all come from `ferrex_presentation::detail_page`.
//! A drawn action steps its page's `DetailPage` controller when pressed
//! ([`DetailPages`]), so a press on a stale view does nothing (I2).

use crate::domains::ui::views::detail::DetailRailActivationPolicy;
use crate::{
    domains::ui::{
        channels::{ChannelsMessage, authoring::personal},
        collection_save::CollectionSaveMessage,
        messages::UiMessage,
        playback_ui::{PlaybackMessage, ordinary},
        shell_ui::UiShellMessage,
        views::detail::{DetailAction, DetailActionMenuItem},
    },
    state::State,
};
use ferrex_model::{MediaID, SeriesID};
use ferrex_presentation::Availability;
use ferrex_presentation::detail_page::{
    self, ActionGroup, ActionRole, DetailActionKind, DetailEffect,
    DetailPageView, EpisodeProgress, PlaySubject, RailActivation, RecoveryKind,
    SectionKind, WatchCommand, WatchFacts, WatchKnowledge,
};
use ferrex_presentation::play_intent::{ProgressFact, Readiness, StartRequest};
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
    /// The selected season's playback controls.
    SeasonSelector,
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
        Some(watch) => crate::domains::ui::playback_ui::start::progress_fact(
            Some(watch),
            media,
        ),
        None => ProgressFact::Unread,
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
        None => WatchKnowledge::Unavailable,
    };
    let known = matches!(knowledge, WatchKnowledge::Known { .. });
    Some(PersonalWatch {
        facts: WatchFacts {
            knowledge,
            pending: false,
            manual: manual && known,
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
            (WatchCommand::Reload, Some(media)) if watch.is_some() => {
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

/// Ids for one page's actions: the primary keeps the page's historic id.
pub(crate) struct ActionIds {
    pub(crate) primary: &'static str,
}

fn action_id(ids: &ActionIds, kind: DetailActionKind, index: usize) -> String {
    match kind {
        DetailActionKind::StartOver => format!("{}-from-start", ids.primary),
        DetailActionKind::SaveToCollection => "save-to-collection".into(),
        DetailActionKind::RetryWatch => "retry-watch".into(),
        DetailActionKind::Recovery {
            kind: RecoveryKind::Back,
        } => "back".into(),
        DetailActionKind::Recovery {
            kind: RecoveryKind::Home,
        } => "home".into(),
        _ if index == 0 => ids.primary.into(),
        other => format!("{}-{other:?}", ids.primary).to_lowercase(),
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

fn menu_item(
    action: &ferrex_presentation::detail_page::DetailAction,
    on_press: Option<UiMessage>,
) -> DetailActionMenuItem {
    match (&action.availability, on_press) {
        (Availability::Enabled, Some(message)) => {
            DetailActionMenuItem::new(action.label.en.clone(), message)
        }
        (Availability::Disabled { reason }, _) => {
            DetailActionMenuItem::disabled(
                action.label.en.clone(),
                reason.en.clone(),
            )
        }
        (Availability::Enabled, None) => {
            DetailActionMenuItem::disabled(action.label.en.clone(), "")
        }
    }
}

/// Keep the movie's ellipsis icon and the episode's text-only menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoreStyle {
    Ellipsis,
    Text,
}

/// Group personal watch actions under More and preserve the order of playback,
/// save and recovery actions. Also return the playback ids for the action context.
pub(crate) fn standard_actions(
    view: &DetailPageView,
    targets: &Targets,
    watch: Option<&PersonalWatch>,
    ids: &ActionIds,
    more_style: MoreStyle,
    more_id: &str,
    gate: Option<Gate>,
) -> (Vec<DetailAction>, Vec<String>) {
    let mut actions = Vec::new();
    let mut playback = Vec::new();
    let mut menu = Vec::new();
    for (index, action) in view.actions.iter().enumerate() {
        let on_press =
            gated(gate, action.kind, message(action.effect, targets, watch));
        // A page with a personal watch record keeps its watch actions under
        // More; a season's Retry watch state (D12) stays beside Play.
        let to_menu = action.group == ActionGroup::Watch && watch.is_some();
        if to_menu {
            menu.push(menu_item(action, on_press));
            continue;
        }
        let button =
            button(action, action_id(ids, action.kind, index), on_press);
        if action.group == ActionGroup::Playback {
            playback.push(button.id.clone());
        }
        actions.push(button);
    }
    if !menu.is_empty() {
        let more = DetailAction::menu(more_id, "More", menu);
        actions.push(if more_style == MoreStyle::Ellipsis {
            more.with_icon(Icon::Ellipsis)
        } else {
            more
        });
    }
    for action in &view.recovery {
        let on_press =
            gated(gate, action.kind, message(action.effect, targets, watch));
        actions.push(button(action, action_id(ids, action.kind, 1), on_press));
    }
    (actions, playback)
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
                policy: crate::domains::ui::playback_ui::start::RESUME_POLICY,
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
        DetailFacts, DetailKind, PlaybackFacts,
    };
    use uuid::Uuid;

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
                policy: crate::domains::ui::playback_ui::start::RESUME_POLICY,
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
