//! One action from the transport. Only deliberate input by an enrolled
//! viewer can replace a recovery point. The short replay clock is local.
use super::*;
use ferrex_player_playback::story::ExchangeWindow;

const NEED_LINE: &str = "Play through a line of dialogue first.";

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) window: ExchangeWindow,
    pub(super) input: Option<(u64, Instant)>,
    pub(super) seeking: Option<(EventSequence, u64, Instant)>,
    pub(super) sending: bool,
    pub(super) declined: Option<(u64, &'static str)>,
    /// A different time won't produce a missing dub or text track.
    pub(super) unavailable: Option<&'static str>,
}

impl Navigation {
    // A control press can be rejected, or a scrub abandoned. Wait for
    // completion on this decoder and the first moving, settled frame. Do
    // not label the skipped part of a fast-forward as familiar.
    pub(super) fn settled(&mut self, p: &PlayerDomainState) {
        let Some((after, before, since)) = self.seeking else {
            return;
        };
        if !p.story.enabled || since.elapsed() > Duration::from_secs(12) {
            self.seeking = None;
            return;
        }
        if let Some(s) = p.playback_snapshot()
            && !p.seeking
            && !p.dragging
            && s.is_playing()
            && !s.buffer.buffering
            && p.ordinary_seek_confirmed(s)
            && let Some(seek) = s.last_seek_completion_sequence
            && seek > after
            && s.last_position_sequence.is_some_and(|v| v > seek)
        {
            self.seeking = None;
            self.input = Some((
                before.min(s.position.as_millis() as u64),
                Instant::now(),
            ));
        }
    }

    pub(super) fn refresh(&mut self, p: &mut PlayerDomainState) {
        let position =
            p.playback_snapshot().map(|s| s.position.as_millis() as u64);
        if self.declined.is_some_and(|(at, _)| Some(at) != position) {
            self.declined = None;
        }
        p.story.exchange_blocked = if self.unavailable.is_some() {
            self.unavailable
        } else if position.and_then(|at| self.window.at(at)).is_none() {
            Some(NEED_LINE)
        } else {
            self.declined.map(|(_, why)| why)
        };
    }

    pub(super) fn miss(
        &mut self,
        p: &mut PlayerDomainState,
        reason: StoryMiss,
    ) {
        let why = match reason {
            StoryMiss::NoDialogue => {
                "No complete captioned line here. Try just after someone speaks."
            }
            StoryMiss::NoRecentLine => {
                "The last line was over 16 seconds ago. Replay just after someone speaks."
            }
            StoryMiss::AudioUnavailable => {
                "This exchange isn’t available in your current audio language."
            }
            StoryMiss::NoTextTrack
            | StoryMiss::DialogueDisabled
            | StoryMiss::SubtitleUnavailable => guidance(reason),
            StoryMiss::NoCoverage => NEED_LINE,
            _ => {
                "Couldn’t isolate this exchange. Rewind to hear it in context."
            }
        };
        if matches!(
            reason,
            StoryMiss::NoTextTrack
                | StoryMiss::DialogueDisabled
                | StoryMiss::AudioUnavailable
                | StoryMiss::SubtitleUnavailable
        ) {
            self.unavailable = Some(why);
        }
        self.declined = p
            .playback_snapshot()
            .map(|s| (s.position.as_millis() as u64, why));
        p.story.exchange_blocked = Some(why);
        p.story.status = Some(why);
    }
}

impl Visit {
    pub(super) fn input_task(&mut self) -> Option<Task<DomainMessage>> {
        let (position_ms, since) = self.navigation.input?;
        if self.navigation.sending
            || since.elapsed() < Duration::from_millis(320)
        {
            return None;
        }
        self.navigation.input = None;
        let source = self
            .source
            .as_ref()
            .filter(|s| s.enabled && s.tools && self.room.is_none())?;
        let point = StoryInput {
            file_id: self.file,
            revision: source.revision.clone(),
            position_ms,
        };
        let (connection, id) = (self.connection.clone(), self.id);
        self.navigation.sending = true;
        Some(Task::perform(
            async move {
                let _ = connection.remember_input(&point).await;
            },
            move |_| msg(id, Event::InputSaved),
        ))
    }

    pub(super) fn exchange(
        &mut self,
        state: &mut State,
    ) -> Task<DomainMessage> {
        let p = &mut state.domains.player.state;
        if !p.story.tools
            || !p.story.available
            || self.room.is_some()
            || self.active.is_some()
            || self.saving
            || p.story.busy
            || p.story.confirm_erase
            || p.story.edits.open
            || p.story.pause.confirm_earlier
            || p.story.pause.confirm_movie.is_some()
        {
            return Task::none();
        }
        if let Some(why) = p.story.disabled_reason(&Action::Exchange) {
            if p.story.open {
                p.story.status = Some(why)
            } else {
                p.show_track_notification(why.into())
            }
            return Task::none();
        }
        if !p.story.open {
            self.sample(state);
            let _ = self.action(state, Action::Open);
            if !state.domains.player.state.story.open {
                return Task::none();
            }
        }
        let p = &mut state.domains.player.state;
        self.cancel_pending_hint(&mut p.story);
        p.story.exchange = true;
        p.story.busy = true;
        p.story.status = Some("Finding the last exchange…");
        p.story.pause.recap_after_confirm = false;
        self.requested = Some((Action::Exchange, Instant::now()));
        self.prepare_exchange(p)
    }

    pub(super) fn prepare_exchange(
        &mut self,
        player: &mut PlayerDomainState,
    ) -> Task<DomainMessage> {
        let Some((Action::Exchange, since)) = &self.requested else {
            return Task::none();
        };
        let Some(point) = ReturnPoint::capture(player, self.was_paused) else {
            if since.elapsed() > WAIT_FOR_PAUSE {
                self.requested = None;
                player.story.busy = false;
                player.story.status =
                    Some("Playback hasn’t settled. Try again after pausing.");
            }
            return Task::none();
        };
        self.requested = None;
        let Some(range) = self.navigation.window.at(point.position_ms()) else {
            player.story.busy = false;
            self.navigation.miss(player, StoryMiss::NoCoverage);
            return Task::none();
        };
        let Some(source) = self.source.as_ref().filter(|s| s.tools) else {
            player.story.busy = false;
            player.story.status = Some(UNAVAILABLE);
            return Task::none();
        };
        let (audio_language, language) = point.languages();
        let request = StoryExchange {
            file_id: self.file,
            revision: source.revision.clone(),
            from_ms: range.start_ms,
            position_ms: range.end_ms,
            language,
            audio_language,
        };
        let token = Uuid::new_v4();
        let (abort, registration) = AbortHandle::new_pair();
        self.preparing = Some(Preparation { token, abort });
        let visit = self.id;
        let prepare = replay::exchange(self.connection.clone(), request, point);
        Task::perform(Abortable::new(prepare, registration), move |reply| {
            msg(visit, Event::Prepared(token, reply.unwrap_or(Err(()))))
        })
    }
}
