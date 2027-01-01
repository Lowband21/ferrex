//! A running order contains display hints only. The selected row always
//! passes through the ordinary detail, open, lease and position workflow.
mod desktop;
pub(super) mod episode;
mod finite;
use ferrex_core::api::types::catalog::EpisodeBoundary;
pub(super) use finite::from_visible;
pub(super) mod listening;
pub(super) mod panels;
use crate::domains::ui::views::library_surface::ListeningPanel;
mod spectrum;
use super::*;
use crate::domains::player::{messages::PlayerMessage, update::update_player};
pub(super) use desktop::strip;
use iced::{
    Element, Length,
    widget::{Space, Stack, button, column, container, row, scrollable, text},
};

#[derive(Clone)]
pub enum Transport {
    Step(bool),
    Choose(u64),
    Remove(u64),
    Earlier(u64, u64),
    QueuePage(Option<u32>),
    PlayNext(u64),
    Undo,
    Sleep(Option<u32>),
    SkipThemes(bool),
    Shuffle,
    Repeat,
    Panel,
    Timer,
    Settings,
    Leveling,
    Listening(ListeningPanel),
    Visualizer(audioviz::live::Change),
    Minimize,
    Explore(CatalogTarget),
    Expand,
    OpenQueue,
    Group,
    Devices,
    Pause,
    Stop,
    Offset(i32),
    SaveTiming,
    Lyrics(u32, LyricAction),
    Index(u16),
    Skip,
    ShowLyrics,
    Alternatives,
    Alternative(String),
}

#[derive(Default)]
pub(super) struct Program {
    pub(super) stop: Option<EpisodeBoundary>,
    pub(super) parent: Option<(
        ferrex_core::api::types::catalog::ItemRef,
        ferrex_core::api::types::catalog::PlayBlockKind,
    )>,
    pub(super) lineup: CatalogLineup,
    pub(super) following: Option<following::Following>,
    pub(super) next_season: Option<ferrex_core::api::types::catalog::ItemRef>,
    pub(super) next: Option<CatalogTarget>,
    pub(super) probing: Option<(Uuid, u64)>,
    pub(super) prepared: Option<(u64, Arc<dock::Continuation>)>,
    pub(super) seek: Option<u64>,
    pub(super) adjustment: i32,
    pub(super) lyrics: lyrics::Reader,
    pub(super) themes: ferrex_client_core::catalog::ThemeSkips,
    pub(super) expanded: bool,
    pub(super) timer: bool,
    pub(super) settings: bool,
    pub(super) alternatives: bool,
    pub(super) spectrum: bool,
    pub(super) legacy_meter: bool,
    pub(super) visualizing: bool,
    pub(super) show_lyrics: bool,
    pub(super) gain: ferrex_player_playback::contract::MusicGain,
}

impl Program {
    pub(super) fn reset_order(&mut self) {
        *self = Self {
            gain: self.gain,
            spectrum: self.spectrum,
            ..Self::default()
        };
    }

    pub(super) fn take_prepared(
        &mut self,
        target: &CatalogTarget,
    ) -> Option<Arc<dock::Continuation>> {
        let (slot, next) = self.prepared.take()?;
        let current = self.lineup.current()?;
        (slot == current.number
            && &current.title.target == target
            && &next.detail.summary.target == target
            && next.prepared.fresh())
        .then_some(next)
    }

    pub(super) fn take_position(&mut self) -> Option<u64> {
        self.seek.take()
    }

    pub(super) fn completed(&mut self) {
        if self.next.is_none() {
            self.next = self.lineup.advance(false, true);
        }
    }

    pub(super) fn start_at(
        &mut self,
        page: &CatalogPage,
        item: &str,
        route: &CatalogRoute,
    ) {
        if !matches!(route, CatalogRoute::Children { .. })
            && !page
                .titles
                .iter()
                .all(|title| title.kind == "music.recording")
        {
            return;
        }
        let Some(i) = page
            .titles
            .iter()
            .position(|title| title.target.item == item)
        else {
            return;
        };
        if self.lineup.insert(page.titles.clone(), false)
            && self.lineup.choose(i as u64 + 1).is_none()
        {
            self.lineup = Default::default();
        }
    }
}

/// A music video is a separate recording. Opening the videos tab should
/// route Play, Add to queue and Add to playlist to that same set of items.
pub(super) fn displayed(
    s: &Surface,
    detail: &CatalogDetail,
) -> Option<(&'static str, &'static str)> {
    let order = s.inline.displayed_order();
    if matches!(
        detail.summary.kind.as_str(),
        "music.release" | "music.artist"
    ) && matches!(order, "videos" | "music_videos")
        && detail.orderings.iter().any(|v| v == order)
    {
        return Some((order, "Play videos"));
    }
    preferred(detail)
}

pub(super) fn preferred(
    detail: &CatalogDetail,
) -> Option<(&'static str, &'static str)> {
    let code = ferrex_presentation::dialogue::primary_order(
        &detail.orderings,
        detail
            .media
            .as_ref()
            .and_then(|m| m.viewer.as_ref()?.watch_order.as_deref()),
    )?;
    [
        ("album", "Play album"),
        ("story", "Play in story order"),
        ("disc", "Play in disc order"),
        ("release", "Play in release order"),
        ("broadcast", "Play in broadcast order"),
        ("chronological", "Play in chronological order"),
        ("episode", "Play season"),
        ("absolute", "Play in absolute order"),
        ("songs", "Play songs"),
        ("videos", "Play videos"),
        ("music_videos", "Play videos"),
    ]
    .into_iter()
    .find(|(scheme, _)| *scheme == code)
}

pub(super) enum Focus {
    Episode(CatalogEpisode),
    Recording(CatalogAlbumResume),
}

impl Focus {
    pub(super) fn matches(&self, rows: &CatalogChildren) -> bool {
        let (revision, scheme, position, item) = match self {
            Self::Episode(e) => {
                (e.revision, e.scheme.as_str(), e.position, e.item)
            }
            Self::Recording(t) => (t.revision, "album", t.position, t.item),
        };
        rows.revision == revision
            && rows.scheme == scheme
            && rows.entries.first().is_some_and(|e| {
                e.position == position && e.child.item == item.0.to_string()
            })
    }
}

#[derive(Clone)]
pub struct FirstPage {
    stop: Option<EpisodeBoundary>,
    parent: Option<(
        ferrex_core::api::types::catalog::ItemRef,
        ferrex_core::api::types::catalog::PlayBlockKind,
    )>,
    following: Option<ferrex_core::api::types::catalog::ItemRef>,
    order: CatalogLineup,
    more: Option<CatalogCall>,
    launch: OpenPlayback,
}

/// Keep a finite album or season together. Unbounded browsing surfaces
/// such as an artist audience continue loading a window at a time.
pub(super) fn start_at(
    s: &mut Surface,
    first: CatalogCall,
    focus: Option<Focus>,
) -> Option<Task<DomainMessage>> {
    let parent = finite::parent(s);
    let session = s.session()?.clone();
    let connection = s.connection.clone();
    s.nav.refresh();
    s.reviewing = false;
    s.busy = true;
    s.notice = None;
    let token = s.token();
    Some(Task::perform(
        async move {
            let mut cursor = Some(first);
            while let Some(call) = cursor.take() {
                let answer = connection.exchange(&call).await.ok()?;
                let CatalogData::Children(children) = answer.data else {
                    return None;
                };
                if let Some(at) = focus.as_ref()
                    && !at.matches(&children)
                {
                    return None;
                }
                let mut titles = children.page?.titles;
                if let Some(Focus::Episode(at)) = focus.as_ref()
                    && let Some(cut) = at.resume_cut
                {
                    let first = titles.first_mut()?;
                    let target = CatalogTarget {
                        library: first.target.library.clone(),
                        item: cut.0.to_string(),
                    };
                    let change = session.detail(&target).ok()?;
                    let CatalogData::Detail(actual) =
                        connection.exchange(&change).await.ok()?.data
                    else {
                        return None;
                    };
                    if !actual.summary.available
                        || actual.summary.kind != "tv.episode"
                        || actual.summary.target != target
                    {
                        return None;
                    }
                    *first = actual.summary;
                }
                cursor = answer.next;
                let Some(place) = titles.iter().position(|t| t.available)
                else {
                    if focus.is_some() {
                        return None;
                    }
                    continue;
                };
                if focus.is_some() && place != 0 {
                    return None;
                }
                let launch = match &focus {
                    Some(Focus::Recording(track))
                        if track.position_ms.is_some() =>
                    {
                        OpenPlayback::Resume
                    }
                    _ => OpenPlayback::Play,
                };
                let window = finite::Window {
                    titles,
                    cursor,
                    seasons: children
                        .cards
                        .into_iter()
                        .map(|card| card.season)
                        .collect(),
                };
                return finite::finish(
                    connection, parent, window, place, launch,
                )
                .await;
            }
            None
        },
        move |answer| msg(Message::StartWindow(token, answer)),
    ))
}

pub(super) fn started(
    s: &mut Surface,
    response: Option<Arc<FirstPage>>,
) -> Task<DomainMessage> {
    let Some(response) = response else {
        s.notice=Some("This selection changed or is unavailable. Refresh the page to play it.".to_owned());
        return Task::none();
    };
    let FirstPage {
        stop,
        parent,
        following,
        order,
        more,
        launch,
    } = Arc::unwrap_or_clone(response);
    let count = order.window(0, 0).total as usize;
    let Some(task) = selection(s, Some(Arc::new(order)), launch) else {
        return Task::none();
    };
    if let Some(parent) = parent {
        s.sequence.parent = Some(parent);
    }
    s.sequence.next_season = following;
    s.sequence.stop = stop;
    s.sequence.following =
        more.map(|cursor| following::Following::cursor(cursor, count));
    task
}

pub(super) fn begin(
    s: &mut Surface,
    scheme: &'static str,
) -> Option<Task<DomainMessage>> {
    load_order(s, scheme, Order::Play)
}

#[derive(Clone, Copy)]
pub(super) enum Order {
    Play,
    Shuffle,
    Insert(Visit, bool),
}

pub(super) fn shuffle_label(s: &Surface, scheme: &str) -> Option<&'static str> {
    let detail = s.detail.as_ref()?;
    if !s.browser.enabled
        || s.selected()?.family != "music"
        || !matches!(
            detail.summary.kind.as_str(),
            "music.artist" | "music.release"
        )
        || displayed(s, detail)?.0 != scheme
    {
        return None;
    }
    match scheme {
        "album" => Some("Shuffle album"),
        "songs" => Some("Shuffle songs"),
        "music_videos" | "videos" => Some("Shuffle videos"),
        _ => None,
    }
}

pub(super) fn load_order(
    s: &mut Surface,
    scheme: &'static str,
    mode: Order,
) -> Option<Task<DomainMessage>> {
    if matches!(mode, Order::Shuffle) {
        shuffle_label(s, scheme)?;
    }
    let detail = s.detail.as_ref()?;
    let target = &detail.summary.target;
    let station =
        scheme == "radio" && detail.summary.kind.starts_with("music.");
    let first = if station {
        s.session()?
            .browse(&target.library, "radio", &target.item)
            .ok()?
    } else {
        if !detail.orderings.iter().any(|o| o == scheme) {
            return None;
        }
        s.session()?.children(target, scheme.to_owned()).ok()?
    };
    if !station && matches!(mode, Order::Play) && s.browser.enabled {
        return start_at(s, first, None);
    }
    let connection = s.connection.clone();
    s.nav.refresh();
    s.reviewing = false;
    s.busy = true;
    s.notice = None;
    let token = s.token();
    Some(Task::perform(
        async move {
            let mut order = CatalogLineup::default();
            let mut cursor = Some(first);
            while let Some(call) = cursor.take() {
                let result = connection.exchange(&call).await.ok()?;
                let titles = match result.data {
                    CatalogData::Page(page) if station => page.titles,
                    CatalogData::Children(children) if !station => {
                        children.page?.titles
                    }
                    _ => return None,
                };
                if !order.insert(titles, false) {
                    return None;
                }
                cursor = result.next;
            }
            // A shuffle from details draws its first track from the entire
            // selection, including later discs. A failed page starts nothing.
            if matches!(mode, Order::Shuffle)
                && !order.start_shuffled(Uuid::new_v4().as_u128() as u64)
            {
                return None;
            }
            let first = order.current()?;
            if !first.title.available {
                order.advance(false, false)?;
            }
            Some(Arc::new(order))
        },
        move |result| {
            msg(match mode {
                Order::Insert(output, next) => {
                    Message::Insert(token, output, next, result)
                }
                Order::Play | Order::Shuffle => Message::Ordered(token, result),
            })
        },
    ))
}

pub(super) fn selection(
    s: &mut Surface,
    rows: Option<Arc<CatalogLineup>>,
    launch: OpenPlayback,
) -> Option<Task<DomainMessage>> {
    open_order(s, rows, Some(launch))
}

// Resume and Move must take the checked claim path in CatalogData::Opened.
pub(super) fn loaded(
    s: &mut Surface,
    rows: Option<Arc<CatalogLineup>>,
) -> Option<Task<DomainMessage>> {
    open_order(s, rows, None)
}

fn open_order(
    s: &mut Surface,
    rows: Option<Arc<CatalogLineup>>,
    launch: Option<OpenPlayback>,
) -> Option<Task<DomainMessage>> {
    let Some(order) = rows else {
        s.notice = Some("This order could not be loaded. Check availability or choose a smaller selection.".into());
        return None;
    };
    let Some(target) = order.current().map(|v| v.title.target.clone()) else {
        return None;
    };
    s.sequence = Program {
        parent: order_bridge::source_block(s),
        lineup: Arc::unwrap_or_clone(order),
        spectrum: s.sequence.spectrum,
        gain: s.sequence.gain,
        ..Default::default()
    };
    if s.browser.enabled
        && let Some(launch) = launch
        && s.sequence
            .lineup
            .current()
            .is_some_and(|slot| slot.title.kind == "music.recording")
    {
        return dock::listen(s, target, launch);
    }
    let from_page = s.detail.is_some() && !s.lists.visible;
    let task = s.visit(CatalogRoute::Detail {
        library: target.library,
        item: target.item,
    })?;
    s.browser.play_from_parent = from_page;
    s.play_on_open = Some(launch.unwrap_or(OpenPlayback::Play));
    Some(task)
}

/// Do not run a queued transition until the prior decoder is idle, its
/// position is acknowledged, and the same library is still on screen.
pub(super) fn resume(s: &mut Surface) -> Option<Task<DomainMessage>> {
    let target = s.sequence.next.take()?;
    if s.selected()?.id != target.library
        || !matches!(s.nav.visit().route, CatalogRoute::Detail { .. })
    {
        s.sequence = Default::default();
        return None;
    }
    s.nav.back(s.nav.visit().serial)?;
    let preloaded = s.sequence.take_prepared(&target);
    let task = s.visit(CatalogRoute::Detail {
        library: target.library,
        item: target.item,
    })?;
    s.sequence.adjustment = 0;
    s.sequence.lyrics = Default::default();
    if let Some(next) = preloaded {
        // The request created by visit has not run. Its validated result and
        // first range are already here for this exact occurrence.
        s.detail = Some(next.detail.clone());
        s.replay = true;
        s.busy = true;
        return Some(Task::batch([
            s.art(),
            Task::done(msg(Message::Ready(
                s.token(),
                Some(next.prepared.clone()),
            ))),
        ]));
    }
    s.play_on_open = Some(OpenPlayback::Play);
    Some(task)
}

pub(super) fn clock(state: &State) -> Option<u64> {
    let player = &state.domains.player.state;
    let sample = player.playback_snapshot()?;
    if sample.generation != player.playback_generation
        || sample.last_position_sequence.is_none()
        || player.dragging
        || player.seeking
    {
        return None;
    }
    u64::try_from(sample.position.as_millis()).ok()
}

pub(super) fn cue_clock(state: &State) -> Option<u64> {
    clock(state)?;
    let snapshot = state.domains.player.state.playback_snapshot()?;
    u64::try_from(
        snapshot
            .display_position(std::time::Instant::now())
            .as_millis(),
    )
    .ok()
}

pub(super) fn transport(
    state: &mut State,
    control: Transport,
) -> DomainUpdateResult {
    if let Some(result) = play_order_ui::catalog_transport(state, &control) {
        return result;
    }
    // Refresh only on edits that can change the visible page. Playback
    // ticks and redraws must not clone the queue or issue image requests.
    let redraw = matches!(
        control,
        Transport::OpenQueue
            | Transport::Panel
            | Transport::Listening(_)
            | Transport::Settings
            | Transport::Expand
            | Transport::QueuePage(_)
            | Transport::Remove(_)
            | Transport::PlayNext(_)
            | Transport::Earlier(..)
            | Transport::Undo
            | Transport::Shuffle
            | Transport::ShowLyrics
            | Transport::Alternatives
    );
    let mut result = apply_transport(state, control);
    if redraw
        && plays(state)
        && !state.catalog.docked
        && !state.interface_mode.is_tenfoot()
        && state
            .catalog
            .output()
            .and_then(|s| s.detail.as_ref())
            .is_some_and(|d| d.summary.kind == "music.recording")
    {
        result.task = Task::batch([result.task, artwork::output(state)]);
    }
    result
}

fn apply_transport(
    state: &mut State,
    control: Transport,
) -> DomainUpdateResult {
    use crate::remote::party::{self, Input};
    use ferrex_remote_core::party::LiveNavigation;
    if state.catalog.output().is_some_and(|s| s.playlist_output) {
        match &control {
            Transport::Group => {
                return done(party::playlist_control(state, Input::Open));
            }
            Transport::Stop => {
                return done(party::playlist_control(state, Input::Leave));
            }
            Transport::Step(previous) => {
                return done(party::playlist_control(
                    state,
                    Input::ChannelStep(if *previous {
                        LiveNavigation::Previous
                    } else {
                        LiveNavigation::Next
                    }),
                ));
            }
            Transport::Pause => {
                return done(party::playlist_control(state, Input::Toggle));
            }
            _ => {}
        }
    }
    let at = clock(state);
    let source = if matches!(
        control,
        Transport::Alternative(_) | Transport::Alternatives
    ) && !crate::remote::party::active(state)
    {
        state
            .catalog
            .pending
            .as_ref()
            .and_then(|p| p.active.clone())
    } else {
        None
    };
    let Some(s) = state.catalog.output_mut().filter(|s| s.is_collection())
    else {
        return none();
    };
    let Some(detail) = s.detail.as_ref() else {
        return none();
    };
    let notes = detail.media.as_ref();
    let desktop_music = !state.interface_mode.is_tenfoot()
        && detail.summary.kind == "music.recording";
    let program = &mut s.sequence;
    let list = &mut program.lineup;
    let seek = |state: &mut State, ms: Option<u64>| {
        let Some(ms) = ms else { return none() };
        let request = PlayerMessage::SeekTo(Duration::from_millis(ms));
        if let Some(task) = party::intercept(state, &request) {
            return done(task);
        }
        update_player(state, request)
    };
    let target = match control {
        Transport::Minimize => return dock::minimize(state),
        Transport::Explore(target) => return dock::explore(state, target),
        Transport::Expand => return dock::expand(state),
        Transport::OpenQueue => {
            program.expanded = true;
            program.alternatives = false;
            program.settings = false;
            list.browse_queue(None);
            let mut result = dock::expand(state);
            result.task = Task::batch([result.task, desktop::reveal(state)]);
            return result;
        }
        Transport::Devices => return done(party::queue_devices(state)),
        Transport::Group => return none(),
        Transport::Pause => {
            return update_player(state, PlayerMessage::PlayPause);
        }
        Transport::Stop => {
            return update_player(state, PlayerMessage::NavigateBack);
        }
        Transport::ShowLyrics => {
            program.show_lyrics = !program.show_lyrics;
            program.alternatives = false;
            program.expanded = false;
            return none();
        }
        Transport::Alternatives => {
            program.settings = false;
            program.alternatives = source.is_some() && !program.alternatives;
            program.expanded = false;
            return none();
        }
        Transport::Timer => {
            program.timer = !program.timer;
            return none();
        }
        Transport::Settings => {
            program.settings = !program.settings;
            if program.settings {
                return dock::expand(state);
            }
            return none();
        }
        Transport::Leveling => {
            let next = program.gain.next_mode();
            if desktop_music
                && notes.is_some_and(|n| !n.video)
                && let Some(session) =
                    state.domains.player.state.video_opt.as_mut()
                && session.snapshot().target.is_audio_only()
            {
                match session.set_music_gain(next) {
                    Ok(()) => {
                        program.gain = next;
                        if let Some(source) = state.catalog.surface.as_mut() {
                            source.sequence.gain = next;
                        }
                    }
                    Err(error) => s.notice = Some(error.message),
                }
            }
            return none();
        }
        Transport::Listening(panel) => return panels::choose(state, panel),
        Transport::Visualizer(change) => {
            return done(audioviz::live::change(state, change));
        }
        Transport::Panel => {
            program.alternatives = false;
            program.expanded = !program.expanded;
            if desktop_music && program.expanded {
                list.browse_queue(None);
                return done(desktop::reveal(state));
            }
            return none();
        }
        Transport::Lyrics(sheet, action) => {
            let position = notes.and_then(|n| {
                program.lyrics.act(n, sheet, action, program.adjustment)
            });
            return seek(state, position);
        }
        Transport::SaveTiming => return lyrics::save(s),
        Transport::Offset(step) => {
            program.adjustment = if step == 0 {
                0
            } else {
                (program.adjustment + step).clamp(-30000, 30000)
            };
            return none();
        }
        Transport::Index(number) => {
            let to = notes
                .and_then(|m| m.cue_tracks.iter().find(|t| t.number == number))
                .map(|t| t.start_ms);
            return seek(state, to);
        }
        Transport::Skip => {
            let to = notes
                .zip(at)
                .and_then(|(n, at)| n.cue(at, program.adjustment).skip)
                .map(|m| m.end_ms);
            return seek(state, to);
        }
        Transport::Step(previous) => list.advance(previous, false),
        Transport::Choose(slot) => list.choose(slot),
        Transport::Remove(slot) => {
            list.remove(slot);
            return none();
        }
        Transport::QueuePage(offset) => {
            list.browse_queue(offset);
            if desktop_music && offset.is_none() {
                return done(desktop::reveal(state));
            }
            return none();
        }
        Transport::PlayNext(slot) => {
            list.play_next(slot);
            return none();
        }
        Transport::Earlier(slot, before) => {
            list.move_before(slot, before);
            return none();
        }
        Transport::SkipThemes(enabled) => {
            if detail.summary.kind == "tv.episode" {
                list.set_skip_themes(enabled);
            }
            return none();
        }
        Transport::Sleep(minutes) => {
            program.timer = false;
            if list.set_sleep(minutes) && minutes == Some(0) {
                program.prepared = None;
                program.probing = None;
            }
            return none();
        }
        Transport::Undo => {
            list.undo();
            return none();
        }
        Transport::Shuffle => {
            list.shuffle(Uuid::new_v4().as_u128() as u64);
            return none();
        }
        Transport::Repeat => {
            list.cycle();
            return none();
        }
        Transport::Alternative(item) => {
            program.alternatives = false;
            let Some(source) = source else { return none() };
            let Some(alternate) =
                notes.and_then(|m| m.related.iter().find(|r| r.item == item))
            else {
                return none();
            };
            let reading = notes.filter(|n| n.lyrics.is_some()).map(|n| {
                let index = program.lyrics.sheet;
                let language = if index == 0 {
                    n.lyric_language.clone()
                } else {
                    Some(n.lyric_label(index).to_owned())
                };
                ferrex_client_core::catalog::CatalogLyricSelection {
                    language,
                    adjustment_ms: program.adjustment,
                    visible: program.show_lyrics,
                }
            });
            program.seek = Some(list.switch_cut(
                &source.plan,
                &detail.summary.target,
                alternate,
                at.unwrap_or_default(),
                reading,
            ));
            Some(CatalogTarget {
                library: detail.summary.target.library.clone(),
                item,
            })
        }
    };
    let Some(target) = target else { return none() };
    program.next = Some(target);
    update_player(state, PlayerMessage::NavigateBack)
}

fn episode_marker(state: &State) -> Option<(&'static str, u64, u64)> {
    use ferrex_player_playback::contract::PlaybackState;
    let ticket = crate::domains::player::update::episode_sequence(state)?;
    if ticket.markers.is_empty()
        || ticket.markers.len() > 64
        || !state.domains.player.state.plays_own_file()
        || crate::domains::ui::playback_ui::ordinary::cues::owns_episode_markers(
            state,
        )
    {
        return None;
    }
    let snapshot = state.domains.player.state.playback_snapshot()?;
    if !matches!(
        snapshot.state,
        PlaybackState::Playing | PlaybackState::Paused
    ) {
        return None;
    }
    let at = clock(state)?;
    let length = snapshot.duration?;
    let mark = ticket
        .markers
        .iter()
        .find(|m| m.start_ms <= at && at < m.end_ms)?;
    if mark.end_ms > 86_400_000 || Duration::from_millis(mark.end_ms) >= length
    {
        return None;
    }
    let label = match mark.kind {
        MarkerKind::Opening => "Skip opening",
        MarkerKind::Ending => "Skip ending",
        MarkerKind::Recap => "Skip recap",
        _ => return None,
    };
    Some((label, mark.start_ms, mark.end_ms))
}

pub(super) fn skip_episode_marker(
    state: &mut State,
    attempt: u64,
    start: u64,
    end: u64,
) -> DomainUpdateResult {
    if state.domains.player.state.playback_attempt != attempt
        || !episode_marker(state)
            .is_some_and(|(_, a, b)| a == start && b == end)
    {
        return none();
    }
    update_player(state, PlayerMessage::SeekTo(Duration::from_millis(end)))
}

/// Timed lyrics and stereo analysis only request frames while visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Display {
    Spectrum,
    Lyrics,
}

pub(super) fn display(state: &State) -> Option<Display> {
    let player = &state.domains.player.state;
    if !matches!(state.domains.ui.state.view, ViewState::Player)
        || player.dragging
        || player.seeking
        || !player.playback_snapshot().is_some_and(|s| {
            s.generation == player.playback_generation && s.is_playing()
        })
    {
        return None;
    }
    if state.catalog.downloads.reader.is_some() {
        if !state.interface_mode.is_tenfoot()
            && audioviz::live::wants_frame(state)
        {
            return Some(Display::Spectrum);
        }
        return state
            .catalog
            .downloads
            .timed_lyrics()
            .then_some(Display::Lyrics);
    }
    let s = state.catalog.output()?;
    let p = &s.sequence;
    let detail = s.detail.as_ref()?;
    if p.alternatives
        || p.settings
        || p.expanded
        || detail.summary.kind != "music.recording"
        || !s.current(state)
        || !plays(state)
    {
        return None;
    }
    let notes = detail.media.as_ref()?;
    if !notes.video && p.visualizing && !state.interface_mode.is_tenfoot() {
        audioviz::live::wants_frame(state).then_some(Display::Spectrum)
    } else if !notes.video && p.spectrum && p.legacy_meter && !p.show_lyrics {
        player
            .video_opt
            .as_ref()?
            .spectrum()
            .map(|_| Display::Spectrum)
    } else {
        (p.show_lyrics && p.lyrics.timed(notes)).then_some(Display::Lyrics)
    }
}

pub(crate) fn overlay<'a>(
    state: &'a State,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    if state.catalog.downloads.reader.is_some() {
        return downloads::overlay(state, base);
    }
    if let Some((label, start, end)) = episode_marker(state) {
        let player = &state.domains.player.state;
        let action = msg(Message::SkipEpisodeMarker {
            attempt: player.playback_attempt,
            start,
            end,
        });
        let control = container(button(label).on_press(action))
            .padding([if player.controls { 116.0 } else { 28.0 }, 28.0])
            .align_right(Length::Fill)
            .align_bottom(Length::Fill);
        return Stack::new().push(base).push(control).into();
    }
    let Some(s) = state
        .catalog
        .output()
        .filter(|s| s.current(state) && s.is_collection() && plays(state))
    else {
        return base;
    };
    let Some(detail) = &s.detail else { return base };
    if !state.interface_mode.is_tenfoot()
        && detail.summary.kind == "music.recording"
        && let Some(notes) = detail.media.as_ref()
    {
        return desktop::overlay(state, s, detail, notes, base);
    }
    let program = &s.sequence;
    let at = cue_clock(state);
    let now = detail
        .media
        .as_ref()
        .zip(at)
        .map(|(n, t)| n.cue_for(t, program.adjustment, program.lyrics.sheet))
        .unwrap_or_default();
    let send = |action| msg(Message::Transport(s.token(), action));
    let mut section = column![].spacing(10);
    let audio = detail.summary.kind == "music.recording"
        && detail.media.as_ref().is_some_and(|n| !n.video);
    if audio {
        section = section.push(text(&detail.summary.title).size(27));
        if let Some(media) = detail.media.as_ref() {
            let quality = s.audio_kbps.map_or_else(
                || media.quality.clone(),
                |rate| format!("AAC · stereo · {rate} kbps"),
            );
            section = section.push(
                text(
                    [media.artists.join(" · "), quality]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("   "),
                )
                .size(17),
            );
        }
    }
    let cursor = program.lineup.window(0, 0);
    let mut buttons = row![].spacing(6);
    let mut shown = audio;
    if s.playlist_output
        && let Some((previous, next)) =
            crate::remote::party::playlist_buttons(state)
    {
        buttons =
            buttons
                .push(button("Previous").on_press_maybe(
                    previous.then(|| send(Transport::Step(true))),
                ))
                .push(button("Group controls").on_press(send(Transport::Group)))
                .push(button("Next").on_press_maybe(
                    next.then(|| send(Transport::Step(false))),
                ));
        shown = true;
    }
    if audio && (s.playlist_output || !crate::remote::party::active(state)) {
        buttons = buttons
            .push(button("Keep listening").on_press(send(Transport::Minimize)));
    }
    if detail.summary.kind == "music.recording"
        && !crate::remote::party::active(state)
        && cursor.total > 0
    {
        buttons = buttons.push(button("Play on my devices").on_press_maybe(
            playback::device_order(state).map(|_| send(Transport::Devices)),
        ));
        shown = true;
    }
    if cursor.total > 0 {
        shown = true;
        buttons = buttons
            .push(button("Previous").on_press(send(Transport::Step(true))))
            .push(
                button(text(format!(
                    "{} / {}",
                    cursor.index + 1,
                    cursor.total
                )))
                .on_press(send(Transport::Panel)),
            )
            .push(button("Next").on_press(send(Transport::Step(false))))
            .push(
                button(if cursor.shuffled {
                    "Restore order"
                } else {
                    "Shuffle"
                })
                .on_press(send(Transport::Shuffle)),
            )
            .push(
                button(match cursor.repeat {
                    CatalogRepeat::Off => "Repeat off",
                    CatalogRepeat::All => "Repeat all",
                    CatalogRepeat::One => "Repeat one",
                })
                .on_press(send(Transport::Repeat)),
            );
    }
    if detail.summary.kind == "tv.episode"
        && cursor.total > 0
        && !crate::remote::party::active(state)
    {
        shown = true;
        buttons = buttons.push(
            button(if cursor.skip_themes {
                "Auto-skip themes on"
            } else {
                "Auto-skip themes off"
            })
            .on_press(send(Transport::SkipThemes(!cursor.skip_themes))),
        );
    }
    if let Some(skip) = &now.skip {
        shown = true;
        let label = match skip.kind {
            MarkerKind::Opening => "Skip opening",
            MarkerKind::Ending => "Skip ending",
            _ => "Skip recap",
        };
        buttons = buttons.push(button(label).on_press(send(Transport::Skip)));
    }
    let music_video = detail.summary.kind == "music.recording" && !audio;
    if audio
        && program.spectrum
        && state
            .domains
            .player
            .state
            .video_opt
            .as_ref()
            .is_some_and(|p| p.spectrum().is_some())
    {
        let label = if program.show_lyrics {
            "Spectrum"
        } else if detail.media.as_ref().is_some_and(|n| n.lyrics.is_some()) {
            "Lyrics"
        } else {
            "Hide spectrum"
        };
        buttons =
            buttons.push(button(label).on_press(send(Transport::ShowLyrics)));
    }
    if (music_video || audio && !program.spectrum)
        && detail.media.as_ref().is_some_and(|n| n.lyrics.is_some())
    {
        shown = true;
        buttons = buttons.push(
            button(if program.show_lyrics {
                "Hide lyrics"
            } else {
                "Lyrics"
            })
            .on_press(send(Transport::ShowLyrics)),
        );
    }
    let links = detail
        .media
        .as_ref()
        .filter(|_| !crate::remote::party::active(state))
        .map_or(&[][..], |n| n.related.as_slice());
    let action = |video, aligned| match (video, aligned) {
        (_, true) if detail.summary.kind == "tv.episode" => "Switch here",
        (_, false) if detail.summary.kind == "tv.episode" => "Start version",
        (true, true) => "Watch here",
        (false, true) => "Listen here",
        (true, false) => "Start video cut",
        (false, false) => "Start recording",
    };
    match links {
        [] => {}
        [link] => {
            shown = true;
            buttons = buttons.push(
                button(action(link.video, link.same_timeline))
                    .on_press(send(Transport::Alternative(link.item.clone()))),
            );
        }
        versions => {
            shown = true;
            let label = if program.alternatives {
                "Hide versions".to_owned()
            } else {
                format!("Versions ({})", versions.len())
            };
            buttons = buttons.push(
                button(text(label)).on_press(send(Transport::Alternatives)),
            );
        }
    }
    if !shown {
        return base;
    }
    section = section.push(buttons.wrap());
    if program.alternatives && links.len() > 1 {
        let versions =
            links.iter().enumerate().fold(
                column![].spacing(4),
                |rows, (i, link)| {
                    let label = format!(
                        "{}. {} · {}",
                        i + 1,
                        link.title,
                        action(link.video, link.same_timeline)
                    );
                    rows.push(button(text(label)).on_press(send(
                        Transport::Alternative(link.item.clone()),
                    )))
                },
            );
        section = section.push(scrollable(versions).height(160));
    }
    if let Some(tracks) = detail
        .media
        .as_ref()
        .map(|m| &m.cue_tracks)
        .filter(|v| !v.is_empty())
    {
        let mut indexes = row![].spacing(6);
        for (i, track) in tracks.iter().enumerate() {
            let active = if now.track == Some(i as u32) {
                "▶ "
            } else {
                ""
            };
            let label = format!("{active}{} · {}", track.number, track.title);
            indexes = indexes.push(
                button(text(label))
                    .on_press(send(Transport::Index(track.number))),
            );
        }
        section = section.push(iced::widget::scrollable(indexes).direction(
            iced::widget::scrollable::Direction::Horizontal(Default::default()),
        ));
    }
    if program.expanded
        && let Some(window) = program.lineup.queue_page()
    {
        let mut list = column![].spacing(4);
        let start = window.start;
        let end = start + window.rows.len() as u32;
        if start > 0 || end < window.total {
            let show = |offset| send(Transport::QueuePage(offset));
            section = section.push(
                row![
                    button("Earlier").on_press_maybe(
                        start.checked_sub(1).map(|n| show(Some(n))),
                    ),
                    text(format!("{}–{} of {}", start + 1, end, window.total)),
                    button("Later").on_press_maybe(
                        (end < window.total).then(|| show(Some(end))),
                    ),
                    button("Now playing").on_press(show(None)),
                ]
                .spacing(8),
            );
        }
        if let Some(minutes) = cursor.sleep_minutes {
            let timer = if minutes == 0 {
                "Finish this item".to_owned()
            } else {
                format!("Sleep timer · {minutes} min")
            };
            list = list.push(
                row![
                    text(timer),
                    button("Cancel timer")
                        .on_press(send(Transport::Sleep(None))),
                ]
                .spacing(8),
            );
        } else if audio {
            let set = |n| send(Transport::Sleep(Some(n)));
            list = list.push(
                row![
                    text("Sleep timer"),
                    button("Finish this item").on_press(set(0)),
                    button("15 min").on_press(set(15)),
                    button("30 min").on_press(set(30)),
                    button("60 min").on_press(set(60)),
                ]
                .spacing(8),
            );
        }
        if cursor.can_undo {
            list = list.push(
                button("Undo queue edit").on_press(send(Transport::Undo)),
            );
        }
        let mut before = None;
        for item in window.rows {
            let n = item.number;
            let mut line = row![].spacing(6);
            if Some(n) == cursor.current {
                line = line.push(
                    text(format!("Playing · {}", item.title.title))
                        .width(Length::Fill),
                );
            } else {
                line = line.push(
                    button(text(item.title.title))
                        .width(Length::Fill)
                        .on_press_maybe(
                            item.title
                                .available
                                .then(|| send(Transport::Choose(n))),
                        ),
                );
                if item.title.available {
                    line = line.push(
                        button("Play next")
                            .on_press(send(Transport::PlayNext(n))),
                    );
                }
                if let Some(prev) = before {
                    line = line.push(
                        button("Up")
                            .on_press(send(Transport::Earlier(n, prev))),
                    );
                }
                line = line.push(
                    button("Remove").on_press(send(Transport::Remove(n))),
                );
            }
            before = Some(n);
            list = list.push(line);
        }
        section = section.push(scrollable(list).height(210));
    } else if audio
        && program.spectrum
        && !program.show_lyrics
        && !program.alternatives
        && let Some(levels) = state
            .domains
            .player
            .state
            .video_opt
            .as_ref()
            .and_then(|p| p.spectrum())
    {
        if !levels.is_empty() {
            section =
                section.push(spectrum::view(levels, state.window_size.height));
        } else if at.is_some_and(|t| t > 1_500) {
            section = section
                .push(text("No spectrum data from this output").size(15));
        }
    } else if music_video
        && program.show_lyrics
        && !program.alternatives
        && let Some(notes) = detail.media.as_ref()
        && let Some(sheet) = notes.lyric_sheet(program.lyrics.sheet)
    {
        let sheet_index = program.lyrics.sheet;
        if sheet.lines.first().is_some_and(|l| l.at_ms.is_some()) {
            let mut lyrics = row![].spacing(8);
            if !notes.lyric_tracks.is_empty() {
                lyrics = lyrics.push(
                    button(text(notes.lyric_label(sheet_index))).on_press(
                        send(Transport::Lyrics(
                            sheet_index,
                            LyricAction::Language,
                        )),
                    ),
                );
            }
            if let Some(line) =
                now.line.and_then(|i| sheet.lines.get(i as usize))
            {
                lyrics = lyrics.push(text(&line.text).size(22));
            }
            section = section.push(lyrics);
        } else if let Some(words) = program.lyrics.view(notes, &now, |action| {
            send(Transport::Lyrics(sheet_index, action))
        }) {
            section = section.push(words);
        }
    } else if audio
        && !program.alternatives
        && program.show_lyrics
        && let Some(notes) = detail.media.as_ref()
        && let Some(lyrics) = program.lyrics.view(notes, &now, |action| {
            send(Transport::Lyrics(program.lyrics.sheet, action))
        })
    {
        section = section.push(lyrics);
        if program.lyrics.timed(notes) {
            section = section.push(
                row![
                    button("Later").on_press(send(Transport::Offset(-100))),
                    button(text(format!("{} ms", program.adjustment)))
                        .on_press(send(Transport::Offset(0))),
                    button("Earlier").on_press(send(Transport::Offset(100))),
                ]
                .push(
                    notes
                        .viewer
                        .as_ref()
                        .filter(|v| {
                            v.lyric_offset_ms != program.adjustment
                                || !program.lyrics.can_save()
                        })
                        .map(|_| {
                            button(program.lyrics.save_label()).on_press_maybe(
                                program
                                    .lyrics
                                    .can_save()
                                    .then(|| send(Transport::SaveTiming)),
                            )
                        }),
                )
                .spacing(6),
            );
        }
    }
    let inset = if audio { 66.0 } else { 18.0 };
    if audio
        && !program.expanded
        && (!program.spectrum || program.show_lyrics)
        && (!program.show_lyrics
            || detail.media.as_ref().is_none_or(|m| m.lyrics.is_none()))
        && let Some(cover) = detail
            .summary
            .cover_path
            .as_ref()
            .and_then(|path| s.covers.get(path))
    {
        section = section.push(
            image(cover.clone())
                .width(280)
                .height(280)
                .content_fit(iced::ContentFit::Contain),
        );
    }
    let layer = column![
        Space::new().height(inset),
        container(section)
            .padding(16)
            .max_width(760)
            .style(iced::widget::container::dark)
    ];
    Stack::new()
        .push(base)
        .push(container(layer).padding(16).center_x(Length::Fill))
        .into()
}
