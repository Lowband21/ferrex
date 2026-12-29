//! A viewer may flag the last offered skip that actually landed. There is
//! no background report, automatic retry or connection to watch progress.
use super::*;
use ferrex_client_core::playback::cues::{CueReport, PlaybackOffer};
use ferrex_player_playback::{
    contract::{EventSequence, PlaybackSnapshot},
    cues::Timing,
};

/// The same episode can be replanned or reviewed while it is still playing.
/// Never publish a disputed skip again in this viewing, even if a template
/// has been moved slightly and consequently has a new offer ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Disputed {
    offer: Uuid,
    theme: Option<Uuid>,
}

impl Disputed {
    fn blocks(self, offer: &PlaybackOffer) -> bool {
        self.offer == offer.id
            || offer.automatic
                && self.theme.is_some()
                && self.theme == offer.theme_id
    }
}

/// Check the entire server projection before applying local suppression.
/// A duplicate issue coalesces on the server without changing the revision.
/// Only the disputed offer is lost, leaving unrelated skips and scenes usable.
pub(super) fn admit(
    active: &Active,
    submitted: &HashSet<Disputed>,
    map: Option<PlaybackCues>,
) -> Option<PlaybackCues> {
    let mut map = map.filter(|new| {
        new.valid_for(active.key.file, Some(active.key.session))
            && active
                .map
                .as_ref()
                .is_none_or(|old| old.duration_ms == new.duration_ms)
    })?;
    map.offers
        .retain(|offer| !submitted.iter().any(|d| d.blocks(offer)));
    Some(map)
}

#[derive(Debug)]
pub(super) struct Report {
    offer: PlaybackOffer,
    revision: Uuid,
    pub(super) phase: Timing,
    request: Option<Uuid>,
}

impl Report {
    pub(super) fn landed(
        map: &PlaybackCues,
        jump: Jump,
        after: Option<EventSequence>,
        snapshot: &PlaybackSnapshot,
        submitted: &HashSet<Disputed>,
    ) -> Option<Self> {
        // An unrelated position, a replacement film or a failed command
        // cannot establish that this offer moved the decoder.
        let after = after?;
        let done = snapshot.last_seek_completion_sequence?;
        if done <= after
            || snapshot.last_position_sequence? < done
            || snapshot.last_seek_landing.is_none()
            || snapshot.last_rejected_seek.is_some_and(|n| n > after)
        {
            return None;
        }
        let offer = map.offers.iter().find(|offer| {
            offer.id == jump.id
                && offer.to_ms == jump.target_ms
                && !submitted.iter().any(|d| d.blocks(offer))
        })?;
        Some(Self {
            offer: offer.clone(),
            revision: map.revision,
            phase: Timing::Ready(Uuid::new_v4()),
            request: None,
        })
    }

    pub(super) fn close(&mut self) {
        if matches!(self.phase, Timing::Choosing(..)) {
            self.phase = Timing::Ready(Uuid::new_v4());
        }
    }

    pub(super) fn sending(&self) -> bool {
        self.phase == Timing::Sending
    }
}

/// The second click names both an issue and the particular open form. Even
/// a delayed click on the same offer after closing the form must fail.
fn select(
    ctl: &mut Controller,
    current: Key,
    input: Input,
    visible: Option<Timing>,
) -> Option<(Uuid, CueReport)> {
    let active = ctl.active.as_mut()?;
    let report = active.report.as_mut()?;
    let map = active.map.as_mut()?;
    if active.key != current
        || active.visit != input.visit
        || active.pending.is_some()
        || ctl.guard.pending()
        || visible != Some(report.phase)
        || map.revision != report.revision
        || !map.valid_for(current.file, Some(current.session))
        || !map.offers.contains(&report.offer)
    {
        return None;
    }
    let issue = match (report.phase, input.action) {
        (Timing::Ready(token), Action::WrongTiming(clicked))
            if token == clicked =>
        {
            report.phase = Timing::Choosing(Uuid::new_v4(), report.offer.kind);
            return None;
        }
        (Timing::Choosing(token, _), Action::WrongTiming(clicked))
            if token == clicked =>
        {
            report.close();
            return None;
        }
        (Timing::Choosing(token, _), Action::Report(clicked, issue))
            if token == clicked =>
        {
            issue
        }
        _ => return None,
    };
    if !ctl.submitted.insert(Disputed {
        offer: report.offer.id,
        theme: report.offer.theme_id,
    }) {
        return None;
    }
    let request = Uuid::new_v4();
    report.request = Some(request);
    report.phase = Timing::Sending;
    // The server may rotate the map even if the reply is lost. Revoke its
    // destinations now, keeping the original clock and local recovery seeks.
    map.offers.clear();
    map.scenes.clear();
    map.scene_hint = false;
    ctl.guard.cancel_automatic();
    Some((
        request,
        CueReport {
            session: current.session,
            revision: report.revision,
            offer_id: report.offer.id,
            issue,
        },
    ))
}

pub(super) fn press(
    state: &mut State,
    current: Key,
    input: Input,
) -> Task<DomainMessage> {
    if !state
        .ordinary_playback
        .scope
        .as_ref()
        .is_some_and(|s| s.is_current(state))
    {
        return Task::none();
    }
    let cues = &mut state.domains.player.state.cues;
    let ctl = &mut state.ordinary_playback.cues;
    let request = select(ctl, current, input, cues.timing);
    cues.timing = ctl
        .active
        .as_ref()
        .and_then(|a| a.report.as_ref())
        .map(|r| r.phase);
    let Some((request, body)) = request else {
        return Task::none();
    };
    cues.prompt = None;
    cues.hint = false;
    cues.scene_status = None;
    cues.scenes.clear();
    let visit = input.visit;
    let Ok(api) = capture_api(state) else {
        return acknowledge(state, visit, request, false);
    };
    Task::perform(
        async move { api.report_cue_timing(current.file, &body).await.is_ok() },
        move |sent| event(Kind::Reported(visit, request, sent)),
    )
}

fn accept(
    active: &mut Active,
    current: Key,
    visit: Uuid,
    request: Uuid,
    sent: bool,
) -> bool {
    let Some(report) = active.report.as_mut() else {
        return false;
    };
    if active.key != current
        || active.visit != visit
        || report.request != Some(request)
        || !report.sending()
        || active
            .map
            .as_ref()
            .is_none_or(|m| m.revision != report.revision)
    {
        return false;
    }
    report.request = None;
    report.phase = if sent { Timing::Sent } else { Timing::Failed };
    true
}

pub(super) fn acknowledge(
    state: &mut State,
    visit: Uuid,
    request: Uuid,
    sent: bool,
) -> Task<DomainMessage> {
    if let Some(current) = key(state)
        && let Some(active) = &mut state.ordinary_playback.cues.active
        && accept(active, current, visit, request, sent)
    {
        state.domains.player.state.cues.timing =
            active.report.as_ref().map(|r| r.phase);
        return fetch(state, Purpose::Refresh);
    }
    Task::none()
}

pub(super) fn awaiting_map(active: &Active) -> bool {
    active.report.as_ref().is_some_and(|report| {
        matches!(report.phase, Timing::Sent | Timing::Failed)
            && active.map.as_ref().is_some_and(|m| {
                m.revision == report.revision && m.offers.is_empty()
            })
    })
}

/// The old offers have already been removed. A failed, stale or unauthorized
/// read must leave them unavailable. Undo and Replay use the saved local
/// jump and remain available while the same decoder is in use.
pub(super) fn refresh(
    active: &mut Active,
    submitted: &HashSet<Disputed>,
    map: Option<PlaybackCues>,
) -> bool {
    if !awaiting_map(active) {
        return false;
    }
    let Some(map) = admit(active, submitted, map) else {
        return false;
    };
    active.visit = Uuid::new_v4();
    active.map = Some(map);
    true
}

#[cfg(test)]
mod tests {
    use super::super::tests::{advance, player};
    use super::*;
    use ferrex_client_core::playback::cues::{
        CueKind, ExtraScene, TimingIssue,
    };

    async fn issued() -> (State, Uuid) {
        let (mut state, id) = player().await;
        advance(&mut state, 1, 12_000);
        let ctl = &mut state.ordinary_playback.cues;
        let map = ctl.active.as_ref().unwrap().map.as_ref().unwrap();
        let prefs = state.domains.settings.playback.cues;
        ctl.guard.activate(map, prefs, id).unwrap();
        ctl.jump_after = Some(EventSequence::new(1));
        assert!(state.domains.player.state.cues.timing.is_none());
        (state, id)
    }

    async fn landed() -> (State, Uuid) {
        let (mut state, id) = issued().await;
        let s = state.domains.player.state.test_snapshot.as_mut().unwrap();
        s.last_seek_completion_sequence = Some(EventSequence::new(2));
        s.last_seek_landing = Some(Duration::from_millis(31_000));
        advance(&mut state, 3, 31_100);
        let controls = &state.domains.player.state.cues;
        assert!(matches!(controls.timing, Some(Timing::Ready(_))));
        assert_eq!(controls.replay, Some(id));
        assert!(state.ordinary_playback.cues.submitted.is_empty());
        (state, id)
    }

    fn phase(ctl: &Controller) -> Timing {
        ctl.active.as_ref().unwrap().report.as_ref().unwrap().phase
    }

    fn open(ctl: &mut Controller) -> (Key, Uuid, Uuid) {
        let active = ctl.active.as_ref().unwrap();
        let (key, visit) = (active.key, active.visit);
        let Timing::Ready(token) = phase(ctl) else {
            panic!("no skip")
        };
        let clicked = Input {
            visit,
            action: Action::WrongTiming(token),
        };
        assert!(
            select(ctl, key, clicked, Some(Timing::Ready(token))).is_none()
        );
        let Timing::Choosing(form, CueKind::Opening) = phase(ctl) else {
            panic!("no open form")
        };
        assert_ne!(form, token);
        assert!(ctl.submitted.is_empty());
        (key, visit, form)
    }

    #[tokio::test]
    async fn a_position_without_a_new_correlated_landing_cannot_be_reported() {
        for completed in [None, Some(1), Some(2)] {
            let (mut state, _) = issued().await;
            let s = state.domains.player.state.test_snapshot.as_mut().unwrap();
            s.last_seek_completion_sequence = completed.map(EventSequence::new);
            if completed != Some(2) {
                s.last_seek_landing = Some(Duration::from_secs(30));
            }
            advance(&mut state, 3, 30_000);
            assert!(state.domains.player.state.cues.timing.is_none());
        }
    }

    #[tokio::test]
    async fn timing_reports_require_a_new_choice_on_the_same_visible_offer() {
        let (mut state, _) = landed().await;
        let ctl = &mut state.ordinary_playback.cues;
        let ready = phase(ctl);
        let Timing::Ready(token) = ready else {
            panic!("no skip")
        };
        let active = ctl.active.as_ref().unwrap();
        let (key, visit) = (active.key, active.visit);
        let choice = |nonce| Input {
            visit,
            action: Action::Report(nonce, TimingIssue::TooEarly),
        };
        assert!(select(ctl, key, choice(token), Some(ready)).is_none());
        let (_, _, first) = open(ctl);
        let cancel = Input {
            visit,
            action: Action::WrongTiming(first),
        };
        let visible = Some(phase(ctl));
        assert!(select(ctl, key, cancel, visible).is_none());
        let (_, _, second) = open(ctl);
        let visible = Some(phase(ctl));
        assert!(select(ctl, key, choice(first), visible).is_none());
        let input = choice(second);
        assert!(select(ctl, key, input, None).is_none());
        assert!(
            select(
                ctl,
                key,
                Input {
                    visit: Uuid::new_v4(),
                    ..input
                },
                visible
            )
            .is_none()
        );
        for stale in [
            Key {
                generation: key.generation + 1,
                ..key
            },
            Key {
                attempt: key.attempt + 1,
                ..key
            },
            Key {
                delivery: Uuid::new_v4(),
                ..key
            },
            Key {
                viewing: Uuid::new_v4(),
                ..key
            },
            Key {
                session: Uuid::new_v4(),
                ..key
            },
            Key {
                file: Uuid::new_v4(),
                ..key
            },
        ] {
            assert!(select(ctl, stale, input, visible).is_none());
        }
        let map = ctl.active.as_mut().unwrap().map.as_mut().unwrap();
        let revision = map.revision;
        map.revision = Uuid::new_v4();
        assert!(select(ctl, key, input, visible).is_none());
        let map = ctl.active.as_mut().unwrap().map.as_mut().unwrap();
        map.revision = revision;
        map.offers[0].to_ms += 1;
        assert!(select(ctl, key, input, visible).is_none());
        assert!(ctl.submitted.is_empty());
    }

    #[tokio::test]
    async fn coalesced_report_keeps_other_offers_and_scenes_but_never_rearms_the_skip()
     {
        let (mut state, disputed) = landed().await;
        let ctl = &mut state.ordinary_playback.cues;
        let (key, visit, form) = open(ctl);
        let map = ctl.active.as_mut().unwrap().map.as_mut().unwrap();
        let scene = ExtraScene {
            id: Uuid::new_v4(),
            target_ms: 89_200,
            onset_ms: 90_000,
            end_ms: Some(91_000),
        };
        let credits = PlaybackOffer {
            id: Uuid::new_v4(),
            kind: CueKind::Credits,
            from_ms: 80_800,
            until_ms: 87_200,
            to_ms: scene.target_ms,
            scene: true,
            automatic: false,
            theme_id: None,
        };
        map.scenes.push(scene.clone());
        map.offers.push(credits.clone());
        let mut published = map.clone();
        assert!(published.valid_for(key.file, Some(key.session)));
        assert_eq!(published.offers[0].id, disputed);
        let input = Input {
            visit,
            action: Action::Report(form, TimingIssue::TooEarly),
        };
        let visible = Some(phase(ctl));
        let (request, _) = select(ctl, key, input, visible).unwrap();
        let active = ctl.active.as_mut().unwrap();
        assert!(accept(active, key, visit, request, true));

        // Coalescence returns the same revision. The report is acknowledged
        // and a new read restores only the independent destinations.
        assert!(refresh(active, &ctl.submitted, Some(published.clone())));
        let accepted = active.map.as_ref().unwrap();
        assert_eq!(accepted.revision, published.revision);
        assert_eq!(accepted.offers.as_slice(), std::slice::from_ref(&credits));
        assert_eq!(accepted.scenes.as_slice(), std::slice::from_ref(&scene));
        assert_ne!(active.visit, visit);

        // Later scene reads and a replan in this viewing cannot undo that
        // suppression. A genuinely new viewing starts with an empty set.
        published.revision = Uuid::new_v4();
        published.offers[0].id = Uuid::new_v4();
        published.offers[0].from_ms += 100;
        active.key.session = Uuid::new_v4();
        published.session = Some(active.key.session);
        let next =
            admit(active, &ctl.submitted, Some(published.clone())).unwrap();
        assert_eq!(next.offers, vec![credits]);
        assert_eq!(next.scenes, vec![scene]);
        assert_eq!(
            admit(active, &HashSet::new(), Some(published))
                .unwrap()
                .offers
                .len(),
            2
        );
        assert_eq!(ctl.guard.undo(disputed).unwrap().target_ms, 12_000);
    }

    #[tokio::test]
    async fn reporting_once_revokes_stale_destinations_but_preserves_recovery()
    {
        for (issue, sent) in [
            (TimingIssue::TooEarly, true),
            (TimingIssue::TooLate, false),
            (TimingIssue::MissedScene, true),
        ] {
            let (mut state, id) = landed().await;
            let ctl = &mut state.ordinary_playback.cues;
            let (key, visit, form) = open(ctl);
            let map = ctl.active.as_mut().unwrap().map.as_mut().unwrap();
            map.scenes.push(ExtraScene {
                id: Uuid::new_v4(),
                target_ms: 89_200,
                onset_ms: 90_000,
                end_ms: Some(91_000),
            });
            let old = map.clone();
            let visible = Some(phase(ctl));
            let clicked = Input {
                visit,
                action: Action::Report(form, issue),
            };
            let (request, body) = select(ctl, key, clicked, visible).unwrap();
            assert_eq!(body.session, key.session);
            assert_eq!(body.revision, old.revision);
            assert_eq!(body.offer_id, id);
            assert_eq!(body.issue, issue);
            assert_eq!(phase(ctl), Timing::Sending);
            assert!(select(ctl, key, clicked, visible).is_none());
            let active = ctl.active.as_mut().unwrap();
            let cleared = active.map.as_ref().unwrap();
            assert!(cleared.offers.is_empty() && cleared.scenes.is_empty());
            assert!(!accept(active, key, Uuid::new_v4(), request, sent));
            assert!(!accept(active, key, visit, Uuid::new_v4(), sent));
            let stale = Key {
                session: Uuid::new_v4(),
                ..key
            };
            assert!(!accept(active, stale, visit, request, sent));
            assert!(accept(active, key, visit, request, sent));
            assert!(!accept(active, key, visit, request, !sent));
            assert!(!refresh(active, &ctl.submitted, None));
            let mut stale = old.clone();
            stale.session = Some(Uuid::new_v4());
            assert!(!refresh(active, &ctl.submitted, Some(stale)));
            let mut wrong_clock = old.clone();
            wrong_clock.duration_ms += 1;
            assert!(!refresh(active, &ctl.submitted, Some(wrong_clock)));
            let mut newer = old.clone();
            newer.revision = Uuid::new_v4();
            newer.scenes.clear();
            assert!(refresh(active, &ctl.submitted, Some(newer)));
            assert!(active.map.as_ref().unwrap().offers.is_empty());
            assert_ne!(active.visit, visit);
            assert_eq!(
                phase(ctl),
                if sent { Timing::Sent } else { Timing::Failed }
            );
            assert!(select(ctl, key, clicked, visible).is_none());
            assert_eq!(ctl.submitted.len(), 1);
            assert_eq!(ctl.guard.replay(id).unwrap().target_ms, 28_500);
            ctl.guard.failed();
            assert_eq!(ctl.guard.undo(id).unwrap().target_ms, 12_000);
        }
    }
}
