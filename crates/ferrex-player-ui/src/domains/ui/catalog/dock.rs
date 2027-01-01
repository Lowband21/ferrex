//! A listening session owns its queue independently of the current tab.
//! Keep the browser on its existing cursor and release only the presentation
//! layer. The audio device, lease and progress writer remain under the player.
use super::super::shell_ui::navigation;
use super::*;
use iced::{
    Element, Length,
    widget::{button, column, container, row, text},
};

impl Controller {
    pub(super) fn output(&self) -> Option<&Surface> {
        self.listening.as_ref().or(self.surface.as_ref())
    }

    pub(super) fn output_mut(&mut self) -> Option<&mut Surface> {
        self.listening.as_mut().or(self.surface.as_mut())
    }
}

pub(crate) fn minimized(state: &State) -> bool {
    state.catalog.docked && state.catalog.listening.is_some() && plays(state)
}

fn recording(state: &State) -> bool {
    state
        .catalog
        .pending
        .as_ref()
        .and_then(|p| p.active.as_ref())
        .is_some_and(|p| !p.playback.video)
        && state.catalog.output().is_some_and(|s| {
            s.current(state)
                && s.selected().is_some_and(|f| f.family == "music")
        })
}

/// Give the player an independent cursor. Browsing, scrolling or opening a
/// credit must never replace the queue's cursor or its delivery authority.
fn fork(
    source: &mut Surface,
    detail: CatalogDetail,
    playing: bool,
) -> Option<Surface> {
    let mut output = Surface::new(
        source.authority.clone(),
        source.connection.clone(),
        source.grant.clone(),
    );
    let CatalogTarget { library, item } = detail.summary.target.clone();
    output.session = Some(source.session()?.clone());
    output.folders =
        vec![source.folders.iter().find(|f| f.id == library)?.clone()];
    output.audio_kbps = source.audio_kbps;
    output.controls.resume_queue = source.controls.resume_queue;
    output.playlist_output = source.playlist_output;
    if let Some(path) = detail.summary.cover_path.as_ref()
        && let Some(handle) = source.covers.get(path)
    {
        output.covers.insert(path.clone(), handle.clone());
    }
    output.detail = Some(detail);
    for route in [
        CatalogRoute::Titles {
            library: library.clone(),
        },
        CatalogRoute::Detail {
            library: library.clone(),
            item: item.clone(),
        },
    ] {
        output.nav.push(output.nav.visit().serial, route)?;
    }
    if playing {
        output.nav.push(
            output.nav.visit().serial,
            CatalogRoute::Playing { library, item },
        )?;
        source.nav.back(source.nav.visit().serial)?;
    }
    output.sequence = std::mem::take(&mut source.sequence);
    source.sequence.gain = output.sequence.gain;
    source.sequence.spectrum = output.sequence.spectrum;
    source.last_check = Instant::now();
    Some(output)
}

pub(crate) fn minimize_audio(state: &mut State) -> Option<Task<DomainMessage>> {
    if !recording(state) {
        return None;
    }
    Some(minimize(state).task)
}

pub(crate) fn background_video(state: &mut State) -> bool {
    if !plays(state) || state.catalog.downloads.reader.is_some() {
        return true;
    }
    // Use the same presentation separation as the music bar. The video,
    // subtitles, grant and progress writer stay on the original attempt.
    if state.catalog.listening.is_none() {
        let Some(output) = state.catalog.surface.as_mut().and_then(detach)
        else {
            return false;
        };
        state.catalog.listening = Some(output);
    }
    state.catalog.docked = true;
    true
}

pub(crate) fn restore_video(state: &mut State) {
    if plays(state) {
        state.catalog.docked = false;
    }
}

fn detach(source: &mut Surface) -> Option<Surface> {
    if !matches!(source.nav.visit().route, CatalogRoute::Playing { .. }) {
        return None;
    }
    let detail = source.detail.clone()?;
    fork(source, detail, true)
}

/// Open an occurrence without visiting its details. Start from the same
/// server-authorized detail and part probe as an automatic transition.
pub(super) fn listen(
    s: &mut Surface,
    target: CatalogTarget,
    launch: OpenPlayback,
) -> Option<Task<DomainMessage>> {
    let session = s.session()?.clone();
    s.busy = true;
    s.reviewing = false;
    s.notice = None;
    s.nav.refresh();
    let visit = s.token();
    Some(Task::perform(
        prepare_next(
            session,
            s.connection.clone(),
            target,
            s.sequence.spectrum,
            s.sequence.lineup.publication(),
            s.audio_kbps,
            false,
        ),
        move |answer| {
            msg(Message::Listen(visit, launch == OpenPlayback::Play, answer))
        },
    ))
}

pub(super) fn admit(
    state: &mut State,
    replay: bool,
    input: Option<Arc<Continuation>>,
) -> DomainUpdateResult {
    let free = playback::can_start(state);
    let Some(source) = state.catalog.surface.as_mut() else {
        return none();
    };
    source.busy = false;
    let Some(input) = input else {
        source.notice = Some(
            "Could not open this track. Check access and file availability."
                .into(),
        );
        return none();
    };
    let target = &input.detail.summary.target;
    if !free
        || source
            .sequence
            .lineup
            .current()
            .is_some_and(|slot| slot.title.target != *target)
    {
        source.notice =
            Some("Playback changed. Select the track again.".into());
        return none();
    }
    let Some(mut output) = fork(source, input.detail.clone(), false) else {
        return none();
    };
    let video = input.prepared.playback.video;
    output.replay = replay && !video;
    state.catalog.listening = Some(output);
    state.catalog.docked = !video;
    let result = playback::start(state, Some(input.prepared.clone()));
    if state.catalog.pending.is_none() {
        state.catalog.docked = false;
        if let Some(output) = state.catalog.listening.take()
            && let Some(source) = state.catalog.surface.as_mut()
        {
            source.notice = output.notice;
            source.sequence = output.sequence;
        }
    }
    result
}

pub(super) fn minimize(state: &mut State) -> DomainUpdateResult {
    if minimized(state)
        || !recording(state)
        || !matches!(state.domains.ui.state.view, ViewState::Player)
    {
        return none();
    }
    if state.catalog.listening.is_none() {
        let Some(output) = state.catalog.surface.as_mut().and_then(detach)
        else {
            return none();
        };
        state.catalog.listening = Some(output);
    }
    state.catalog.docked = true;
    let art = artwork::output(state);
    done(Task::batch([navigation::hide_listening(state), art]))
}

/// Keep unsubmitted forms and unrelated libraries intact behind the player.
pub(super) fn can_explore(state: &State, library: &str) -> bool {
    !state.catalog.docked
        && !state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::Player)
        && active(state).is_some_and(|s| {
            s.browser.enabled
                && !s.occupied()
                && !s.editor.visible
                && !s.lists.visible
                && !s.room_controls
                && !s.transfer.visible
                && s.selected()
                    .is_some_and(|l| l.id == library && l.family == "music")
        })
}

/// Expand a credit on the browser's stack while the detached queue keeps
/// its own item, device, attempt and history writer.
pub(super) fn explore(
    state: &mut State,
    target: CatalogTarget,
) -> DomainUpdateResult {
    if !can_explore(state, &target.library) || !recording(state) {
        return none();
    }
    let Some(d) = state.catalog.output().and_then(|s| s.detail.as_ref()) else {
        return none();
    };
    let confirmed = d.summary.target.library == target.library
        && d.summary.kind == "music.recording"
        && d.overview.as_ref().is_some_and(|guide| {
            guide.parents.iter().any(|t| {
                CatalogTarget::from(t.target) == target
                    && t.available
                    && matches!(
                        t.kind.as_str(),
                        "music.release" | "music.artist"
                    )
            })
        });
    if !confirmed {
        return none();
    }
    let mut result = minimize(state);
    if visible(state)
        && let Some(s) = state.catalog.surface.as_mut()
        && s.selected().is_some_and(|l| l.id == target.library)
        && !s
            .detail
            .as_ref()
            .is_some_and(|d| d.summary.target == target)
        && let Some(task) = s.visit(CatalogRoute::Detail {
            library: target.library,
            item: target.item,
        })
    {
        result.task = Task::batch([result.task, task]);
    }
    result
}

pub(super) fn expand(state: &mut State) -> DomainUpdateResult {
    if minimized(state)
        && recording(state)
        && state.domains.player.state.video_opt.is_some()
    {
        state.catalog.docked = false;
        navigation::show_listening(state);
    }
    none()
}

pub(crate) fn bar<'a>(
    state: &'a State,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    if !minimized(state) || !recording(state) {
        return base;
    }
    let Some(s) = state.catalog.listening.as_ref() else {
        return base;
    };
    let Some(d) = s.detail.as_ref() else {
        return base;
    };
    if !state.interface_mode.is_tenfoot() {
        let strip = sequence::strip(state, s, d);
        return column![container(base).height(Length::Fill), strip]
            .height(Length::Fill)
            .into();
    }
    let send = |control| msg(Message::Transport(s.token(), control));
    let playing = state
        .domains
        .player
        .state
        .playback_snapshot()
        .is_some_and(|v| v.is_playing());
    let mut actions = row![].spacing(8);
    if let Some(cover) = d
        .summary
        .cover_path
        .as_ref()
        .and_then(|path| s.covers.get(path))
    {
        actions = actions.push(
            iced::widget::image(cover.clone())
                .width(40)
                .height(40)
                .content_fit(iced::ContentFit::Contain),
        );
    }
    actions = actions
        .push(
            button(
                text(&d.summary.title)
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .width(Length::Fill)
            .on_press(send(Transport::Expand)),
        )
        .push(
            button(if playing { "Pause" } else { "Play" })
                .on_press(send(Transport::Pause)),
        );
    if s.playlist_output {
        actions =
            actions.push(button("Group").on_press(send(Transport::Group)));
    }
    if s.sequence.lineup.window(0, 0).total > 0 {
        actions =
            actions.push(button("Next").on_press(send(Transport::Step(false))));
    }
    let strip = container(
        actions.push(
            button(if s.playlist_output { "Leave" } else { "Stop" })
                .on_press(send(Transport::Stop)),
        ),
    )
    .padding(10)
    .width(Length::Fill)
    .style(iced::widget::container::dark);
    column![container(base).height(Length::Fill), strip]
        .height(Length::Fill)
        .into()
}

pub struct Continuation {
    pub(super) detail: CatalogDetail,
    pub(super) prepared: Arc<playback::Prepared>,
}

fn finish(state: &mut State, unavailable: bool) {
    state.catalog.docked = false;
    state.catalog.listening = None;
    if unavailable {
        state.domains.ui.state.toast_manager.push(
            super::super::feedback_ui::ToastNotification::warning("Could not open the next item. Check the library and try again."),
            Duration::from_secs(6),
        );
    }
}

/// Wait for final progress on the old occurrence before admitting a repeat.
/// The device or another playback command can displace this read at any time.
pub(super) fn advance(state: &mut State) -> Task<DomainMessage> {
    let Some(s) = state.catalog.listening.as_ref() else {
        return Task::none();
    };
    if state.catalog.pending.is_some() || s.busy {
        return Task::none();
    }
    if s.playlist_output
        && s.current(state)
        && crate::remote::party::active(state)
    {
        // During a track change only the hub can supply the next occurrence.
        return Task::none();
    }
    // Keep the next occurrence or linked cut while the previous player
    // drains its position. Recheck ownership and availability after reset.
    if s.sequence.next.is_some()
        && s.current(state)
        && state.domains.player.state.awaiting_exit_reset()
        && !crate::remote::party::active(state)
    {
        return Task::none();
    }
    if !s.current(state) || !playback::available(state) {
        finish(state, false);
        return Task::none();
    }
    let Some(surface) = state.catalog.listening.as_mut() else {
        return Task::none();
    };
    let Some(target) = surface.sequence.next.take() else {
        finish(state, false);
        return Task::none();
    };
    let Some(session) = surface
        .session()
        .cloned()
        .filter(|_| surface.selected().is_some_and(|f| f.id == target.library))
    else {
        finish(state, true);
        return Task::none();
    };
    surface.busy = true;
    surface.nav.refresh();
    let visit = surface.token();
    if let Some(next) = surface.sequence.take_prepared(&target) {
        return Task::done(msg(Message::Continue(visit, Some(next), None)));
    }
    Task::perform(
        prepare_next(
            session,
            surface.connection.clone(),
            target,
            surface.sequence.spectrum,
            surface.sequence.lineup.publication(),
            surface.audio_kbps,
            false,
        ),
        move |result| msg(Message::Continue(visit, result, None)),
    )
}

pub(super) fn continue_with(
    state: &mut State,
    visit: Visit,
    answer: Option<Arc<Continuation>>,
    confirmed: Option<u64>,
) -> DomainUpdateResult {
    if !state
        .catalog
        .listening
        .as_ref()
        .is_some_and(|s| s.token() == visit && s.busy)
    {
        return none();
    }
    if !playback::available(state)
        || state
            .catalog
            .listening
            .as_ref()
            .is_none_or(|s| !s.current(state))
    {
        finish(state, false);
        return none();
    }
    let Some(next) = answer else {
        finish(state, true);
        return none();
    };
    let Some(s) = state.catalog.listening.as_mut() else {
        return none();
    };
    // A preloaded track has only a range probe. Consume a pending
    // presentation or device handoff once it becomes the chosen item,
    // after the previous position writer has drained. The server's clock
    // and continued history identity must precede the first decoder sample.
    if let Some(ms) = confirmed {
        s.sequence.seek = Some(ms);
    } else {
        match s.sequence.lineup.claim_move(&s.grant, &next.prepared.plan) {
            Ok(Some(claim)) => {
                let connection = s.connection.clone();
                s.nav.refresh();
                let visit = s.token();
                return done(Task::perform(
                    async move {
                        playback::confirm_destination(&connection, &claim).await
                    },
                    move |position| {
                        msg(Message::Continue(
                            visit,
                            position.map(|_| next.clone()),
                            position,
                        ))
                    },
                ));
            }
            Ok(None) => {}
            Err(_) => {
                finish(state, true);
                return none();
            }
        }
    }
    let target = &next.detail.summary.target;
    if s.nav.back(visit.1).is_none()
        || s.nav
            .push(
                s.nav.visit().serial,
                CatalogRoute::Detail {
                    library: target.library.clone(),
                    item: target.item.clone(),
                },
            )
            .is_none()
    {
        finish(state, true);
        return none();
    }
    s.detail = Some(next.detail.clone());
    s.replay = !next.prepared.playback.video;
    let result = playback::start(state, Some(next.prepared.clone()));
    if state.catalog.pending.is_none() {
        finish(state, true);
    }
    result
}

/// Check the audience and the library on every activation. A personal
/// queue may have been replaced by a joint session since the last frame.
pub(super) fn destination(state: &State, s: &Surface) -> Option<Visit> {
    let output = state.catalog.listening.as_ref()?;
    (minimized(state)
        && recording(state)
        && !output.playlist_output
        && !crate::remote::party::active(state)
        && !s.busy
        && s.selected()?.id == output.selected()?.id)
        .then(|| output.token())
}

pub(super) fn accepts(state: &State, s: &Surface) -> bool {
    destination(state, s).is_some()
        && s.detail.as_ref().is_some_and(|detail| {
            s.selected()
                .is_some_and(|f| f.id == detail.summary.target.library)
                && ((detail.summary.kind == "music.recording"
                    && detail.summary.available)
                    || sequence::preferred(detail).is_some())
        })
}

pub(super) fn request_insert(
    state: &mut State,
    next: bool,
) -> Option<Task<DomainMessage>> {
    let current = state.catalog.listening.as_ref()?.token();
    let source = state.catalog.surface.as_ref()?;
    if !accepts(state, source) {
        return None;
    }
    let source = state.catalog.surface.as_mut()?;
    let detail = source.detail.as_ref()?;
    if let Some((scheme, _)) = sequence::displayed(source, detail) {
        return sequence::load_order(
            source,
            scheme,
            sequence::Order::Insert(current, next),
        );
    }
    let mut row = CatalogLineup::default();
    if row.insert(vec![detail.summary.clone()], false) {
        insert(state, current, next, Some(Arc::new(row)));
    }
    None
}

pub(super) fn insert(
    state: &mut State,
    visit: Visit,
    next: bool,
    rows: Option<Arc<CatalogLineup>>,
) {
    let done = minimized(state)
        && recording(state)
        && state.catalog.listening.as_mut().is_some_and(|s| {
            if s.token() != visit || s.playlist_output {
                return false;
            }
            let Some(rows) = rows else { return false };
            let queue = &mut s.sequence.lineup;
            if queue.current().is_none()
                && let Some(detail) = &s.detail
            {
                queue.insert(vec![detail.summary.clone()], false);
            }
            queue.extend_from(&rows, next)
        });
    if done {
        state.domains.ui.state.toast_manager.success(if next {
            "Playing next"
        } else {
            "Added to queue"
        });
    } else if let Some(s) = &mut state.catalog.surface {
        s.notice = Some(
            "The queue changed or these items could not be added. Try again."
                .into(),
        );
    }
}

async fn prepare_next(
    session: CatalogSession,
    connection: CatalogConnection,
    target: CatalogTarget,
    spectrum: bool,
    publication: Option<PersonalPlaylist>,
    kbps: Option<u16>,
    audio_only: bool,
) -> Option<Arc<Continuation>> {
    let read = session.detail(&target).ok()?;
    let CatalogData::Detail(detail) =
        connection.exchange(&read).await.ok()?.data
    else {
        return None;
    };
    if detail.summary.target != target
        || !(detail.summary.kind == "music.recording"
            || !audio_only
                && matches!(
                    detail.summary.kind.as_str(),
                    "film.movie" | "tv.episode" | "personal.video"
                ))
        || !detail.summary.available
        || audio_only && detail.media.as_ref().is_none_or(|n| n.video)
    {
        return None;
    }
    let call = Surface::play_call(&session, &detail, spectrum)?
        .for_playlist(publication)
        .ok()?;
    let CatalogData::Opened(mut plan) =
        connection.exchange(&call).await.ok()?.data
    else {
        return None;
    };
    let grant = connection.grant().ok()?;
    if !plan.playback(&grant).ok()?.video
        && let Some(rate) = kbps
    {
        plan = plan.listening_at(&grant, rate).ok()?;
    }
    let prepared = playback::prepare(connection, plan).await?;
    Some(Arc::new(Continuation { detail, prepared }))
}

/// Begin a bounded read of one upcoming recording without advancing the
/// queue, touching playback state, or starting a second progress writer.
pub(super) fn preload(state: &mut State) -> Task<DomainMessage> {
    let Some(at) = sequence::clock(state) else {
        return Task::none();
    };
    let Some(pending) = state.catalog.pending.as_ref() else {
        return Task::none();
    };
    let Some(now) = &pending.active else {
        return Task::none();
    };
    if now.playback.video
        || !now
            .playback
            .duration_ms
            .is_some_and(|end| end > at && end - at <= 5000)
        || !recording(state)
    {
        return Task::none();
    }
    let id = pending.id;
    if play_order_ui::owns(state) {
        return playback::preload_order(state);
    }
    let Some(s) = state.catalog.output_mut() else {
        return Task::none();
    };
    let Some(next) = s.sequence.lineup.upcoming() else {
        return Task::none();
    };
    let slot = next.number;
    let target = next.title.target;
    if s.sequence.probing == Some((id, slot))
        || s.detail.as_ref().is_none_or(|d| d.summary.target == target)
        || s.selected().is_none_or(|f| f.id != target.library)
    {
        return Task::none();
    }
    let Some(session) = s.session().cloned() else {
        return Task::none();
    };
    s.sequence.probing = Some((id, slot));
    s.sequence.prepared = None;
    Task::perform(
        prepare_next(
            session,
            s.connection.clone(),
            target,
            s.sequence.spectrum,
            s.sequence.lineup.publication(),
            s.audio_kbps,
            true,
        ),
        move |answer| msg(Message::Preloaded(id, slot, answer)),
    )
}

pub(super) fn preloaded(
    state: &mut State,
    id: Uuid,
    slot: u64,
    next: Option<Arc<Continuation>>,
) {
    if !state
        .catalog
        .pending
        .as_ref()
        .is_some_and(|p| p.id == id && p.active.is_some())
    {
        return;
    }
    let Some(s) = state.catalog.output_mut() else {
        return;
    };
    if s.sequence.probing == Some((id, slot))
        && s.sequence
            .lineup
            .upcoming()
            .is_some_and(|upcoming| upcoming.number == slot)
    {
        s.sequence.prepared = next.map(|n| (slot, n));
    }
}

/// Track controls are shared by Songs and the list under an album or artist.
pub(super) fn row_actions(
    state: &State,
    s: &Surface,
    title: &CatalogTitle,
    slot: usize,
) -> Option<Element<'static, UiMessage>> {
    use ferrex_player_kit::{Icon, action};
    if title.kind != "music.recording" {
        return None;
    }
    let k = &state.domains.ui.state.size_provider.kit();
    if minimized(state)
        && let Some(active) = &state.catalog.listening
        && active.current(state)
        && active
            .detail
            .as_ref()
            .is_some_and(|d| d.summary.target == title.target)
    {
        let playing =
            state.domains.player.state.playback_snapshot()?.is_playing();
        let (name, icon) = if playing {
            ("Pause", Icon::Pause)
        } else {
            ("Resume", Icon::Play)
        };
        let toggle = action(k, name)
            .only_icon(icon)
            .on(true)
            .id(format!("catalog-toggle-{slot}"))
            .disabled(!crate::remote::party::transport(state).can_play())
            .on_press(UiMessage::Catalog(Message::Transport(
                active.token(),
                Transport::Pause,
            )));
        return Some(
            container(toggle)
                .center_x(k.px(if play_order_ui::offered(state) {
                    44.
                } else {
                    80.
                }))
                .into(),
        );
    }
    if play_order_ui::offered(state) {
        return None;
    }
    let output = destination(state, s)?;
    let control = |name, icon, next| {
        let action = action(k, name).quiet().only_icon(icon);
        let label = if next { "next" } else { "append" };
        action.id(format!("catalog-{label}-{slot}")).on_press_maybe(
            title.available.then(|| {
                UiMessage::Catalog(Message::QueueTrack(
                    s.token(),
                    output,
                    slot,
                    title.target.item.clone(),
                    next,
                ))
            }),
        )
    };
    Some(
        row![
            control("Play next", Icon::ListStart, true),
            control("Add to queue", Icon::ListEnd, false),
        ]
        .align_y(iced::Alignment::Center)
        .into(),
    )
}

pub(super) fn queue_track(
    state: &mut State,
    output: Visit,
    slot: usize,
    item: &str,
    next: bool,
) {
    let Some(s) = active(state).filter(|s| {
        visible(state)
            && !s.lists.visible
            && !s.room_controls
            && !s.transfer.visible
            && destination(state, s) == Some(output)
    }) else {
        return;
    };
    let title = if view::detail::shows(state, s) {
        s.inline.track(slot)
    } else {
        s.at(slot).map(|(t, _)| t)
    };
    let Some(title) = title.filter(|t| {
        t.available
            && t.kind == "music.recording"
            && t.target.item == item
            && s.selected().is_some_and(|f| f.id == t.target.library)
    }) else {
        return;
    };
    let mut rows = CatalogLineup::default();
    if rows.insert(vec![title.clone()], false) {
        insert(state, output, next, Some(Arc::new(rows)));
    }
}
