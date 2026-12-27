//! The ordinary player owns the clock. Asking what is interesting here
//! must never pause, seek, switch decoders, or start a replay on its own.
use super::*;
use ferrex_player_playback::story::{Controls, OnPause};

const SETTLE: Duration = Duration::from_millis(320);
const EXPIRE: Duration = Duration::from_secs(60);
const HELP: &str = "Story is hidden on pause. Open Story to show it again.";
const NOT_SAVED: &str =
    "Changed for now. Couldn’t save this preference on this device.";

pub(super) struct Lookup {
    request: StoryPreview,
    started: Instant,
    operation: Option<Preparation>,
}

pub(super) struct CatchUp {
    at: u64,
    since: Instant,
}

impl CatchUp {
    pub(super) fn new(at: u64) -> Self {
        Self {
            at,
            since: Instant::now(),
        }
    }
}

impl Visit {
    /// An explicit click on the details page may start a recap, but only
    /// once the ordinary decoder has acknowledged its paused resume target.
    pub(super) fn catch_up(
        &mut self,
        state: &mut State,
    ) -> Option<Task<DomainMessage>> {
        let intent = self.catch_up.as_ref()?;
        let p = &mut state.domains.player.state;
        if self.room.is_some() || p.menu_is_open() || p.pending_eof.is_some() {
            self.catch_up = None;
            return None;
        }
        // Some decoders report Playing briefly before acknowledging the
        // paused start. Explicit play/seek input cancels the intent in
        // intercept, so wait for the actual pause or the timeout here.
        if !ReturnPoint::paused(p).is_some_and(|s| {
            s.position.as_millis().abs_diff(u128::from(intent.at)) <= 1_000
        }) {
            if intent.since.elapsed() >= Duration::from_secs(10) {
                self.catch_up = None;
                p.show_track_notification(
                    "Couldn’t confirm your place. Open Story to try again."
                        .into(),
                );
            }
            return None;
        }
        self.catch_up = None;
        self.forget_pause(&mut p.story);
        let open = self.action(state, Action::Open);
        let story = &state.domains.player.state.story;
        if !story.open {
            return Some(open);
        }
        let can_confirm = story.can_manage && story.pause.supported;
        let task = if story.enabled {
            let recap = self.action(state, Action::Recap);
            Task::batch([open, recap])
        } else {
            open
        };
        state.domains.player.state.story.pause.recap_after_confirm =
            can_confirm;
        Some(task)
    }

    /// An empty details recap can take a single additional, explicit
    /// confirmation. It never treats the resume position as consent.
    fn offer_confirmation(controls: &mut Controls) {
        if !controls.pause.recap_after_confirm
            || !controls.main_panel()
            || !controls.open
            || controls.busy
            || !controls.can_manage
        {
            return;
        }
        let pause = &mut controls.pause;
        if pause
            .context
            .as_ref()
            .is_none_or(|c| c.recap != Some(StoryMiss::NoCoverage))
        {
            pause.recap_after_confirm = false;
        } else if pause.offer_movie() {
            pause.confirm_movie = pause.movie_position;
            controls.status = None;
        } else if pause.offer_earlier() && !pause.include_earlier {
            pause.confirm_earlier = true;
            controls.status = None;
        } else if pause
            .context
            .as_ref()
            .is_some_and(|c| c.earlier_unavailable)
        {
            // A retry may still find the missing episodes for this request.
            controls.status = None;
        } else {
            pause.recap_after_confirm = false;
        }
    }

    pub(super) fn cancel_pending_hint(&mut self, controls: &mut Controls) {
        if self.lookup.as_ref().is_some_and(|l| l.operation.is_some()) {
            self.forget_pause(controls);
        }
    }

    pub(super) fn forget_pause(&mut self, controls: &mut Controls) {
        self.lookup = None;
        controls.pause.clear_moment();
    }

    fn request_here(&self, p: &PlayerDomainState) -> Option<StoryPreview> {
        let source = self.source.as_ref()?;
        if !source.enabled
            || !source.pause_context
            || self.room.is_some()
            || p.pending_eof.is_some()
            || self.saving
            || (!p.story.open && (p.story.pause.hidden || p.menu_is_open()))
        {
            return None;
        }
        let observed = ReturnPoint::paused(p)?;
        let (audio_language, language) = ReturnPoint::track_languages(p);
        Some(StoryPreview {
            file_id: self.file,
            revision: source.revision.clone(),
            position_ms: observed.position.as_millis().try_into().ok()?,
            mode: StoryMode::Callback,
            query: None,
            offset: 0,
            language,
            audio_language,
            include_earlier: p.story.pause.include_earlier
                && p.story.can_manage,
        })
    }

    pub(super) fn invitation(&mut self, p: &mut PlayerDomainState) {
        let show = self.room.is_none()
            && p.story.available
            && p.story.can_manage
            && p.story.pause.supported
            && !p.story.pause.hidden
            && !p.story.unverified
            && !p.menu_is_open()
            && p.pending_eof.is_none()
            && !self.saving
            && ReturnPoint::paused(p).is_some();
        if !show {
            self.forget_pause(&mut p.story);
        } else if p.story.pause.token.is_none() && !self.invited {
            // No account write or server lookup is needed to offer Story.
            self.invited = true;
            p.story.pause.token = Some(Uuid::new_v4());
            p.story.pause.shown_at = Some(Instant::now());
        }
    }

    pub(super) fn check_pause(
        &mut self,
        p: &mut PlayerDomainState,
    ) -> Task<DomainMessage> {
        // Preserve the menu and scroll offset during explicit preparation.
        if p.story.busy
            || !p.story.threads.is_empty()
            || p.story.edits.open
            || p.story.confirm_erase
            || p.story.pause.confirm_earlier
            || p.story.pause.confirm_movie.is_some()
        {
            return Task::none();
        }
        let Some(request) = self.request_here(p) else {
            self.forget_pause(&mut p.story);
            return Task::none();
        };
        // Cancel may arrive before a direct recap even has a pause lookup.
        // Opening Story by hand still works. A seek or play clears dismissal.
        if !p.story.open && p.story.pause.dismissed && self.lookup.is_none() {
            return Task::none();
        }
        let same = self
            .lookup
            .as_ref()
            .filter(|lookup| lookup.request == request);
        // One automatic offer per visit. Stop the background reads after
        // the playhead moves on. Opening Story still runs a fresh lookup.
        if self.suggested && !p.story.open && same.is_none() {
            self.forget_pause(&mut p.story);
            return Task::none();
        }
        if let Some(existing) = same {
            if existing.operation.is_some()
                || existing.started.elapsed() < EXPIRE
            {
                return Task::none();
            }
            if !p.story.open && (p.story.pause.dismissed || !p.controls) {
                // An unattended pause shouldn't wake library disks every minute.
                p.story.pause.context = None;
                p.story.pause.shown_at = None;
                return Task::none();
            }
        }
        let show = same.and(p.story.pause.shown_at);
        let dismissed = same.is_some() && p.story.pause.dismissed;
        self.forget_pause(&mut p.story);
        let (abort, registration) = AbortHandle::new_pair();
        let token = Uuid::new_v4();
        self.lookup = Some(Lookup {
            request: request.clone(),
            started: Instant::now(),
            operation: Some(Preparation { token, abort }),
        });
        let pause = &mut p.story.pause;
        pause.loading = true;
        pause.token = Some(token);
        pause.shown_at = show;
        pause.dismissed = dismissed;
        pause.movie_position = (p.story.can_manage
            && matches!(p.current_media_id, Some(MediaID::Movie(_)))
            && request.position_ms >= 1_000)
            .then_some(request.position_ms);
        let connection = self.connection.clone();
        let visit = self.id;
        let manual = p.story.open;
        Task::perform(
            Abortable::new(
                async move {
                    if !manual {
                        tokio::time::sleep(SETTLE).await;
                    }
                    connection
                        .context(&request)
                        .await
                        .map(Arc::new)
                        .map_err(|e| e.failure)
                },
                registration,
            ),
            move |answer| {
                msg(
                    visit,
                    Event::Context(
                        token,
                        answer.unwrap_or(Err(HistoryFailure::Unavailable)),
                    ),
                )
            },
        )
    }

    pub(super) fn context(
        &mut self,
        state: &mut State,
        token: Uuid,
        result: Result<Arc<StoryContext>, HistoryFailure>,
    ) {
        let p = &mut state.domains.player.state;
        let here = self.request_here(p);
        let Some(lookup) = self.lookup.as_mut() else {
            return;
        };
        if lookup.operation.as_ref().map(|op| op.token) != Some(token)
            || p.story.pause.token != Some(token)
        {
            return;
        }
        if Some(&lookup.request) != here.as_ref() {
            self.forget_pause(&mut p.story);
            return;
        }
        lookup.operation = None;
        let pause = &mut p.story.pause;
        pause.loading = false;
        match result {
            Ok(context) if context.valid_for(&lookup.request) => {
                pause.context = Some(Box::new(Arc::unwrap_or_clone(context)));
                if !p.story.open && pause.shortcut(p.story.can_manage).is_some()
                {
                    self.suggested = true;
                    pause.shown_at.get_or_insert_with(Instant::now);
                } else {
                    pause.shown_at = None;
                }
                if p.story.status == Some(guidance(StoryMiss::NoCoverage))
                    || p.story.status == Some(guidance(StoryMiss::NoDialogue))
                {
                    p.story.status = None;
                }
                Self::offer_confirmation(&mut p.story);
            }
            Err(
                HistoryFailure::IdentityChanged
                | HistoryFailure::AccessDenied
                | HistoryFailure::Reauthentication,
            ) => self.invalidate(state),
            _ => {
                pause.failed = true;
                pause.recap_after_confirm = false;
            }
        }
    }

    pub(super) fn shortcut(
        &mut self,
        state: &mut State,
        token: Uuid,
        shortcut: OnPause,
    ) -> Task<DomainMessage> {
        let p = &state.domains.player.state;
        let pause = &p.story.pause;
        if !Self::foreground(state)
            || p.menu_is_open()
            || !p.story.available
            || self.room.is_some()
            || pause.token != Some(token)
            || !pause.visible(p.controls)
            || (p.story.enabled && pause.context.is_none())
            || ReturnPoint::paused(p).is_none()
            || (p.story.enabled
                && self.lookup.as_ref().map(|l| &l.request)
                    != self.request_here(p).as_ref())
        {
            return Task::none();
        }
        if shortcut == OnPause::ReadLine {
            if pause.follow_phrase().is_some() {
                let pause = &mut state.domains.player.state.story.pause;
                pause.line_revealed = true;
                pause.shown_at = Some(Instant::now());
            }
            return Task::none();
        }
        if shortcut == OnPause::Follow && !pause.line_revealed {
            return Task::none();
        }
        if shortcut == OnPause::Dismiss {
            state.domains.player.state.story.pause.dismissed = true;
            return Task::none();
        }
        if shortcut == OnPause::Hide {
            return self.toggle_pause(state);
        }
        let open = self.action(state, Action::Open);
        let p = &mut state.domains.player.state;
        if !p.story.open || !p.story.enabled {
            return open;
        }
        let action = match shortcut {
            OnPause::Callback => Action::Callback,
            OnPause::Earlier => Action::Earlier,
            OnPause::Movie => Action::Movie,
            OnPause::Follow => {
                let Some(phrase) = p.story.pause.follow_phrase() else {
                    return open;
                };
                p.story.threads = vec![phrase.to_owned()];
                Action::Follow(0)
            }
            _ => return open,
        };
        let next = self.action(state, action);
        let pause = &mut state.domains.player.state.story.pause;
        if shortcut == OnPause::Earlier && pause.confirm_earlier
            || shortcut == OnPause::Movie && pause.confirm_movie.is_some()
        {
            // The shortcut explicitly offers a recap. A separate confirmation
            // is still required before the scope changes or playback starts.
            pause.recap_after_confirm = true;
        }
        Task::batch([open, next])
    }

    pub(super) fn toggle_pause(
        &mut self,
        state: &mut State,
    ) -> Task<DomainMessage> {
        let hidden = !state.domains.player.state.story.pause.hidden;
        let saved = crate::domains::settings::story::set_hidden(state, hidden);
        let p = &mut state.domains.player.state;
        if p.story.open {
            p.story.status = Some(if !saved {
                NOT_SAVED
            } else if hidden {
                "Hidden on this device. Your Story history is unchanged."
            } else {
                "Story will show suggestions when you pause."
            });
        } else {
            self.forget_pause(&mut p.story);
            p.show_track_notification(
                if saved { HELP } else { NOT_SAVED }.into(),
            );
        }
        Task::none()
    }

    pub(super) fn earlier(&mut self, controls: &mut Controls, include: bool) {
        self.forget_pause(controls);
        controls.pause.include_earlier = include;
        controls.pause.confirm_earlier = false;
        controls.threads.clear();
        controls.query.clear();
        controls.more = false;
        controls.status = None;
        self.continuation = None;
    }
}
