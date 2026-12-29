//! Playback decisions on the decoder's presentation clock. Nothing here
//! advances a viewing or decides when the next episode should start.

pub use ferrex_api_types::types::playback::cues::{
    CUE_GUARD_MS, CueKind, CueReport, ExtraScene, PlaybackCues, PlaybackOffer,
    TimingIssue, compatible_duration,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

const CANCEL_MS: u64 = 5_000;
const CONTINUOUS_MS: u64 = 2_500;
const UNDO_MS: u64 = 10_000;

/// Automatic applies only to a verified opening, never to a scene jump.
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Hide the opening prompt and keep playback uninterrupted.
    Off,
    /// Wait for the viewer to choose each skip.
    #[default]
    Ask,
    /// Offer a countdown only after seeing the same approved theme through.
    AfterFirst,
    /// Offer a cancellable countdown at the first natural entry.
    Automatic,
}

/// Settings for one viewer. Changing these leaves the completion policy alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Treatment of opening sequences.
    pub opening: Mode,
    /// Show a manual recap prompt.
    pub recap: bool,
    /// Show a manual ending-theme prompt.
    pub ending: bool,
    /// Show manual jumps across verified credit gaps.
    pub credits: bool,
    /// Allow a label to disclose that another scene follows.
    pub hints: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            opening: Mode::Ask,
            recap: true,
            ending: true,
            credits: true,
            hints: false,
        }
    }
}

impl Preferences {
    /// Whether a verified offer of this kind may appear.
    pub fn enabled(self, kind: CueKind) -> bool {
        match kind {
            CueKind::Opening => self.opening != Mode::Off,
            CueKind::Recap => self.recap,
            CueKind::Ending => self.ending,
            CueKind::Credits => self.credits,
        }
    }

    /// Whether an unobtrusive, location-free warning can appear with the
    /// controls. A title keyword by itself can only produce this message.
    pub fn show_hint(
        self,
        map: &PlaybackCues,
        at_ms: u64,
        movie: bool,
    ) -> bool {
        if !self.hints
            || !map.scene_hint
            || !map.scenes.is_empty()
            || at_ms >= map.duration_ms
            || map.finish_at_ms.is_some_and(|finish| at_ms >= finish)
        {
            return false;
        }
        if let Some(roll) = map.first_credits_ms {
            return at_ms >= roll;
        }
        // For feature-length films with no known roll, wait until the final
        // 5% or five minutes, whichever is shorter. This is never a marker.
        const MINUTE: u64 = 60_000;
        movie
            && map.duration_ms >= 40 * MINUTE
            && map.duration_ms - at_ms <= (map.duration_ms / 20).min(5 * MINUTE)
    }

    fn automatic(self, offer: &PlaybackOffer, seen: &HashSet<Uuid>) -> bool {
        offer.kind == CueKind::Opening
            && offer.automatic
            && !offer.scene
            && match self.opening {
                Mode::Automatic => true,
                Mode::AfterFirst => {
                    offer.theme_id.is_some_and(|id| seen.contains(&id))
                }
                _ => false,
            }
    }
}

/// The transport caps bytes before deserializing. Reject the entire answer
/// on a bad interval, a duplicate ID, a stale session, or an unexpected list.
pub fn valid(
    map: &PlaybackCues,
    file: Uuid,
    session: Option<Uuid>,
    scenes: bool,
) -> bool {
    map.valid_for(file, session)
        && !session.is_some_and(|id| id.is_nil())
        && (scenes || map.scenes.is_empty())
        && !map
            .offers
            .iter()
            .any(|o| o.theme_id.is_some_and(|id| id.is_nil()))
}

/// Outside the credits, including after completion, a scene may only be
/// played privately with a verified stop. No roll means no navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneAction {
    /// Seek the current player and update the bookmark on landing.
    Navigate,
    /// Play an isolated interval and return to the previous position.
    Preview {
        /// Exclusive end of the isolated interval on the same file clock.
        end_ms: u64,
    },
}

/// Resolve an explicitly chosen scene against the confirmed main position.
/// Pass no position on a detail page. A missing result means the host cannot
/// safely present this scene from here.
pub fn scene_action(
    map: &PlaybackCues,
    position_ms: Option<u64>,
    scene: &ExtraScene,
) -> Option<SceneAction> {
    if let (Some(at), Some(roll), Some(finish)) =
        (position_ms, map.first_credits_ms, map.finish_at_ms)
        && (roll..finish).contains(&at)
    {
        Some(SceneAction::Navigate)
    } else {
        scene.end_ms.map(|end_ms| SceneAction::Preview { end_ms })
    }
}

/// Every sample is a confirmed decoder observation in the same generation.
/// The host drops all other clocks, including pending seek targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Position from the start of this cut in milliseconds.
    pub at_ms: u64,
    /// True only while visible, moving normally and eligible for automation.
    pub playing: bool,
}

/// Current skip button, with a countdown only for an armed automatic skip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prompt {
    /// Pass this ID back when activating or dismissing the button.
    pub id: Uuid,
    /// Label already filtered by the viewer's spoiler setting.
    pub label: &'static str,
    /// Whole seconds left to cancel, rounded up.
    pub countdown: Option<u64>,
}

/// Request for a single precise seek. Report its outcome on the same decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Jump {
    /// Opaque offer or destination ID used again for recovery.
    pub id: Uuid,
    /// Absolute target on the cut's presentation clock in milliseconds.
    pub target_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JumpPurpose {
    Offer,
    Scene,
    Replay,
    Undo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    jump: Jump,
    origin_ms: u64,
    purpose: JumpPurpose,
    previous_undo: Option<Undo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Undo {
    jump: Jump,
    until_ms: u64,
    replay: Option<u64>,
}

/// Side effects requested by the latest confirmed decoder observation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    /// Submit at most once, with the same generation and snapshot.
    pub automatic: Option<Jump>,
    /// Send a real checkpoint when crossing a bound finish in either direction.
    pub checkpoint: bool,
}

/// One logical viewing. The host keeps seen themes separately per account.
/// Suppression survives a new plan. A seek into a prompt may still be manual.
#[derive(Debug, Default)]
pub struct Guard {
    last: Option<Sample>,
    past_finish: Option<bool>,
    continuous_since: Option<u64>,
    entered: HashSet<Uuid>,
    dismissed: Option<Uuid>,
    automatic: Option<(Uuid, u64)>,
    exposure: Option<(Uuid, u64)>,
    pending: Option<Pending>,
    landing_ms: Option<u64>,
    undo: Option<Undo>,
}

impl Guard {
    /// A change of source, track, quality, drag or unrelated seek interrupts
    /// continuity. The first following sample can offer only a manual action.
    pub fn interrupt(&mut self) {
        self.last = None;
        self.automatic = None;
        self.exposure = None;
        self.continuous_since = None;
        self.pending = None;
        self.landing_ms = None;
        self.undo = None;
        self.dismissed = None;
    }

    /// A pause, menu or stall disarms a countdown. A stall is not a seek.
    pub fn cancel_automatic(&mut self) {
        self.automatic = None;
        self.exposure = None;
        self.continuous_since = None;
        if let Some(sample) = self.last.as_mut() {
            sample.playing = false;
        }
    }

    fn current<'a>(&self, map: &'a PlaybackCues) -> Option<&'a PlaybackOffer> {
        let at = self.last?.at_ms;
        map.offers
            .iter()
            .find(|o| (o.from_ms..o.until_ms).contains(&at))
    }

    /// The manual action available at the last observed position.
    pub fn prompt(
        &self,
        map: &PlaybackCues,
        prefs: Preferences,
    ) -> Option<Prompt> {
        let o = self.current(map)?;
        if self.pending.is_some()
            || self.dismissed == Some(o.id)
            || !prefs.enabled(o.kind)
        {
            return None;
        }
        let label = match o.kind {
            CueKind::Opening => "Skip opening",
            CueKind::Recap => "Skip recap",
            _ if o.scene && prefs.hints => "Jump to scene",
            CueKind::Credits => "Skip credits",
            CueKind::Ending => "Skip ending",
        };
        let at = self.last?.at_ms;
        Some(Prompt {
            id: o.id,
            label,
            countdown: self
                .automatic
                .filter(|(id, _)| *id == o.id)
                .map(|(_, due)| due.saturating_sub(at).div_ceil(1000)),
        })
    }

    /// Hide this occurrence until playback leaves the offer.
    pub fn dismiss(&mut self, id: Uuid, map: &PlaybackCues) {
        if self.current(map).is_some_and(|o| o.id == id) {
            self.automatic = None;
            self.dismissed = Some(id);
        }
    }

    /// Feed one new sample. Keep `seen` scoped to the same viewer and
    /// submit no samples during a pending seek until its landing is confirmed.
    pub fn observe(
        &mut self,
        map: &PlaybackCues,
        sample: Sample,
        prefs: Preferences,
        seen: &mut HashSet<Uuid>,
    ) -> Decision {
        let previous = self.last.replace(sample);
        let at = sample.at_ms;
        let mut decision = Decision::default();
        // A user seek interrupts exposure and countdowns. Only a confirmed
        // sample changes which side of the finish the viewing was on.
        if let Some(finish) = map.finish_at_ms {
            let past = at >= finish;
            decision.checkpoint =
                self.past_finish.replace(past).unwrap_or(false) != past;
        }
        if let Some(pending) = self.pending.take() {
            // This is the first confirmed position after the seek fence.
            // Even a bad landing must be reversible. Never chain a seek.
            let landing = self.landing_ms.take().unwrap_or(at);
            if pending.purpose != JumpPurpose::Undo {
                let missed = landing
                    > pending.jump.target_ms.saturating_add(CUE_GUARD_MS);
                self.undo = Some(Undo {
                    jump: Jump {
                        id: pending.jump.id,
                        target_ms: pending.origin_ms,
                    },
                    until_ms: at.saturating_add(UNDO_MS),
                    replay: missed.then_some(
                        pending.jump.target_ms.saturating_sub(1_500),
                    ),
                });
            }
            if let Some(o) = self.current(map) {
                self.entered.insert(o.id);
            }
            decision.checkpoint = true;
            return decision;
        }
        let continuous = previous.is_some_and(|p| {
            p.playing
                && sample.playing
                && p.at_ms <= at
                && at - p.at_ms <= CONTINUOUS_MS
        });
        if !continuous {
            self.continuous_since = sample.playing.then_some(at);
            self.automatic = None;
            self.exposure = None;
        }
        if self.undo.is_some_and(|u| {
            at > u.until_ms || previous.is_some_and(|p| at < p.at_ms)
        }) {
            self.undo = None;
        }
        if let Some((theme, end)) = self.exposure
            && at >= end
        {
            seen.insert(theme);
            self.exposure = None;
        }
        let Some(o) = self.current(map) else {
            self.dismissed = None;
            self.automatic = None;
            return decision;
        };
        if self.dismissed != Some(o.id) {
            self.dismissed = None;
        }
        let natural_entry =
            continuous && previous.is_some_and(|p| p.at_ms < o.from_ms);
        if self.entered.insert(o.id) && natural_entry {
            // A preceding manual jump can land just before a second
            // opening. Its Undo would cover this countdown, so never arm it.
            if self.undo.is_none()
                && prefs.automatic(o, seen)
                && o.until_ms.saturating_sub(at) > CANCEL_MS
            {
                self.automatic = Some((o.id, at + CANCEL_MS));
            }
            // A reviewer can attach the same verified theme to the hand-
            // marked example and to independent matches. Only the target
            // needs permission to skip automatically.
            if prefs.opening == Mode::AfterFirst
                && o.kind == CueKind::Opening
                && self.continuous_since.is_some_and(|start| {
                    start <= o.from_ms.saturating_sub(CUE_GUARD_MS)
                })
                && let Some(theme) = o.theme_id
            {
                self.exposure =
                    Some((theme, o.to_ms.saturating_add(CUE_GUARD_MS)));
            }
        }
        if let Some((id, due)) = self.automatic {
            if id != o.id || !prefs.automatic(o, seen) {
                self.automatic = None;
            } else if at >= due {
                decision.automatic = self.activate(map, prefs, id);
            }
        }
        decision
    }

    fn issue(&mut self, jump: Jump, purpose: JumpPurpose) -> Option<Jump> {
        if self.pending.is_some() {
            return None;
        }
        let origin_ms = self.last?.at_ms;
        self.automatic = None;
        self.exposure = None;
        let previous_undo = self.undo.take();
        self.continuous_since = None;
        self.pending = Some(Pending {
            jump,
            origin_ms,
            purpose,
            previous_undo,
        });
        self.landing_ms = None;
        Some(jump)
    }

    /// Accept a still-current button and remember the actual origin for Undo.
    pub fn activate(
        &mut self,
        map: &PlaybackCues,
        prefs: Preferences,
        id: Uuid,
    ) -> Option<Jump> {
        if self.prompt(map, prefs)?.id != id {
            return None;
        }
        let target_ms = self.current(map)?.to_ms;
        self.entered.insert(id);
        self.issue(Jump { id, target_ms }, JumpPurpose::Offer)
    }

    /// Seek to an explicit scene after [`scene_action`] returns [`SceneAction::Navigate`].
    pub fn navigate(&mut self, scene: &ExtraScene) -> Option<Jump> {
        self.issue(
            Jump {
                id: scene.id,
                target_ms: scene.target_ms,
            },
            JumpPurpose::Scene,
        )
    }

    /// Preserve the physical landing when a later position is already in
    /// the same decoder batch. The later observation owns the checkpoint.
    pub fn landed(&mut self, landing_ms: u64) {
        if self.pending.is_some() {
            self.landing_ms = Some(landing_ms);
        }
    }

    /// A failed command never retries. The same button remains available.
    pub fn failed(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.undo = pending.previous_undo;
        }
        self.landing_ms = None;
        self.automatic = None;
    }

    /// Whether a jump still needs a confirmed landing or an explicit failure.
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Which offered skip is awaiting a landing, if any. Recovery seeks reuse
    /// the same ID but must never be mistaken for another use of the offer.
    pub fn pending_offer(&self) -> Option<Jump> {
        let pending = self.pending?;
        (pending.purpose == JumpPurpose::Offer).then_some(pending.jump)
    }

    /// ID and copy for the temporary Undo button, including any late landing.
    pub fn undo_label(&self) -> Option<(Uuid, &'static str)> {
        let u = self.undo?;
        Some((
            u.jump.id,
            if u.replay.is_some() {
                "Landed late · Undo"
            } else {
                "Undo"
            },
        ))
    }

    /// Offer an earlier replay point if the decoder landed past the guard.
    pub fn replay_id(&self) -> Option<Uuid> {
        self.undo.filter(|u| u.replay.is_some()).map(|u| u.jump.id)
    }

    /// Explicit recovery after a late landing. Keep Undo bound to the
    /// original point before the skip, even after replaying the boundary.
    pub fn replay(&mut self, id: Uuid) -> Option<Jump> {
        let undo = self.undo.filter(|u| u.jump.id == id)?;
        let jump = self.issue(
            Jump {
                id,
                target_ms: undo.replay?,
            },
            JumpPurpose::Replay,
        )?;
        self.pending.as_mut()?.origin_ms = undo.jump.target_ms;
        Some(jump)
    }

    /// Return to the pre-jump position while the matching Undo is still live.
    pub fn undo(&mut self, id: Uuid) -> Option<Jump> {
        let undo = self.undo.filter(|u| u.jump.id == id)?;
        self.issue(undo.jump, JumpPurpose::Undo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> PlaybackCues {
        let opening = PlaybackOffer {
            id: Uuid::from_u128(1),
            kind: CueKind::Opening,
            from_ms: 45_800,
            until_ms: 132_200,
            to_ms: 134_200,
            scene: false,
            automatic: true,
            theme_id: Some(Uuid::from_u128(5)),
        };
        let credits = PlaybackOffer {
            id: Uuid::from_u128(2),
            kind: CueKind::Credits,
            from_ms: 6_600_800,
            until_ms: 6_897_200,
            to_ms: 6_899_200,
            scene: true,
            automatic: false,
            theme_id: None,
        };
        PlaybackCues {
            version: 1,
            file_id: Uuid::from_u128(10),
            session: Some(Uuid::from_u128(11)),
            revision: Uuid::from_u128(12),
            duration_ms: 7_200_000,
            first_credits_ms: Some(6_600_000),
            finish_at_ms: Some(7_185_000),
            last_position_ms: None,
            scene_hint: false,
            offers: vec![
                opening,
                credits.clone(),
                PlaybackOffer {
                    id: Uuid::from_u128(3),
                    from_ms: 6_930_800,
                    until_ms: 7_162_200,
                    to_ms: 7_164_200,
                    ..credits
                },
            ],
            scenes: vec![
                ExtraScene {
                    id: Uuid::from_u128(6),
                    target_ms: 6_899_200,
                    onset_ms: 6_900_000,
                    end_ms: Some(6_930_000),
                },
                ExtraScene {
                    id: Uuid::from_u128(7),
                    target_ms: 7_164_200,
                    onset_ms: 7_165_000,
                    end_ms: Some(7_185_000),
                },
            ],
        }
    }

    fn sample(at_ms: u64) -> Sample {
        Sample {
            at_ms,
            playing: true,
        }
    }

    #[test]
    fn response_requires_a_matching_plan_and_an_explicit_scene_reveal() {
        let mut m = map();
        assert!(valid(&m, m.file_id, m.session, true));
        assert!(!valid(&m, m.file_id, None, true));
        assert!(!valid(&m, m.file_id, m.session, false));
        m.scenes[0].target_ms += 1;
        assert!(!valid(&m, m.file_id, m.session, true));
    }

    #[test]
    fn keyword_only_hints_are_optional_and_never_define_a_destination() {
        let mut m = map();
        m.scene_hint = true;
        m.scenes.clear();
        m.offers.clear();
        m.first_credits_ms = None;
        m.finish_at_ms = None;
        let p = Preferences {
            hints: true,
            credits: false,
            ..Default::default()
        };
        let edge = m.duration_ms - 300_000;
        assert!(!Preferences::default().show_hint(&m, edge, true));
        assert!(!p.show_hint(&m, edge, false));
        assert!(!p.show_hint(&m, edge - 1, true));
        assert!(p.show_hint(&m, edge, true));
        let mut g = Guard::default();
        assert_eq!(
            g.observe(&m, sample(edge), p, &mut HashSet::new()),
            Decision::default()
        );
        assert!(g.prompt(&m, p).is_none());
        m.duration_ms = 2_400_000;
        assert!(!p.show_hint(&m, 2_279_999, true));
        assert!(p.show_hint(&m, 2_280_000, true));
        m.duration_ms = 1_500_000;
        assert!(!p.show_hint(&m, 1_490_000, true));
        m.first_credits_ms = Some(1_445_000);
        assert!(!p.show_hint(&m, 1_444_999, false));
        assert!(p.show_hint(&m, 1_445_000, false));
    }

    #[test]
    fn only_one_jump_across_one_roll_and_undo_preserves_the_actual_origin() {
        let m = map();
        let prefs = Preferences::default();
        let mut guard = Guard::default();
        let mut seen = HashSet::new();
        let first = &m.offers[1];
        let second = &m.offers[2];
        guard.observe(&m, sample(first.from_ms), prefs, &mut seen);
        assert_eq!(guard.prompt(&m, prefs).unwrap().label, "Skip credits");
        assert_eq!(
            guard
                .prompt(
                    &m,
                    Preferences {
                        hints: true,
                        ..prefs
                    }
                )
                .unwrap()
                .label,
            "Jump to scene"
        );
        assert!(guard.activate(&m, prefs, second.id).is_none());
        assert_eq!(
            guard.activate(&m, prefs, first.id).unwrap().target_ms,
            6_899_200
        );
        assert!(guard.activate(&m, prefs, first.id).is_none());
        assert!(guard.undo(first.id).is_none());
        let landing = guard.observe(&m, sample(6_900_200), prefs, &mut seen);
        assert!(landing.automatic.is_none() && landing.checkpoint);
        assert!(guard.prompt(&m, prefs).is_none());
        assert_eq!(guard.undo_label(), Some((first.id, "Landed late · Undo")));
        assert_eq!(guard.undo(first.id).unwrap().target_ms, first.from_ms);
        guard.observe(&m, sample(first.from_ms), prefs, &mut seen);
        assert!(guard.undo_label().is_none());
        guard.observe(&m, sample(7_150_000), prefs, &mut seen);
        assert_eq!(guard.prompt(&m, prefs).unwrap().id, second.id);
        guard.observe(&m, sample(second.until_ms), prefs, &mut seen);
        assert!(guard.prompt(&m, prefs).is_none());
        assert!(
            guard
                .observe(&m, sample(7_185_000), prefs, &mut seen)
                .checkpoint
        );
        guard.interrupt();
        assert!(
            guard
                .observe(&m, sample(7_184_999), prefs, &mut seen)
                .checkpoint
        );
    }

    #[test]
    fn a_late_physical_landing_can_be_replayed_without_losing_undo() {
        let m = map();
        let mut seen = HashSet::new();
        let p = Preferences::default();
        let mut g = Guard::default();
        let o = &m.offers[1];
        g.observe(&m, sample(o.from_ms), p, &mut seen);
        let jump = g.activate(&m, p, o.id).unwrap();
        assert_eq!(g.pending_offer(), Some(jump));
        g.landed(o.to_ms);
        g.observe(&m, sample(o.to_ms + 900), p, &mut seen);
        assert_eq!(g.pending_offer(), None);
        assert!(g.replay_id().is_none());
        g.interrupt();
        g.observe(&m, sample(o.from_ms), p, &mut seen);
        g.activate(&m, p, o.id).unwrap();
        g.landed(o.to_ms + 850);
        g.observe(&m, sample(o.to_ms + 900), p, &mut seen);
        assert_eq!(g.replay_id(), Some(o.id));
        g.replay(o.id).unwrap();
        assert_eq!(g.pending_offer(), None);
        g.failed();
        assert_eq!(g.replay_id(), Some(o.id));
        let replay = g.replay(o.id).unwrap();
        assert!(replay.target_ms < o.to_ms);
        g.observe(&m, sample(replay.target_ms), p, &mut seen);
        assert_eq!(g.undo(o.id).unwrap().target_ms, o.from_ms);
        assert_eq!(g.pending_offer(), None);
        g.failed();
        assert_eq!(g.undo(o.id).unwrap().target_ms, o.from_ms);
        g.failed();
        g.navigate(&m.scenes[0]).unwrap();
        assert_eq!(g.pending_offer(), None);
    }

    #[test]
    fn an_opening_after_a_skipped_recap_never_counts_down_under_undo() {
        let mut m = map();
        let recap = PlaybackOffer {
            id: Uuid::from_u128(16),
            kind: CueKind::Recap,
            from_ms: 1_000,
            until_ms: 42_200,
            to_ms: 44_200,
            automatic: false,
            theme_id: None,
            scene: false,
        };
        m.offers.insert(0, recap.clone());
        let p = Preferences {
            opening: Mode::Automatic,
            ..Default::default()
        };
        let mut seen = HashSet::new();
        let mut g = Guard::default();
        g.observe(&m, sample(recap.from_ms), p, &mut seen);
        g.activate(&m, p, recap.id).unwrap();
        g.observe(&m, sample(recap.to_ms), p, &mut seen);
        for t in 46..=58 {
            let decision = g.observe(&m, sample(t * 1000), p, &mut seen);
            assert!(decision.automatic.is_none());
            assert_eq!(g.prompt(&m, p).unwrap().countdown, None);
        }
        assert!(g.undo_label().is_none());
    }

    #[test]
    fn late_resume_dismissal_rewind_and_stalls_do_not_autoskip() {
        let m = map();
        let p = Preferences {
            opening: Mode::Automatic,
            ..Default::default()
        };
        let id = m.offers[0].id;
        for interrupt in 0..5 {
            let mut g = Guard::default();
            let mut seen = HashSet::new();
            if interrupt != 0 {
                g.observe(&m, sample(45_500), p, &mut seen);
            }
            g.observe(&m, sample(46_000), p, &mut seen);
            match interrupt {
                0 => {}
                1 => g.dismiss(id, &m),
                2 => g.cancel_automatic(),
                3 => {
                    g.interrupt();
                    g.observe(&m, sample(45_500), p, &mut seen);
                }
                _ => assert_eq!(g.prompt(&m, p).unwrap().countdown, Some(5)),
            }
            for t in 47..=51 {
                let jump =
                    g.observe(&m, sample(t * 1000), p, &mut seen).automatic;
                assert_eq!(jump.is_some(), interrupt == 4 && t == 51);
            }
            assert!(seen.is_empty());
        }
    }

    #[test]
    fn watch_once_needs_continuous_exposure_to_the_exact_theme() {
        let mut m = map();
        let p = Preferences {
            opening: Mode::AfterFirst,
            ..Default::default()
        };
        let mut seen = HashSet::new();
        let mut g = Guard::default();
        for t in 45..=135 {
            assert!(
                g.observe(&m, sample(t * 1000), p, &mut seen)
                    .automatic
                    .is_none()
            );
        }
        assert_eq!(seen.len(), 1);
        for (theme, expected) in [(5, true), (42, false)] {
            let mut next = Guard::default();
            m.offers[0].theme_id = Some(Uuid::from_u128(theme));
            for t in 45..=51 {
                let jump =
                    next.observe(&m, sample(t * 1000), p, &mut seen).automatic;
                assert_eq!(jump.is_some(), expected && t == 51);
            }
        }
    }

    #[test]
    fn a_reviewed_example_builds_exposure_without_permission_to_auto_skip_it() {
        let mut m = map();
        m.offers[0].automatic = false;
        let p = Preferences {
            opening: Mode::AfterFirst,
            ..Default::default()
        };
        let mut seen = HashSet::new();
        let mut example = Guard::default();
        for t in 45..=135 {
            let decision = example.observe(&m, sample(t * 1000), p, &mut seen);
            assert!(decision.automatic.is_none());
        }
        assert!(seen.contains(&m.offers[0].theme_id.unwrap()));
        for approved in [false, true] {
            m.offers[0].automatic = approved;
            let mut next = Guard::default();
            for t in 45..=51 {
                let jump =
                    next.observe(&m, sample(t * 1000), p, &mut seen).automatic;
                assert_eq!(jump.is_some(), approved && t == 51);
            }
        }
    }

    #[test]
    fn joining_late_or_hiding_the_button_never_certifies_a_theme_as_seen() {
        let m = map();
        for (mode, start) in [(Mode::AfterFirst, 45_500), (Mode::Off, 45_000)] {
            let mut seen = HashSet::new();
            let mut guard = Guard::default();
            let prefs = Preferences {
                opening: mode,
                ..Default::default()
            };
            guard.observe(&m, sample(start), prefs, &mut seen);
            for at in 46..=136 {
                guard.observe(&m, sample(at * 1000), prefs, &mut seen);
            }
            assert!(seen.is_empty());
        }
    }

    #[test]
    fn on_demand_previews_require_a_stop_and_never_replace_a_pending_bookmark()
    {
        let m = map();
        let mut scene = m.scenes[1].clone();
        for at in [None, Some(100_000), m.finish_at_ms] {
            assert_eq!(
                scene_action(&m, at, &scene),
                Some(SceneAction::Preview { end_ms: 7_185_000 })
            );
        }
        scene.end_ms = None;
        assert_eq!(scene_action(&m, None, &scene), None);
        assert_eq!(
            scene_action(&m, Some(7_150_000), &scene),
            Some(SceneAction::Navigate)
        );
    }
}
