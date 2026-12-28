//! A story visit belongs to one ordinary file, decoder, login and grant.
//! All network completions carry the visit ID. A separate operation ID
//! invalidates an abandoned preview even if the same menu opens again.
mod edits;
mod exchange;
mod pause;
mod replay;
#[cfg(test)]
pub(crate) mod tests;

use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    domains::ui::{
        messages::UiMessage, types::ViewState,
        windows::PlayerOverlayWindowState,
    },
    remote::party::{self, StoryRoom},
    state::State,
};
use ferrex_core::{api::types::story::*, player_prelude::MediaID};
use ferrex_player_api::{
    catalog::story::StoryConnection,
    history::{HistoryError, HistoryFailure},
};
use ferrex_player_playback::{
    PlayerMessage,
    channel_mode::PlaybackContext,
    contract::{
        EventSequence, PlaybackCommand, PresenterState, SessionGeneration,
    },
    state::PlayerDomainState,
    story::{Action, Evidence, ReturnPoint},
};
use futures::future::{AbortHandle, Abortable};
use iced::{Subscription, Task};
use replay::{Active, Prepared};
use std::{
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const REPORT_EVERY: Duration = Duration::from_secs(15);
const WAIT_FOR_PAUSE: Duration = Duration::from_secs(4);
const CHOOSE_TERM: &str =
    "No clear match. Choose a word to replay earlier mentions.";
const UNAVAILABLE: &str = "Story is unavailable right now. Try again later.";
const NO_MATCH: &str =
    "No matching earlier scenes in the parts you’ve watched yet.";

fn guidance(reason: StoryMiss) -> &'static str {
    match reason {
        StoryMiss::NoCoverage => {
            "Watch part of this video or an earlier episode with Story on, then try again."
        }
        StoryMiss::NoDialogue => {
            "No readable subtitle lines in the parts you watched. Try Catch me up."
        }
        StoryMiss::NoRecentLine => {
            "Play through the end of a line, then try again within 15 seconds."
        }
        StoryMiss::AudioUnavailable => {
            "Story couldn’t match your audio language in every clip. Choose another audio track to try again."
        }
        StoryMiss::NoTextTrack => {
            "This video needs text subtitles to replay dialogue."
        }
        StoryMiss::DialogueDisabled => {
            "Your server doesn’t allow reading these subtitles."
        }
        StoryMiss::SubtitleUnavailable => {
            "No text subtitles match your language. Choose another subtitle track."
        }
        StoryMiss::NoMatch | StoryMiss::Unknown => NO_MATCH,
    }
}

#[derive(Default)]
pub(crate) struct Controller {
    // Most views have no visit. Keep its pending reads and replay state
    // out of the application state copied through playback transitions.
    visit: Option<Box<Visit>>,
    // A transient disconnect or a remote command replaces a visit without
    // necessarily replacing the ordinary decoder. Keep the first identity
    // with the playback attempt until the user opens another video.
    bound: Option<BoundSource>,
}

struct BoundSource {
    attempt: u64,
    file: Uuid,
    file_revision: String,
    revision: Option<String>,
}

impl BoundSource {
    fn matches(&self, attempt: u64, file: Uuid) -> bool {
        self.attempt == attempt && self.file == file
    }

    fn accepts(&self, source: &StorySource, changing: bool) -> bool {
        self.file_revision == source.file_revision
            && self.revision.as_ref().is_some_and(|revision| {
                *revision == source.revision
                    || changing && !self.file_revision.trim().is_empty()
            })
    }
}

impl fmt::Debug for Controller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Story").finish_non_exhaustive()
    }
}

impl Controller {
    /// Focus events bypass the ordinary update loop. Even a blur and
    /// refocus between consecutive position observations must split a span.
    pub(crate) fn focus_changed(&mut self, player: &mut PlayerDomainState) {
        if let Some(visit) = self.visit.as_mut() {
            visit.interrupt_visibility(player);
            // A passive quote shouldn't sit in a background window. Keep a
            // dismissal for the same pause and leave explicit menus alone.
            if !player.story.open && !player.story.pause.dismissed {
                visit.forget_pause(&mut player.story);
            }
        }
    }
}

struct Visit {
    id: Uuid,
    room: Option<StoryRoom>,
    attempt: u64,
    generation: SessionGeneration,
    file: Uuid,
    authority: ContentTaskAuthority,
    connection: StoryConnection,
    source: Option<StorySource>,
    evidence: Evidence,
    navigation: exchange::Navigation,
    focus_after: Option<EventSequence>,
    last_report: Instant,
    reporting: bool,
    saving: bool,
    requested_enrollment: Option<bool>,
    was_paused: bool,
    requested: Option<(Action, Instant)>,
    preparing: Option<Preparation>,
    lookup: Option<pause::Lookup>,
    invited: bool,
    suggested: bool,
    catch_up: Option<pause::CatchUp>,
    active: Option<Active>,
    continuation: Option<StoryPreview>,
    last_replay: Option<(Uuid, Instant)>,
    import: Option<edit::Save>,
}

struct Preparation {
    token: Uuid,
    abort: AbortHandle,
}

impl Drop for Preparation {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

#[derive(Clone)]
pub struct Message {
    visit: Uuid,
    event: Event,
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Story")
    }
}

#[derive(Clone)]
enum Preview {
    Ready(Arc<Prepared>),
    Empty(StoryMiss),
    Suggestions(Vec<String>),
}

#[derive(Clone)]
enum Event {
    Tick,
    InputSaved,
    Source(Result<StorySource, HistoryError>),
    Context(Uuid, Result<Arc<StoryContext>, HistoryFailure>),
    Report(String, Result<(), HistoryError>),
    Prepared(Uuid, Result<Preview, ()>),
    Threads(Uuid, Result<Vec<String>, ()>),
    Edited(Uuid, Result<edits::Outcome, &'static str>),
    Step(Uuid, Result<replay::Step, ()>),
    Guard(Uuid, bool),
    Shared(Uuid, Result<together::Shared, ()>),
}

fn msg(visit: Uuid, event: Event) -> DomainMessage {
    DomainMessage::Ui(UiMessage::Story(Message { visit, event }))
}

fn eligible(state: &State) -> Option<Uuid> {
    let p = &state.domains.player.state;
    if !matches!(state.domains.ui.state.view, ViewState::Player)
        || !state.is_authenticated
        || !state.connection.network_actions()
        || state.content_access.is_none()
        || !state.companion_api.story_supported()
        || p.playback_snapshot().is_none()
        || p.current_source.is_none()
        || p.is_resolving_stream_url
        || p.untitled.is_some()
        || p.companion_start_pending()
        || p.ordinary_recovery_pending
        || p.pending_identified_playback.is_some()
        || p.pending_channel_ticket.is_some()
        || !matches!(p.playback_context, PlaybackContext::Ordinary)
        || !matches!(
            p.current_media_id,
            Some(MediaID::Movie(_) | MediaID::Episode(_))
        )
        || (!crate::remote::standalone_output(state)
            && party::story_room(state).is_none())
        || state.playback_runtime.stop_pending
        || state.playback_runtime.dispatching.is_some()
        || !state.playback_runtime.pending.is_empty()
        || state
            .playback_runtime
            .operations
            .as_ref()
            .is_some_and(|receiver| {
                receiver.native_publication_deferred()
                    || receiver.transfer_in_progress()
            })
        || state
            .playback_runtime
            .session_projection()
            .is_some_and(|s| s.blocker.is_some())
    {
        return None;
    }
    let media = p.current_media.as_ref()?;
    (Some(media.media_id) == p.current_media_id).then_some(media.id)
}

impl Visit {
    fn attached(&self, state: &State) -> bool {
        let player = &state.domains.player.state;
        self.attempt == player.playback_attempt
            && self.generation == player.playback_generation
            && state.connection.authority() == Some(&self.authority.authority)
            && state.server_url == self.authority.server_url
            && eligible(state) == Some(self.file)
            && self.room == party::story_room(state)
    }

    fn discover(state: &State, file: Uuid) -> Option<Self> {
        let player = &state.domains.player.state;
        let authority = ContentTaskAuthority::capture(state)?;
        let connection = state
            .companion_api
            .story_connection(authority.account_id)
            .ok()?;
        Some(Self {
            id: Uuid::new_v4(),
            room: party::story_room(state),
            file,
            attempt: player.playback_attempt,
            generation: player.playback_generation,
            authority,
            connection,
            source: None,
            evidence: Evidence::default(),
            navigation: Default::default(),
            focus_after: None,
            last_report: Instant::now(),
            reporting: false,
            saving: false,
            requested_enrollment: None,
            was_paused: false,
            requested: None,
            preparing: None,
            lookup: None,
            invited: false,
            suggested: false,
            catch_up: None,
            active: None,
            continuation: None,
            last_replay: None,
            import: None,
        })
    }

    fn load_source(&self, change: Option<bool>) -> Task<DomainMessage> {
        let (connection, file, visit) =
            (self.connection.clone(), self.file, self.id);
        Task::perform(
            async move {
                if let Some(enabled) = change {
                    connection.set_enabled(enabled).await?;
                }
                // Consent changes invalidate every earlier revision.
                connection.source(file).await
            },
            move |result| msg(visit, Event::Source(result)),
        )
    }

    fn dismiss_panel(&mut self, player: &mut PlayerDomainState) {
        self.requested = None;
        self.preparing = None;
        self.catch_up = None;
        player.story.confirm_erase = false;
        player.story.pause.confirm_earlier = false;
        player.story.pause.confirm_movie = None;
        player.story.pause.recap_after_confirm = false;
        player.story.threads.clear();
        // Preserve only an unfinished draft for the same visit. In
        // particular, a saved edit's private name, selected row or alignment
        // proposal cannot follow the viewer back into the replay menu.
        let editor = &mut player.story.edits;
        let previous = std::mem::take(editor);
        if player.story.can_manage
            && (previous.marking.is_some() || !previous.draft.is_empty())
        {
            editor.marking = previous.marking;
            editor.draft = previous.draft;
            editor.additional = previous.additional;
            if previous.review.is_none() {
                editor.name = previous.name;
            }
        }
        self.import = None;
        player.story.open = false;
        player.story.exchange = false;
        player.story.busy = self.saving;
        player.story.replay = None;
        player.story.status = None;
        player.update_controls(true);
    }

    fn close(&mut self, state: &mut State) {
        let player = &mut state.domains.player.state;
        if player.story.can_manage
            && player
                .story
                .replay
                .as_ref()
                .is_some_and(|r| r.elapsed_ms > 0)
            && let Some(recent) =
                self.active.as_ref().and_then(Active::personal_replay)
        {
            self.last_replay = Some(recent);
        }
        self.dismiss_panel(player);
        if let Some(active) = self.active.take() {
            let point = active.into_point();
            if !point.restore(player) {
                player.stop_native_playback();
                state.domains.ui.state.view = ViewState::VideoError {
                    message: "Could not return to the video. Retry playback."
                        .into(),
                };
            }
            self.generation = player.playback_generation;
            if self.room.is_some() {
                party::restored_story(state);
            }
        } else if !self.was_paused
            && player.pending_eof.is_none()
            && let Some(video) = &mut player.video_opt
        {
            video.set_paused(false);
        }
    }

    fn action(
        &mut self,
        state: &mut State,
        action: Action,
    ) -> Task<DomainMessage> {
        if action == Action::Restore {
            if self.active.is_some()
                || state.domains.player.state.story.restore.is_none()
            {
                return Task::none();
            }
            if state.domains.player.state.story.open {
                self.close(state)
            }
            return crate::domains::ui::playback_ui::ordinary::finder::restore(
                state,
            );
        }
        if action == Action::Exchange {
            return self.exchange(state);
        }
        if action == Action::RewindTen {
            let surface = &state.domains.player.state.story;
            if surface.exchange
                && surface.open
                && !surface.busy
                && self.active.is_none()
            {
                self.close(state);
                return Task::done(DomainMessage::Player(
                    PlayerMessage::SeekRelative(-10.),
                ));
            }
            return Task::none();
        }
        if let Action::OnPause(token, shortcut) = action {
            return self.shortcut(state, token, shortcut);
        }
        if action == Action::Open
            && self.active.is_none()
            && self.source.as_ref().is_some_and(|s| s.enabled || s.tools)
            && !state.domains.player.state.menu_is_open()
        {
            // Observe the last confirmed playing position before pausing.
            // This may complete a line between two timer ticks.
            self.sample(state);
        }
        let p = &mut state.domains.player.state;
        if !p.story.available {
            return Task::none();
        }
        if action == Action::Open && !p.menu_is_open() {
            p.story.can_manage = self.room.is_none()
                && self.source.as_ref().is_some_and(|s| s.can_manage)
                && state.companion_api.story_management_allowed();
            let Some(snapshot) = p.playback_snapshot() else {
                p.show_track_notification(
                    "Wait for playback to settle.".into(),
                );
                return Task::none();
            };
            if p.seeking
                || p.dragging
                || snapshot.buffer.buffering
                || !p.ordinary_seek_confirmed(snapshot)
                || (self.room.is_some() && !snapshot.is_paused())
                || (!snapshot.is_playing() && !snapshot.is_paused())
                || snapshot.last_position_sequence.is_none()
            {
                p.show_track_notification(
                    "Wait for playback to settle.".into(),
                );
                return Task::none();
            }
            self.was_paused = snapshot.is_paused();
            // Preserve pagination across a return to the same spot or a
            // later one. Rewinding makes the old ceiling unsafe, even for
            // a thread whose next page had already been offered.
            let before_thread =
                self.continuation.as_ref().is_some_and(|request| {
                    snapshot.position.as_millis()
                        < u128::from(request.position_ms)
                });
            if before_thread {
                self.continuation = None;
                p.story.more = false;
            }
            if !self.was_paused
                && p.video_opt.as_mut().is_none_or(|video| {
                    video
                        .apply_command(PlaybackCommand::SetPaused(true))
                        .is_err()
                })
            {
                p.show_track_notification(
                    "Couldn’t pause the video. Pause it first, then open Story again.".into(),
                );
                return Task::none();
            }
            self.evidence.interrupt();
            // Opening the opt-in panel counts as the invitation for this
            // visit. Declining it must leave the paused picture quiet.
            if !p.story.enabled {
                self.invited = true;
            }
            p.story.open = true;
            p.story.busy = self.saving;
            p.update_controls(true);
            return Task::none();
        }
        if !p.story.open {
            return Task::none();
        }
        if action == Action::Back
            && p.story.pause.recap_after_confirm
            && self.active.is_none()
        {
            // Cancel should also be quiet if a details request is still
            // preparing, before any confirmation is visible.
            p.story.pause.dismissed = true;
            self.close(state);
            return Task::none();
        }
        if !matches!(
            action,
            Action::ConfirmEarlier
                | Action::ConfirmMovie
                | Action::Enable
                | Action::RetryContext
        ) {
            p.story.pause.recap_after_confirm = false;
        }
        if action == Action::Back {
            let bookmark = self
                .active
                .as_ref()
                .map(|a| a.bookmark(p, &self.connection, self.id));
            if !p.story.threads.is_empty() && !p.story.busy {
                p.story.threads.clear();
                p.story.status = None;
            } else if p.story.pause.confirm_earlier
                || p.story.pause.confirm_movie.is_some()
            {
                p.story.pause.confirm_earlier = false;
                p.story.pause.confirm_movie = None;
            } else if p.story.confirm_erase {
                p.story.confirm_erase = false;
            } else if self.active.is_none() && p.story.edits.open {
                self.leave_editor(&mut p.story);
            } else {
                self.close(state);
            }
            return bookmark.unwrap_or_else(Task::none);
        }
        if let Some(replay) = &mut self.active {
            if p.story.exchange && p.story.busy {
                return Task::none();
            }
            p.story.show_replay_controls(Instant::now());
            if action == Action::Captions {
                replay.toggle_captions(p);
            } else if self.room.is_none()
                && matches!(action, Action::PreviousScene | Action::NextScene)
            {
                replay.change_scene(p, action == Action::NextScene);
            } else if action == Action::Pause
                && self.room.is_none()
                && let Some(video) = &mut p.video_opt
            {
                let paused =
                    video.story_snapshot().is_some_and(|s| s.is_paused());
                video.set_paused(!paused);
            }
            return Task::none();
        }
        if self.room.is_some()
            && !matches!(action, Action::Callback | Action::Recap)
        {
            return Task::none();
        }
        if p.story.busy {
            return Task::none();
        }
        if (p.story.pause.confirm_earlier && action != Action::ConfirmEarlier)
            || (p.story.pause.confirm_movie.is_some()
                && action != Action::ConfirmMovie)
            || (action == Action::ConfirmMovie
                && p.story.pause.confirm_movie.is_none())
        {
            return Task::none();
        }
        if let Some(reason) = p.story.disabled_reason(&action) {
            p.story.status = Some(reason);
            return Task::none();
        }
        if matches!(
            action,
            Action::Earlier
                | Action::ConfirmEarlier
                | Action::Movie
                | Action::ConfirmMovie
                | Action::Enable
                | Action::Disable
                | Action::ConfirmErase
                | Action::Edit(_)
        ) && (!p.story.can_manage
            || !state.companion_api.story_management_allowed())
        {
            return Task::none();
        }
        match action {
            Action::TogglePause
                if p.story.pause.supported
                    && !p.story.confirm_erase
                    && !p.story.edits.open =>
            {
                return self.toggle_pause(state);
            }
            Action::RetryContext
                if p.story.main_panel() && p.story.pause.needs_retry() =>
            {
                self.forget_pause(&mut p.story);
                p.story.status = None;
            }
            Action::Movie
                if p.story.main_panel() && p.story.pause.offer_movie() =>
            {
                p.story.pause.confirm_movie = p.story.pause.movie_position;
                p.story.status = None;
            }
            Action::Earlier
                if p.story.main_panel() && p.story.pause.offer_earlier() =>
            {
                if p.story.pause.include_earlier {
                    self.earlier(&mut p.story, false);
                } else {
                    p.story.pause.confirm_earlier = true;
                    p.story.status = None;
                }
            }
            Action::ConfirmEarlier if p.story.pause.confirm_earlier => {
                let recap =
                    std::mem::take(&mut p.story.pause.recap_after_confirm);
                self.earlier(&mut p.story, true);
                if recap {
                    return self.action(state, Action::Recap);
                }
            }
            Action::CheckSettings if p.story.unverified => {
                p.story.busy = true;
                self.saving = true;
                return self.load_source(None);
            }
            Action::Enable if !p.story.enabled && !p.story.unverified => {
                return self.change(p, true);
            }
            Action::Disable if p.story.enabled => {
                p.story.confirm_erase = true;
                p.story.status = None;
            }
            Action::ConfirmErase if p.story.confirm_erase => {
                return self.change(p, false);
            }
            Action::Edit(action)
                if p.story.enabled && !p.story.confirm_erase =>
            {
                return self.edit(state, action);
            }
            Action::Query(query) if query.len() <= MAX_QUERY_BYTES => {
                p.story.query = query;
                p.story.status = None;
                p.story.more = false;
                self.continuation = None;
            }
            Action::Callback
            | Action::Recap
            | Action::Recent
            | Action::ConfirmMovie
            | Action::Thread
            | Action::More
            | Action::BrowseThreads
            | Action::Follow(_)
                if p.story.enabled && !p.story.confirm_erase =>
            {
                if action == Action::Recent && !p.story.pause.supported {
                    return Task::none();
                }
                if let Some(context) = &p.story.pause.context {
                    if action == Action::BrowseThreads
                        && !context.threads.phrases.is_empty()
                    {
                        p.story.threads.clone_from(&context.threads.phrases);
                        p.story.status = None;
                        return Task::none();
                    }
                    if action == Action::Callback
                        && let Some(choices) = &context.suggestions
                    {
                        p.story.threads.clone_from(&choices.phrases);
                        p.story.status = Some(CHOOSE_TERM);
                        return Task::none();
                    }
                }
                if let Action::Follow(i) = action
                    && i >= p.story.threads.len()
                {
                    return Task::none();
                }
                let browse = action == Action::BrowseThreads;
                let recent = action == Action::Recent;
                // A late hint must not move a row under the pointer while
                // the user's explicit request is being prepared.
                self.cancel_pending_hint(&mut p.story);
                p.story.pause.recap_after_confirm = false;
                self.requested = Some((action, Instant::now()));
                p.story.busy = true;
                p.story.status = Some(if self.room.is_some() {
                    "Waiting for the other screens to choose the same replay…"
                } else if p.story.pause.confirm_movie.is_some() {
                    "Making a one-time recap of the movie so far…"
                } else if recent {
                    "Preparing the last few seconds…"
                } else if browse {
                    "Looking for recurring names and phrases…"
                } else {
                    "Finding earlier scenes…"
                });
            }
            _ => {}
        }
        Task::none()
    }

    fn change(
        &mut self,
        p: &mut PlayerDomainState,
        enabled: bool,
    ) -> Task<DomainMessage> {
        self.saving = true;
        self.requested_enrollment = Some(enabled);
        self.earlier(&mut p.story, false);
        p.story.pause.report_failed = false;
        self.invited = true;
        self.source = None;
        self.evidence = Evidence::default();
        self.continuation = None;
        self.last_replay = None;
        p.story.enabled = false;
        p.story.edits = Default::default();
        self.import = None;
        p.story.more = false;
        p.story.query.clear();
        p.story.confirm_erase = false;
        p.story.busy = true;
        p.story.status = Some("Saving…");
        self.load_source(Some(enabled))
    }

    fn report(&mut self) -> Task<DomainMessage> {
        let Some(source) = self.source.as_ref().filter(|s| s.enabled) else {
            return Task::none();
        };
        let spans = self.evidence.take();
        self.last_report = Instant::now();
        if spans.is_empty() {
            return Task::none();
        }
        self.reporting = true;
        let request = StoryCoverage {
            file_id: self.file,
            revision: source.revision.clone(),
            spans,
        };
        let (connection, visit) = (self.connection.clone(), self.id);
        let revision = request.revision.clone();
        Task::perform(
            async move { connection.coverage(&request).await },
            move |result| msg(visit, Event::Report(revision.clone(), result)),
        )
    }

    fn interrupt_visibility(&mut self, player: &PlayerDomainState) {
        self.evidence.interrupt();
        self.navigation.window = Default::default();
        self.navigation.seeking = None;
        // A foreground redraw may still carry the last background sample.
        self.focus_after = player
            .playback_snapshot()
            .and_then(|s| s.last_position_sequence);
    }

    fn foreground(state: &State) -> bool {
        let player = &state.domains.player.state;
        let windows = &state.windows;
        windows.focused.is_some_and(|window| {
            player.playback_snapshot().is_some_and(|s| {
                if s.target.uses_native_presenter() {
                    windows.is_player_overlay_window(window)
                        && windows.player_overlay_state()
                            == PlayerOverlayWindowState::Active
                        && s.presenter == PresenterState::Attached
                } else {
                    windows.is_main_window(window)
                        && !matches!(
                            s.presenter,
                            PresenterState::Hidden
                                | PresenterState::Suspended
                                | PresenterState::Failed
                        )
                }
            })
        })
    }

    fn sample(&mut self, state: &State) {
        self.sample_player(
            &state.domains.player.state,
            Self::foreground(state),
        );
    }

    fn sample_player(&mut self, player: &PlayerDomainState, visible: bool) {
        let now = Instant::now();
        if !visible {
            self.interrupt_visibility(player);
        } else if !player.story.open
            && !player.seeking
            && !player.dragging
            && let Some(s) = player.playback_snapshot()
            && s.generation == self.generation
            && player.ordinary_seek_confirmed(s)
            && self.focus_after.is_none_or(|after| {
                s.last_position_sequence.is_some_and(|seq| seq > after)
            })
        {
            if player.story.tools {
                self.navigation.window.observe(s, now);
                self.navigation.settled(player);
            }
            if player.story.enabled {
                self.evidence.observe(s, now);
            }
        } else {
            self.evidence.interrupt();
        }
    }

    fn advance(&mut self, state: &mut State) -> Task<DomainMessage> {
        if self.active.is_some() || self.source.is_none() {
            return Task::none();
        }
        if state.domains.player.state.story.tools {
            state.domains.player.state.story.restore=crate::domains::ui::playback_ui::ordinary::finder::restore_label(state);
        }
        if state.domains.player.state.story.exchange {
            return self.prepare_exchange(&mut state.domains.player.state);
        }
        if let Some(task) = self.catch_up(state) {
            return task;
        }
        self.sample(state);
        if state.domains.player.state.story.tools
            && !state.domains.player.state.story.open
        {
            self.navigation.refresh(&mut state.domains.player.state);
            if let Some(task) = self.input_task() {
                return task;
            }
        }
        if !self.source.as_ref().is_some_and(|s| s.enabled) {
            if Self::foreground(state) {
                self.invitation(&mut state.domains.player.state);
            }
            return Task::none();
        }
        if self.reporting {
            return Task::none();
        }
        // A preview cannot race the final write of the current interval.
        if self.evidence.interrupted()
            || self.last_report.elapsed() >= REPORT_EVERY
        {
            let task = self.report();
            if self.reporting {
                return task;
            }
        }
        let Some((action, since)) = &self.requested else {
            if !state.domains.player.state.story.open
                && !Self::foreground(state)
            {
                return Task::none();
            }
            return self.check_pause(&mut state.domains.player.state);
        };
        let player = &mut state.domains.player.state;
        let Some(point) = ReturnPoint::capture(player, self.was_paused) else {
            if since.elapsed() > WAIT_FOR_PAUSE {
                self.requested = None;
                player.story.busy = false;
                player.story.status =
                    Some("Could not pause playback. Try again.");
            }
            return Task::none();
        };
        if let Action::Edit(command) = action {
            let start = player.story.edits.start(command);
            self.requested = None;
            let (Some(item), Some(at)) =
                (player.story.edits.selection().cloned(), start)
            else {
                player.story.busy = false;
                player.story.status = Some(UNAVAILABLE);
                return Task::none();
            };
            let token = Uuid::new_v4();
            let (abort, registration) = AbortHandle::new_pair();
            self.preparing = Some(Preparation { token, abort });
            let visit = self.id;
            let open =
                replay::full_edit(self.connection.clone(), item, at, point);
            return Task::perform(
                Abortable::new(open, registration),
                move |answer| {
                    msg(
                        visit,
                        Event::Prepared(token, answer.unwrap_or(Err(()))),
                    )
                },
            );
        }
        if action == &Action::ConfirmMovie
            && (player.story.pause.confirm_movie.take()
                != Some(point.position_ms())
                || !matches!(player.current_media_id, Some(MediaID::Movie(_))))
        {
            self.requested = None;
            player.story.status =
                Some("Your position changed. Confirm the new point to recap.");
            player.story.busy = false;
            return Task::none();
        }
        let source = self.source.as_ref().expect("checked enabled");
        let browse = action == &Action::BrowseThreads;
        let query = match action {
            Action::Thread => Some(player.story.query.trim())
                .filter(|q| !q.is_empty())
                .map(str::to_owned),
            Action::Follow(index) => player.story.threads.get(*index).cloned(),
            _ => None,
        };
        // Keep the viewer's choices in place until the selected replay
        // actually starts. A failure can be retried without browsing again.
        let (audio_language, language) = point.languages();
        let request = match action {
            Action::More => self.continuation.clone().filter(|previous| {
                previous.position_ms <= point.position_ms()
                    && previous.file_id == self.file
                    && previous.revision == source.revision
                    && previous.include_earlier
                        == player.story.pause.include_earlier
            }),
            _ => Some(StoryPreview {
                file_id: self.file,
                revision: source.revision.clone(),
                position_ms: point.position_ms(),
                include_earlier: player.story.pause.include_earlier
                    && player.story.can_manage
                    && self.room.is_none()
                    && !matches!(action, Action::Recent | Action::ConfirmMovie),
                mode: match action {
                    Action::Callback => StoryMode::Callback,
                    Action::Recap => StoryMode::Recap,
                    Action::Recent => StoryMode::Recent,
                    Action::ConfirmMovie => StoryMode::MovieSoFar,
                    _ => StoryMode::Thread,
                },
                query,
                offset: 0,
                language,
                audio_language,
            }),
        };
        self.requested = None;
        let Some(request) = request else {
            player.story.busy = false;
            player.story.status = Some(NO_MATCH);
            return Task::none();
        };
        let token = Uuid::new_v4();
        let (abort, registration) = AbortHandle::new_pair();
        self.preparing = Some(Preparation { token, abort });
        let visit = self.id;
        let connection = self.connection.clone();
        let room = self.room;
        if browse {
            return Task::perform(
                Abortable::new(
                    async move {
                        connection.threads(&request).await.map_err(|_| ())
                    },
                    registration,
                ),
                move |answer| {
                    msg(visit, Event::Threads(token, answer.unwrap_or(Err(()))))
                },
            );
        }
        Task::perform(
            Abortable::new(
                async move {
                    if let Some(room) = room {
                        replay::shared(connection, room, request, point).await
                    } else {
                        replay::prepare(connection, request, point).await
                    }
                },
                registration,
            ),
            move |answer| {
                msg(visit, Event::Prepared(token, answer.unwrap_or(Err(()))))
            },
        )
    }

    fn receive(
        &mut self,
        state: &mut State,
        event: Event,
    ) -> Task<DomainMessage> {
        if matches!(event, Event::Source(_))
            && !self.saving
            && self.room.is_none()
            && let Some(at) =
                crate::domains::ui::playback_ui::take_catch_up(state)
        {
            self.catch_up = Some(pause::CatchUp::new(at));
            let player = &mut state.domains.player.state;
            if player.track_notification.as_ref().is_some_and(|note| {
                note.message == "Checking for earlier scenes…"
            }) {
                player.track_notification = None;
            }
        }
        let p = &mut state.domains.player.state;
        match event {
            Event::Tick => return self.poll(state),
            Event::InputSaved => self.navigation.sending = false,
            Event::Context(token, result) => self.context(state, token, result),
            Event::Edited(token, reply) => {
                self.edited(&mut p.story, token, reply)
            }
            Event::Threads(token, result) => {
                if p.story.open
                    && self.room.is_none()
                    && self
                        .preparing
                        .as_ref()
                        .is_some_and(|op| op.token == token)
                {
                    self.preparing = None;
                    p.story.busy = false;
                    p.story.status = match result {
                        Ok(phrases) if phrases.is_empty() => Some(
                            "No recurring phrases yet. Try entering a name or a phrase.",
                        ),
                        Ok(phrases) => {
                            p.story.threads = phrases;
                            None
                        }
                        Err(()) => Some(UNAVAILABLE),
                    };
                }
            }
            Event::Step(token, reply) => {
                if let Some(active) = &mut self.active {
                    let continued = active.step(p, token, reply);
                    self.generation = p.playback_generation;
                    if !continued {
                        self.close(state);
                        state.domains.player.state.show_track_notification(
                            "Couldn’t continue this edit. Open it again to resume.".into()
                        );
                    }
                }
            }
            Event::Source(reply) => {
                let changing = std::mem::take(&mut self.saving);
                let requested = self.requested_enrollment.take();
                if changing {
                    state.domains.settings.story = Default::default();
                }
                p.story.busy = false;
                if let Ok(source) = reply {
                    // Only a settings change initiated here is expected to
                    // issue a new enrollment for the playing file.
                    if source.file_id != self.file
                        || requested
                            .is_some_and(|enable| enable != source.enabled)
                        || state.story.bound.as_ref().is_some_and(|bound| {
                            bound.matches(self.attempt, self.file)
                                && !bound.accepts(&source, requested.is_some())
                        })
                    {
                        self.invalidate(state);
                        return Task::none();
                    }
                    state.story.bound = Some(BoundSource {
                        attempt: self.attempt,
                        file: self.file,
                        file_revision: source.file_revision.clone(),
                        revision: Some(source.revision.clone()),
                    });
                    p.story.shared = self.room.is_some();
                    p.story.available = self
                        .room
                        .is_none_or(|room| room.ready && source.enabled);
                    p.story.can_manage = self.room.is_none()
                        && source.can_manage
                        && state.companion_api.story_management_allowed();
                    p.story.unverified = false;
                    p.story.enabled = source.enabled;
                    p.story.tools = source.tools && self.room.is_none();
                    self.navigation.unavailable = None;
                    if !source.enabled {
                        self.navigation.input = None;
                        self.navigation.seeking = None;
                    }
                    p.story.pause.supported =
                        source.pause_context && self.room.is_none();
                    p.story.pause.hidden =
                        state.domains.settings.playback.hide_story_on_pause;
                    p.story.status = None;
                    self.source = Some(source);
                    self.last_report = Instant::now();
                    if requested == Some(false) {
                        p.show_track_notification(
                            "Story is off. Only your Story data was deleted."
                                .into(),
                        );
                        if p.story.open {
                            self.close(state);
                        }
                    }
                } else if changing {
                    p.story.status = None;
                    p.story.unverified = true;
                } else if self.catch_up.take().is_some() {
                    p.show_track_notification("Story couldn’t check this video. Resume when you’re ready.".into());
                }
                // Missing SOURCE on older servers leaves all controls hidden.
            }
            Event::Report(revision, result) => {
                self.reporting = false;
                if self.source.as_ref().is_some_and(|s| s.revision == revision)
                {
                    p.story.pause.report_failed = result.is_err();
                }
                if let Err(error) = result
                    && self
                        .source
                        .as_ref()
                        .is_some_and(|s| s.revision == revision)
                    && matches!(
                        error.failure,
                        HistoryFailure::IdentityChanged
                            | HistoryFailure::AccessDenied
                            | HistoryFailure::Conflict
                            | HistoryFailure::Gone
                            | HistoryFailure::Reauthentication
                            | HistoryFailure::Missing
                    )
                {
                    self.invalidate(state);
                    return Task::none();
                }
            }
            Event::Prepared(token, result) => {
                if !p.story.open
                    || self.preparing.as_ref().map(|p| p.token) != Some(token)
                {
                    return Task::none();
                }
                self.preparing = None;
                p.story.busy = false;
                if !matches!(result, Ok(Preview::Empty(StoryMiss::NoCoverage)))
                {
                    p.story.pause.recap_after_confirm = false;
                }
                if p.story.exchange {
                    match &result {
                        Ok(Preview::Ready(_)) => {}
                        Ok(Preview::Empty(reason)) => {
                            self.navigation.miss(p, *reason);
                            return Task::none();
                        }
                        _ => {
                            p.story.status = Some(
                                "Couldn’t prepare the exchange. Try again or rewind the video.",
                            );
                            return Task::none();
                        }
                    }
                }
                match result {
                    Ok(Preview::Ready(prepared)) => {
                        if let Some(active) = Active::start(p, prepared) {
                            self.generation = p.playback_generation;
                            self.continuation = active.continuation();
                            p.story.more = self.continuation.is_some();
                            if active.confirmed_only() {
                                self.last_replay = None;
                            }
                            p.story.threads.clear();
                            self.forget_pause(&mut p.story);
                            self.active = Some(active);
                        } else if p.video_opt.is_none() {
                            state.domains.ui.state.view = ViewState::VideoError {
                                message: "Could not restore playback. Retry the video.".into(),
                            };
                        } else {
                            self.generation = p.playback_generation;
                            p.story.status = Some(UNAVAILABLE);
                            if self.room.is_some() {
                                party::restored_story(state);
                            }
                        }
                    }
                    Ok(Preview::Suggestions(phrases))
                        if self.room.is_none() =>
                    {
                        p.story.threads = phrases;
                        p.story.status = Some(CHOOSE_TERM);
                    }
                    Ok(Preview::Suggestions(_)) => {
                        p.story.status = Some(UNAVAILABLE)
                    }
                    Ok(Preview::Empty(reason)) => {
                        p.story.status = Some(if self.room.is_some() {
                            "No earlier scenes could be replayed together."
                        } else if reason == StoryMiss::NoDialogue
                            && p.story.pause.context.is_some()
                        {
                            p.story.pause.guidance()
                        } else {
                            guidance(reason)
                        })
                    }
                    Err(_) => p.story.status = Some(UNAVAILABLE),
                }
            }
            Event::Guard(token, allowed) => {
                if let Some(active) = &mut self.active
                    && active.guard(token, allowed)
                {
                    self.close(state);
                }
            }
            Event::Shared(token, result) => {
                if let Some(active) = &mut self.active
                    && !active.shared_update(token, result)
                {
                    self.close(state);
                }
            }
        }
        Task::none()
    }

    fn invalidate(&mut self, state: &mut State) {
        let requested = state.domains.player.state.story.open;
        if requested {
            self.close(state);
        }
        state.domains.player.state.story = Default::default();
        self.lookup = None;
        self.catch_up = None;
        self.source = None;
        self.evidence = Evidence::default();
        self.continuation = None;
        self.last_replay = None;
        self.import = None;
        state.story.bound = Some(BoundSource {
            attempt: self.attempt,
            file: self.file,
            file_revision: String::new(),
            revision: None,
        });
        if requested {
            state.domains.player.state.show_track_notification(
                "Story access changed. Reopen this video to check it again."
                    .into(),
            );
        }
    }

    fn poll(&mut self, state: &mut State) -> Task<DomainMessage> {
        let Some(active) = &mut self.active else {
            return Task::none();
        };
        let now = crate::remote::server_now(state);
        match active.poll(
            &mut state.domains.player.state,
            &self.connection,
            self.id,
            now,
        ) {
            Some(task) => task,
            None => {
                let controls = &state.domains.player.state.story;
                let failed = controls.exchange && controls.busy;
                self.close(state);
                if failed {
                    state.domains.player.state.show_track_notification("Captions didn’t load. Use rewind to hear the line again.".into());
                }
                Task::none()
            }
        }
    }
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    let controls = &state.domains.player.state.story;
    if controls.enabled
        || controls.tools
        || controls.open
        || state
            .story
            .visit
            .as_ref()
            .is_some_and(|v| v.catch_up.is_some())
    {
        let interval = if controls.exchange
            || (controls.shared && controls.replay.is_some())
        {
            50
        } else {
            500
        };
        iced::time::every(Duration::from_millis(interval))
            .map(|_| msg(Uuid::nil(), Event::Tick))
    } else {
        Subscription::none()
    }
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> DomainUpdateResult {
    let Some(mut visit) = state.story.visit.take() else {
        return DomainUpdateResult::task(Task::none());
    };
    let task = if (message.visit == visit.id
        || matches!(message.event, Event::Tick))
        && visit.attached(state)
        && visit.connection.current()
    {
        visit.receive(state, message.event)
    } else {
        Task::none()
    };
    state.story.visit = Some(visit);
    DomainUpdateResult::task(task)
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let mut final_report = Task::none();
    if let Some(mut visit) = state.story.visit.take() {
        if visit.attached(state) && visit.connection.current() {
            let task = visit.advance(state);
            state.story.visit = Some(visit);
            return task;
        }
        // Replacement and logout discard the handle. No old completion may
        // touch the next selection, including an identically named file.
        let p = &mut state.domains.player.state;
        let authorized = state.is_authenticated
            && state.connection.authority() == Some(&visit.authority.authority)
            && visit.connection.current();
        if p.story.open
            && p.playback_attempt == visit.attempt
            && p.playback_generation == visit.generation
        {
            if authorized
                && matches!(state.domains.ui.state.view, ViewState::Player)
            {
                visit.close(state);
            } else if visit.active.is_some() {
                p.stop_native_playback();
            }
        }
        state.domains.player.state.story = Default::default();
        if authorized {
            final_report = visit.report();
        }
    }
    if let Some(file) = eligible(state)
        && !state.story.bound.as_ref().is_some_and(|bound| {
            bound.matches(state.domains.player.state.playback_attempt, file)
                && bound.revision.is_none()
        })
        && let Some(visit) = Visit::discover(state, file)
    {
        if state.ordinary_playback.catch_up_pending() {
            state
                .domains
                .player
                .state
                .show_track_notification("Checking for earlier scenes…".into());
        }
        let discover = visit.load_source(None);
        state.story.visit = Some(Box::new(visit));
        return Task::batch([final_report, discover]);
    }
    final_report
}

/// Resolve explicit remote control on the ordinary item only. A stale
/// account can never use this path to resurrect its parked decoder.
pub(crate) fn release_for_control(state: &mut State) {
    if !state.domains.player.state.story.open {
        return;
    }
    if let Some(mut visit) = state.story.visit.take() {
        let p = &state.domains.player.state;
        if state.is_authenticated
            && visit.authority.is_current(state)
            && visit.connection.current()
            && p.playback_attempt == visit.attempt
            && p.playback_generation == visit.generation
        {
            visit.close(state);
        }
        state.story.visit = Some(visit);
    }
}

/// A closing overlay has no host to return to. Cancel Story before the
/// shell queues Stop so that ordinary exit can checkpoint the parked parent
/// and release both decoders without a late replay or a transient resume.
pub(crate) fn dismiss_for_overlay_stop(state: &mut State) {
    let player = &mut state.domains.player.state;
    if player.story.open
        && let Some(visit) = state.story.visit.as_mut()
    {
        visit.active = None;
        visit.dismiss_panel(player);
        player.story.available = false;
    }
}

/// Return and pause affect only the replay, even before the remote and
/// companion admission policies see a keyboard or controller command.
pub(crate) fn local_input(state: &State, message: &mut DomainMessage) {
    let controls = &state.domains.player.state.story;
    if !controls.open || state.playback_runtime.dispatching.is_some() {
        return;
    }
    let DomainMessage::Player(input) = message else {
        return;
    };
    if matches!(input, PlayerMessage::VideoClicked)
        && controls.replay.is_some()
        && (!controls.replay_controls_visible() || controls.shared)
    {
        *input = PlayerMessage::ShowControls;
        return;
    }
    let action = match input {
        PlayerMessage::Stop | PlayerMessage::NavigateBack => Action::Back,
        PlayerMessage::PlayPause | PlayerMessage::VideoClicked
            if controls.replay.is_some() =>
        {
            Action::Pause
        }
        PlayerMessage::ToggleSubtitles if controls.replay.is_some() => {
            Action::Captions
        }
        PlayerMessage::SeekRelative(delta)
            if *delta != 0.
                && delta.is_finite()
                && !controls.shared
                && controls.edits.clock.is_none()
                && controls
                    .replay
                    .as_ref()
                    .is_some_and(|replay| !replay.moments.is_empty()) =>
        {
            if *delta > 0. {
                Action::NextScene
            } else {
                Action::PreviousScene
            }
        }
        _ => return,
    };
    *input = PlayerMessage::Story(action);
}

/// Run before any ordinary progress, remote or queue handling. Engine
/// notifications for a replay cannot become ordinary playback messages.
pub(crate) fn intercept(
    state: &mut State,
    message: &PlayerMessage,
) -> Option<Task<DomainMessage>> {
    use PlayerMessage as M;
    // The video surface sends release after any pointer press. Only a
    // real seek drag interrupts a paused position or a details request.
    if matches!(message, M::SeekRelease) && !state.domains.player.state.dragging
    {
        return None;
    }
    let interrupted = matches!(
        message,
        M::Seek(_)
            | M::SeekTo(_)
            | M::SeekRelative(_)
            | M::SeekRelativeWithoutControls(_)
            | M::SeekBarPressed
            | M::SeekRelease
            | M::EditionSelected(_)
            | M::ChapterSelected(_)
            | M::QualitySelected(_)
            | M::SetPlaybackSpeed(_)
            | M::Pause
            | M::Play
            | M::PlayPause
            | M::VideoClicked
    );
    let manual = interrupted
        || matches!(message, M::Stop | M::NavigateBack | M::Story(_));
    if manual {
        // A pending detail action can exist even before SOURCE returns.
        let _ = crate::domains::ui::playback_ui::take_catch_up(state);
    }
    let closing_sample =
        matches!(message, M::Pause | M::PlayPause | M::VideoClicked)
            && !state.domains.player.state.story.open
            && state.story.visit.as_ref().is_some_and(|v| {
                v.active.is_none()
                    && v.attached(state)
                    && v.connection.current()
                    && v.source.as_ref().is_some_and(|s| s.enabled || s.tools)
            })
            && Visit::foreground(state);
    let seek_press = matches!(
        message,
        M::SeekBarPressed
            | M::SeekRelative(_)
            | M::SeekRelativeWithoutControls(_)
            | M::ChapterSelected(_)
    );
    let anchor = if state.playback_runtime.dispatching.is_none()
        && (seek_press
            || matches!(
                message,
                M::SetVolume(_)
                    | M::AdjustVolume(_)
                    | M::SetMuted(_)
                    | M::ToggleMute
                    | M::AudioTrackSelected(_)
                    | M::SubtitleTrackSelected(_)
                    | M::SetPlaybackSpeed(_)
            ))
        && Visit::foreground(state)
    {
        let p = &state.domains.player.state;
        p.playback_snapshot()
            .filter(|s| {
                p.story.enabled
                    && p.story.tools
                    && !p.story.open
                    && s.is_playing()
                    && !s.buffer.buffering
                    && !p.dragging
                    && !p.seeking
                    && p.ordinary_seek_confirmed(s)
                    && s.duration.is_none_or(|d| s.position < d)
            })
            .and_then(|s| {
                Some((s.last_sequence?, s.position.as_millis() as u64))
            })
    } else {
        None
    };
    let visit = state.story.visit.as_mut()?;
    if matches!(
        message,
        M::AudioTrackSelected(_)
            | M::SubtitleTrackSelected(_)
            | M::EditionSelected(_)
    ) {
        visit.navigation.unavailable = None;
        visit.navigation.declined = None;
    }
    if let Some((sequence, position)) = anchor {
        if seek_press {
            visit.navigation.seeking =
                Some((sequence, position, Instant::now()));
        } else {
            visit.navigation.seeking = None;
            visit.navigation.input = Some((position, Instant::now()));
        }
    }
    if manual {
        visit.catch_up = None;
    }
    // Only input that reaches the ordinary decoder can end its recent
    // dialogue window. A seek intercepted during a private replay never
    // moves the parent, so it must not take Replay away on return.
    if interrupted && !state.domains.player.state.story.open {
        if !matches!(
            message,
            M::Play | M::Pause | M::PlayPause | M::VideoClicked
        ) {
            visit.navigation.window = Default::default();
            visit.navigation.declined = None;
        }
        // A line can finish between the last poll and the pause click.
        // Only a confirmed playing sample can finish the interval. Never
        // infer a tail from wall time or from the eventual paused position.
        if closing_sample {
            visit.sample_player(&state.domains.player.state, true);
        }
        visit.evidence.interrupt();
        visit.forget_pause(&mut state.domains.player.state.story);
    }
    let open = state.domains.player.state.story.open;
    let active = visit.active.is_some();
    if active {
        let player = &mut state.domains.player.state;
        match message {
            M::MouseMoved(at) => {
                if player.pointer_moved(*at) {
                    player.story.show_replay_controls(Instant::now());
                }
                return Some(Task::none());
            }
            M::VideoClicked
                if !player.story.replay_controls_visible()
                    || player.story.shared =>
            {
                player.story.show_replay_controls(Instant::now());
                return Some(Task::none());
            }
            M::ShowControls
            | M::Play
            | M::Pause
            | M::SetVolume(_)
            | M::AdjustVolume(_)
            | M::SetMuted(_)
            | M::ToggleMute => {
                player.story.show_replay_controls(Instant::now());
            }
            _ => {}
        }
    }
    let action = match message {
        M::Story(action) => Some(action.clone()),
        _ if !open => return None,
        // A real parent EOF can win the race with a pause request. Leave
        // it to the ordinary queue without restarting that terminal item.
        M::PlaybackEnded {
            attempt,
            generation,
            sequence,
        } if !active
            && state.domains.player.state.admits_playback_end(
                *attempt,
                *generation,
                *sequence,
            ) =>
        {
            visit.dismiss_panel(&mut state.domains.player.state);
            return None;
        }
        M::NavigateBack | M::Stop => Some(Action::Back),
        M::PlayPause | M::VideoClicked if active => Some(Action::Pause),
        M::ToggleSubtitles if active => Some(Action::Captions),
        M::PlaybackEventsReady if active => None,
        M::Play | M::Pause if active => {
            if state.domains.player.state.story.busy {
                return Some(Task::none());
            }
            if visit.room.is_none()
                && let Some(video) = &mut state.domains.player.state.video_opt
            {
                video.set_paused(matches!(message, M::Pause));
            }
            return Some(Task::none());
        }
        // Volume and mute belong to this screen even in a watch party.
        // The ordinary handler updates the output in use and the setting
        // we will give the paused worker before resuming it.
        M::SetVolume(_)
        | M::AdjustVolume(_)
        | M::SetMuted(_)
        | M::ToggleMute => return None,
        // Replacements, shutdown, ordinary acknowledgements and presenter
        // lifecycle still belong to the shell. Snapshot reads stay parked.
        M::PlayTrailer { .. }
        | M::PlayMediaWithId(..)
        | M::PlayIdentifiedOrdinary { .. }
        | M::ContinueMediaIfCurrent { .. }
        | M::PlayChannelDirective { .. }
        | M::PlayPersonalChannelDirective { .. }
        | M::NavigateHome
        | M::StopForNavigation
        | M::ResetAfterStop
        | M::ResetAttempt(_)
        | M::OrdinaryViewingAcknowledged { .. }
        | M::RetryOrdinaryViewingObservation { .. }
        | M::CaptureNativeVideoHost(_)
        | M::NativeVideoHostCaptured { .. }
        | M::NativePresenterRefresh
        | M::NativePresenterUpdated
        | M::PlaybackEventsReady
        | M::ShowControls => return None,
        _ => return Some(Task::none()),
    };
    let mut visit = state.story.visit.take()?;
    let task = if !visit.attached(state) || !visit.connection.current() {
        Task::none()
    } else if let Some(action) = action {
        visit.action(state, action)
    } else {
        visit.poll(state)
    };
    state.story.visit = Some(visit);
    Some(task)
}
