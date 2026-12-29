use super::*;

fn none() -> DomainUpdateResult {
    DomainUpdateResult::task(Task::none())
}

fn dispatch(result: DomainUpdateResult) -> Task<DomainMessage> {
    Task::batch(
        std::iter::once(result.task).chain(
            result
                .events
                .into_iter()
                .map(|event| Task::done(DomainMessage::Event(event))),
        ),
    )
}

impl Ending {
    pub(super) fn new(
        state: &State,
        key: Key,
        authority: ContentTaskAuthority,
        pictures: Vec<Moment>,
        stop: bool,
        now: Instant,
    ) -> Self {
        let previous = Title::capture(state, key, pictures);
        Self {
            last: None,
            refresh: None,
            revised_order: None,
            id: Uuid::new_v4(),
            authority,
            selected: previous.pictures.len().saturating_sub(1),
            previous,
            next: None,
            unknown: false,
            auto: !stop
                && super::super::update::navigator(state)
                    .auto_advance_enabled(),
            phase: Phase::Choices,
            since: now,
            reveal: now,
            touched: now,
            focus: Action::Done,
            bound: key.attempt,
            successor: None,
            frozen: None,
            clip: None,
            clip_since: now,
            error: None,
            closed: false,
        }
    }

    pub(super) fn owns(&self, state: &State) -> bool {
        let p = &state.domains.player.state;
        if !self.authority.is_current(state)
            || !output_is_local(state)
            || p.untitled.is_some()
            || !matches!(p.playback_context, PlaybackContext::Ordinary)
            || !matches!(
                state.domains.ui.state.view,
                ViewState::Player
                    | ViewState::LoadingVideo { .. }
                    | ViewState::VideoError { .. }
            )
        {
            return false;
        }
        if let Some(playing) = self.successor {
            return Some(playing) == Key::current(state);
        }
        if self.phase == Phase::Opening {
            // An identified continuation may release the ended delivery
            // before installing its own. No other selection owns this pair.
            return p.current_media_id.is_none()
                || p.current_media_id == Some(self.previous.key.media)
                || p.current_media_id
                    == self.next.as_ref().map(|n| MediaID::Episode(n.id));
        }
        p.playback_attempt == self.bound
            && (p.current_media_id.is_none()
                || Some(self.previous.key) == Key::current(state))
    }

    pub(super) fn single(&self) -> bool {
        self.next.is_none() && !self.unknown
    }

    pub(super) fn preparing(&self) -> bool {
        matches!(self.phase, Phase::Opening | Phase::Checking)
    }

    pub(super) fn dim_at(&self) -> Duration {
        if self.single() && self.phase == Phase::Choices {
            Duration::from_millis(8500)
        } else {
            Duration::from_secs(14)
        }
    }

    pub(super) fn asleep(&self, now: Instant) -> bool {
        self.clip.is_none()
            && !self.preparing()
            && now.saturating_duration_since(self.touched) >= self.dim_at()
    }

    pub(super) fn picture(&self) -> Option<&Moment> {
        self.previous.pictures.get(self.selected)
    }

    pub(super) fn has_replay(&self) -> bool {
        !self.unknown
            && self.picture().is_some()
            && self.previous.file.is_some()
    }

    pub(super) fn act_msg(&self, action: Action) -> DomainMessage {
        msg(self.id, Event::Act(action))
    }

    fn show(&mut self, phase: Phase, focus: Action, at: Instant) {
        if phase != Phase::Checking {
            self.refresh = None;
        }
        self.phase = phase;
        self.since = at;
        self.reveal = at;
        self.touched = at;
        self.focus = focus;
    }

    /// A failed series read can be retried by the library. An incomplete
    /// file-specific order also needs a fresh answer for that same file.
    /// This read never replaces the playing source or starts a delivery.
    fn retry(&mut self, state: &mut State, now: Instant) -> DomainUpdateResult {
        self.auto = false;
        let MediaID::Episode(episode) = self.previous.key.media else {
            return none();
        };
        series::retry_ending(state, episode);
        self.show(Phase::Checking, Action::Waiting, now);
        self.reveal = now.checked_sub(TRANSITION).unwrap_or(now);
        if self.check(state) != Following::Unknown {
            return self.resolve(state, now);
        }
        let Some(file) = self.previous.file else {
            return none();
        };
        if super::super::update::episode_sequence(state).is_none()
            || !state.connection.network_actions()
        {
            return none();
        }
        let api = state.api_service.clone();
        let scope = self.id;
        let id = Uuid::new_v4();
        self.refresh = Some(id);
        DomainUpdateResult::task(Task::perform(
            async move {
                use zeroize::Zeroize;
                let mut ticket = tokio::time::timeout(
                    series::END_WAIT,
                    api.fetch_playback_ticket(&file.to_string()),
                )
                .await
                .ok()?
                .ok()?;
                ticket.access_token.zeroize();
                ticket.episode_sequence.map(std::sync::Arc::new)
            },
            move |reply| msg(scope, Event::Order(id, reply)),
        ))
    }

    pub(super) fn refreshed(
        &mut self,
        request: Uuid,
        order: Option<EpisodeOrder>,
    ) {
        if self.phase == Phase::Checking && self.refresh == Some(request) {
            self.refresh = None;
            if let Some(order) = order {
                self.revised_order = Some(order);
            }
        }
    }

    pub(super) fn resolve(
        &mut self,
        state: &mut State,
        now: Instant,
    ) -> DomainUpdateResult {
        let waiting = self.phase == Phase::Checking;
        let visible = self.unknown && self.reveal <= now;
        let initial = self.since;
        let neighbor = self.check(state);
        self.unknown = neighbor == Following::Unknown;
        match neighbor {
            Following::Episode { id, wait } => {
                self.auto &= !wait;
                self.next =
                    Some(Next::capture(state, id, self.previous.episode));
                if self.auto {
                    return self.open(state, initial);
                }
                self.show(Phase::Choices, Action::Forward, now);
            }
            Following::Unknown => {
                self.show(Phase::Checking, Action::Waiting, now);
                if let MediaID::Episode(id) = self.previous.key.media {
                    series::retry_ending(state, id);
                }
            }
            Following::Standalone | Following::Last => {
                self.last = (neighbor == Following::Last)
                    .then(|| order::last_label(state, self.previous.key.media));
                self.show(Phase::Choices, Action::Done, now);
            }
        }
        self.reveal = initial + if self.single() { QUIET } else { BLACK };
        if visible {
            self.reveal = now.checked_sub(TRANSITION).unwrap_or(now);
        } else if waiting {
            self.reveal = self.reveal.min(now);
        }
        self.touched = self.reveal;
        none()
    }

    fn open(&mut self, state: &mut State, now: Instant) -> DomainUpdateResult {
        let Some(next) = &self.next else {
            return none();
        };
        let media_id = MediaID::Episode(next.id);
        let attempt = state.domains.player.state.playback_attempt;
        self.error = None;
        self.show(Phase::Opening, Action::Waiting, now);
        // Only a fresh autoplay handoff gets the second of black. Once
        // the viewer has chosen Play the existing pair stays in place.
        self.reveal = if self.auto {
            now + BLACK
        } else {
            now.checked_sub(TRANSITION).unwrap_or(now)
        };
        self.touched = now;
        let message = if Key::current(state) == Some(self.previous.key) {
            PlaybackMessage::ContinueMedia { media_id, attempt }
        } else {
            PlaybackMessage::PlayMediaWithId(media_id)
        };
        playback_ui::update_playback_ui(state, message)
    }

    /// Cancel both the pending network admission and any decoder already
    /// loading. Its queued completions all carry the old playback attempt.
    fn stay(&mut self, state: &mut State, now: Instant) -> Task<DomainMessage> {
        let mut task = Task::none();
        self.auto = false;
        self.error = None;
        if self.phase == Phase::Opening {
            playback_ui::intent::back(state);
            playback_ui::ordinary::cancel_pending(state);
            if let Some(next) = &self.next {
                crate::remote::cancel_series_continuation(
                    state,
                    MediaID::Episode(next.id),
                );
            }
            let attempt = state.domains.player.state.playback_attempt;
            task = dispatch(super::super::update::update_player(
                state,
                PlayerMessage::ResetAttempt(attempt),
            ));
            self.bound = state.domains.player.state.playback_attempt;
            state.domains.ui.state.view = ViewState::Player;
        }
        self.show(Phase::Choices, Action::Forward, now);
        self.reveal = now.checked_sub(TRANSITION).unwrap_or(now);
        task
    }

    fn done(&mut self, state: &mut State, now: Instant) -> DomainUpdateResult {
        self.close_clip(state);
        self.closed = true;
        state.cut.action_focus = None;
        state.cut.watch = None;
        let local = crate::remote::local_start(state);
        if self.successor.is_some() {
            // Exit the current, paused episode through its normal checkpoint.
            let mut result = super::super::update::update_player(
                state,
                PlayerMessage::NavigateBack,
            );
            result.task = Task::batch([local, result.task]);
            return result;
        }
        let cancel = if self.preparing() {
            self.stay(state, now)
        } else {
            Task::none()
        };
        let attempt = state.domains.player.state.playback_attempt;
        let mut result = super::super::update::update_player(
            state,
            PlayerMessage::ResetAttempt(attempt),
        );
        result.task = Task::batch([local, cancel, result.task]).chain(
            Task::done(DomainMessage::Ui(
                PlaybackMessage::NavigateAfterPlayback {
                    attempt,
                    home: false,
                }
                .into(),
            )),
        );
        result
    }

    fn start_clip(
        &mut self,
        state: &State,
        now: Instant,
    ) -> Task<DomainMessage> {
        let (Some(moment), Some(file)) = (self.picture(), self.previous.file)
        else {
            return Task::none();
        };
        if !state.connection.network_actions()
            || !crate::remote::standalone_output(state)
        {
            self.error = Some("Replay unavailable");
            return Task::none();
        }
        let (start, length) = (moment.start, moment.length());
        let id = Uuid::new_v4();
        let scope = self.id;
        let tracks = self.previous.tracks.clone();
        let api = state.api_service.clone();
        self.focus = Action::Replay;
        self.error = None;
        self.clip = Some(Clip::Preparing(id));
        self.clip_since = now;
        Task::perform(
            async move {
                tokio::time::timeout(
                    Duration::from_secs(10),
                    Excerpt::prepare(api, file, start, length, tracks),
                )
                .await
                .ok()
                .flatten()
                .map(Box::new)
            },
            move |source| msg(scope, Event::Prepared(id, source)),
        )
    }

    pub(super) fn prepared(
        &mut self,
        state: &mut State,
        id: Uuid,
        source: Option<Box<Excerpt>>,
        now: Instant,
    ) {
        if !matches!(self.clip, Some(Clip::Preparing(token)) if token == id) {
            return;
        }
        self.clip_since = now;
        self.clip = source
            .filter(|_| {
                crate::remote::standalone_output(state)
                    && state.connection.network_actions()
            })
            .and_then(|source| source.play(&mut state.domains.player.state))
            .map(Clip::Playing);
        if self.clip.is_none() {
            self.error = Some("Replay unavailable");
            self.touched = now;
        }
    }

    pub(super) fn close_clip(&mut self, state: &mut State) {
        let Some(Clip::Playing(active)) = self.clip.take() else {
            return;
        };
        if !self.authority.is_current(state) || !state.is_authenticated {
            active.discard(&mut state.domains.player.state);
            return;
        }
        if !active.restore(&mut state.domains.player.state) {
            // A renderer that failed to reattach has no live Resume target.
            // Retain the confirmed position, never the child's clock.
            self.previous.file = None;
            if self.successor.is_some() {
                self.phase = Phase::Interrupted;
                self.focus = Action::Forward;
                self.error = Some(
                    "Playback was interrupted. Resume to reopen this episode.",
                );
            } else {
                self.phase = Phase::Choices;
                self.focus = if self.next.is_some() {
                    Action::Forward
                } else {
                    Action::Done
                };
                self.error = Some("Replay unavailable");
            }
        }
    }

    fn poll_clip(&mut self, state: &mut State, now: Instant) {
        let Some(Clip::Playing(active)) = &self.clip else {
            return;
        };
        let Some(snapshot) = active.snapshot(&state.domains.player.state)
        else {
            self.closed = true;
            return;
        };
        let failed = snapshot.presenter
            == ferrex_player_playback::contract::PresenterState::Failed;
        if !failed && snapshot.is_paused() && active.paused_by_viewer() {
            self.clip_since = now;
            return;
        }
        let complete = !failed
            && snapshot.state == PlaybackState::Ended
            && snapshot.end_reason == Some(EndReason::Eof)
            && snapshot.last_position_sequence.is_some()
            && self.picture().is_some_and(|m| {
                m.length().saturating_sub(snapshot.position)
                    <= Duration::from_millis(500)
            });
        if failed
            || matches!(
                snapshot.state,
                PlaybackState::Terminated
                    | PlaybackState::Failed
                    | PlaybackState::Stopping
                    | PlaybackState::Ended
            )
            || now.duration_since(self.clip_since) > Duration::from_secs(20)
        {
            self.close_clip(state);
            if !complete && self.error.is_none() {
                self.error = Some("Replay unavailable");
            }
            self.touched = now;
        }
    }

    pub(super) fn advance(
        &mut self,
        state: &mut State,
        now: Instant,
    ) -> Task<DomainMessage> {
        if self.clip.is_some() {
            self.poll_clip(state, now);
            return Task::none();
        }
        let p = &mut state.domains.player.state;
        match self.phase {
            Phase::Checking => {
                if self.check(state) != Following::Unknown {
                    return dispatch(self.resolve(state, now));
                }
                if now.duration_since(self.since) >= series::END_WAIT
                    || self.refresh.is_none()
                        && matches!(self.previous.key.media, MediaID::Episode(id)
                        if series::status_of_episode(state, id) == series::SeriesStatus::Failed)
                {
                    self.auto = false;
                    self.show(Phase::Choices, Action::Forward, now);
                }
            }
            Phase::Opening => {
                if let Some(next) = &self.next
                    && p.current_media_id == Some(MediaID::Episode(next.id))
                    && p.video_opt
                        .as_ref()
                        .is_none_or(|video| video.started_for_cut())
                    && p.playback_snapshot().is_some_and(|s| {
                        s.generation == p.playback_generation
                            && (s.is_playing() || s.is_paused())
                    })
                {
                    self.error = None;
                    if p.playback_snapshot().is_some_and(|s| s.is_playing()) {
                        p.controls = false;
                    }
                    self.successor = Key::current(state);
                    self.show(Phase::Linked, Action::Forward, now);
                    if !self.auto {
                        self.since = now.checked_sub(OFFER).unwrap_or(now);
                    }
                    if let Some(next) = &mut self.next
                        && next.number.is_none()
                    {
                        *next = Next::capture(
                            state,
                            next.id,
                            self.previous.episode,
                        );
                    }
                    return Task::none();
                }
                // The ordinary writer retains an uncertain delivery and owns
                // its Retry action. Never drop it just because opening is slow.
                if state.ordinary_playback.retry_available() {
                    self.error = Some("Playback needs attention");
                    return Task::none();
                }
                if state.ordinary_playback.error.is_some()
                    || matches!(
                        state.domains.ui.state.view,
                        ViewState::VideoError { .. }
                    )
                    || (now.duration_since(self.since)
                        > Duration::from_secs(30)
                        && !state.ordinary_playback.starting()
                        && !p.is_loading_video
                        && !p.is_resolving_stream_url)
                {
                    let task = self.stay(state, now);
                    self.error = Some("Couldn’t open the next episode");
                    return task;
                }
                self.error = None;
            }
            Phase::Freezing => {
                if let Some(s) =
                    ferrex_player_playback::story::ReturnPoint::paused(p)
                {
                    let ticket = tag();
                    let at = s.position;
                    let requested = p
                        .video_opt
                        .as_mut()
                        .is_some_and(|v| v.request_cut_frame(ticket));
                    self.frozen = Some(Frozen {
                        file: p
                            .current_media
                            .as_ref()
                            .filter(|f| Some(f.media_id) == p.current_media_id)
                            .map(|f| f.id),
                        at,
                        ticket,
                        requested,
                        settled: false,
                        image: None,
                    });
                    self.show(Phase::Held, Action::Forward, now);
                    p.controls = false;
                } else if now.duration_since(self.since)
                    > Duration::from_secs(3)
                {
                    self.show(Phase::Linked, Action::Forward, now);
                    p.show_track_notification(
                        "Couldn’t hold this frame".into(),
                    );
                }
            }
            Phase::Held => {
                if let Some(frozen) = &mut self.frozen {
                    if p.playback_snapshot().is_none_or(|s| {
                        !s.is_paused() || s.position != frozen.at
                    }) {
                        self.frozen = None;
                        self.show(Phase::Linked, Action::Forward, now);
                        return Task::none();
                    }
                    if let Some(video) = &mut p.video_opt {
                        if let Some(frame) = video.take_cut_frame()
                            && frame.0 == frozen.ticket
                        {
                            frozen.image = moments::still(frame);
                            if !frozen.settled {
                                self.since = now;
                                self.reveal = now;
                            }
                            frozen.settled = true;
                        }
                        if now.duration_since(self.since)
                            > Duration::from_millis(200)
                        {
                            frozen.settled = true;
                        }
                        if !frozen.requested && !frozen.settled {
                            frozen.requested =
                                video.request_cut_frame(frozen.ticket);
                        }
                    }
                }
            }
            Phase::Releasing
                if now.duration_since(self.since) >= TRANSITION =>
            {
                return dispatch(self.resume(state, now));
            }
            _ => {}
        }
        Task::none()
    }

    fn resume(
        &mut self,
        state: &mut State,
        now: Instant,
    ) -> DomainUpdateResult {
        self.frozen = None;
        self.show(Phase::Linked, Action::Forward, now);
        // The transient offer belongs only to the original handoff.
        self.since = now.checked_sub(OFFER).unwrap_or(now);
        super::super::update::update_player(state, PlayerMessage::Play)
    }

    fn cycle_focus(&mut self, reverse: bool) {
        let mut choices = Vec::with_capacity(3);
        if self.single() && self.phase == Phase::Choices {
            if self.has_replay() {
                choices.push(Action::Look);
            }
            choices.extend([Action::Done, Action::Again]);
        } else {
            if self.has_replay() {
                choices.push(Action::Replay);
            }
            if self.preparing() {
                choices.push(Action::Stay);
            } else if self.phase != Phase::Looking {
                choices.push(Action::Forward);
            }
            choices.push(Action::Done);
        }
        if reverse {
            choices.reverse();
        }
        let index = choices
            .iter()
            .position(|&a| a == self.focus)
            .map_or(0, |i| (i + 1) % choices.len());
        self.focus = choices[index];
    }

    pub(super) fn act(
        &mut self,
        state: &mut State,
        action: Action,
        now: Instant,
    ) -> DomainUpdateResult {
        if state.domains.player.state.cues.replaying {
            return none();
        }
        if self.clip.is_some() {
            if action == Action::Activate
                && let Some(Clip::Playing(active)) = &mut self.clip
            {
                active.toggle_pause(&mut state.domains.player.state);
            } else if matches!(action, Action::Back | Action::Done) {
                self.close_clip(state);
                self.touched = now;
            }
            return none();
        }
        if action == Action::Back {
            if self.phase == Phase::Looking {
                self.show(Phase::Choices, Action::Done, now);
                return none();
            }
            return self.done(state, now);
        }
        if self.phase == Phase::Linked {
            if action != Action::Return || !controls_available(state) {
                return none();
            }
            self.selected = self.previous.pictures.len().saturating_sub(1);
            self.show(Phase::Freezing, Action::Forward, now);
            state.cut.action_focus = None;
            if let Some(watch) = &mut state.cut.watch {
                watch.reel.interrupt();
            }
            if state
                .domains
                .player
                .state
                .playback_snapshot()
                .is_some_and(|s| {
                    s.is_paused() && s.first_playing_position.is_some()
                })
            {
                return none();
            }
            return super::super::update::update_player(
                state,
                PlayerMessage::Pause,
            );
        }
        if matches!(self.phase, Phase::Releasing | Phase::Freezing) {
            return none();
        }
        let wake_only = self.asleep(now) || now < self.reveal;
        self.touched = now;
        if wake_only {
            self.reveal = now;
            if self.preparing() && action == Action::Wake {
                return DomainUpdateResult::task(self.stay(state, now));
            }
            // Left is already a deliberate choice to look back. An unseen
            // default button, on the other hand, must never be activated.
            if action != Action::Left {
                return none();
            }
        }
        if action == Action::Wake {
            return none();
        }
        if matches!(action, Action::Tab | Action::BackTab) {
            self.cycle_focus(action == Action::BackTab);
            return none();
        }
        let action = if action == Action::Activate {
            self.focus
        } else {
            action
        };
        if action == Action::Done {
            return self.done(state, now);
        }
        let mut task = Task::none();
        if self.preparing() {
            if action == Action::Up
                || (action == Action::Left
                    && (self.focus == Action::Done || !self.has_replay()))
            {
                self.focus = Action::Stay;
                return none();
            }
            if action == Action::Right {
                self.focus = Action::Done;
                return none();
            }
            if action == Action::Down {
                self.focus = Action::Waiting;
                return none();
            }
            if !matches!(
                action,
                Action::Stay | Action::Replay | Action::Earlier | Action::Left
            ) {
                return none();
            }
            task = self.stay(state, now);
        }
        match action {
            Action::Again if self.single() => {
                self.closed = true;
                return playback_ui::update_playback_ui(
                    state,
                    PlaybackMessage::PlayMediaWithIdFromStart(
                        self.previous.key.media,
                    ),
                );
            }
            Action::Forward if self.phase == Phase::Interrupted => {
                let (Some(key), Some(frozen)) =
                    (self.successor, self.frozen.as_ref())
                else {
                    return none();
                };
                let Some(file) = frozen.file else {
                    self.error = Some("Reopen the episode from its details.");
                    return none();
                };
                // This is the frame the viewer just chose. A saved point
                // on the same episode may be several heartbeats older.
                self.closed = true;
                return playback_ui::update::launch_at(
                    state,
                    key.media,
                    frozen.at.as_secs_f32(),
                    playback_ui::Point::HeldFrame(file),
                );
            }
            Action::Forward if self.phase == Phase::Held => {
                let reduced =
                    state.domains.settings.display.reduce_poster_motion;
                if reduced
                    || !self.has_replay()
                    || self.frozen.as_ref().is_none_or(|f| f.image.is_none())
                {
                    return self.resume(state, now);
                }
                self.show(Phase::Releasing, Action::Forward, now);
            }
            Action::Forward if self.unknown => return self.retry(state, now),
            Action::Forward if self.next.is_some() => {
                return self.open(state, now);
            }
            Action::Look if self.single() && self.has_replay() => {
                self.show(Phase::Looking, Action::Replay, now);
            }
            Action::Replay if self.has_replay() => {
                task = Task::batch([task, self.start_clip(state, now)]);
            }
            Action::Earlier if self.has_replay() => {
                self.selected = self.selected.saturating_sub(1);
                self.focus = Action::Replay;
            }
            Action::Later => {
                if self.selected + 1 < self.previous.pictures.len() {
                    self.selected += 1;
                    self.focus = Action::Replay;
                }
            }
            Action::Left if self.single() && self.phase == Phase::Choices => {
                if self.focus == Action::Again {
                    self.focus = Action::Done;
                } else if self.has_replay() {
                    self.show(Phase::Looking, Action::Replay, now);
                }
            }
            Action::Right if self.single() && self.phase == Phase::Choices => {
                self.focus = if self.focus == Action::Look {
                    Action::Done
                } else {
                    Action::Again
                };
            }
            Action::Left if !self.has_replay() => self.focus = Action::Done,
            Action::Left if self.has_replay() => {
                if self.focus == Action::Replay {
                    self.selected = self.selected.saturating_sub(1);
                }
                self.focus = Action::Replay;
            }
            Action::Right => {
                if self.focus == Action::Replay
                    && self.selected + 1 < self.previous.pictures.len()
                {
                    self.selected += 1;
                } else if self.phase != Phase::Looking {
                    self.focus = Action::Forward;
                }
            }
            Action::Up
                if self.single()
                    && self.phase == Phase::Choices
                    && self.has_replay() =>
            {
                self.focus = Action::Look
            }
            Action::Up => self.focus = Action::Done,
            Action::Down if self.single() && self.phase == Phase::Choices => {
                self.focus = Action::Done
            }
            Action::Down if self.phase == Phase::Looking => {
                self.focus = Action::Replay
            }
            Action::Down if !self.single() => self.focus = Action::Forward,
            _ => {}
        }
        DomainUpdateResult::task(task)
    }
}
