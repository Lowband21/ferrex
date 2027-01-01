//! Downloaded recordings use the normal listening shell. A selection here
//! identifies a local occurrence and cannot issue a remote play operation.
use super::super::sequence::{self, listening};
use super::*;
use crate::domains::{
    player::{messages::PlayerMessage, update::update_player},
    ui::views::library_surface::ListeningPanel,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, entry, label, panel, rule, scroll, tone,
};
use ferrex_player_playback::contract::MusicGain;
use iced::{
    Alignment, Element, Length, Size,
    widget::{column, container, responsive, row},
};
use std::time::{Duration, Instant};

type View<'a> = Element<'a, DomainMessage>;
mod pages;
pub(super) use pages::{Labels, labels};

/// Use a random per-open key. A saved title can belong to a private
/// library, so offline media never contributes metadata to the bus.
#[cfg(all(feature = "desktop-integration", target_os = "linux"))]
pub(in super::super) fn local_media_keys(
    state: &State,
) -> Option<(Uuid, bool, bool)> {
    let d = &state.catalog.downloads;
    let r = d.reader.as_ref()?;
    if !d.matches(state)
        || !plays(state)
        || !r.input.valid()
        || r.attempt != state.domains.player.state.playback_attempt
    {
        return None;
    }
    let can = d
        .order
        .as_ref()
        .filter(|o| o.jump.is_none() && !r.input.item.playback.video);
    Some((
        r.page.id,
        can.is_some_and(|o| o.index > 0),
        can.is_some_and(|o| o.index + 1 < o.list.steps.len()),
    ))
}

#[cfg(all(feature = "desktop-integration", target_os = "linux"))]
pub(in super::super) fn local_step(
    state: &State,
    previous: bool,
) -> Option<DomainMessage> {
    let (id, back, next) = local_media_keys(state)?;
    let d = &state.catalog.downloads;
    let at = d.order.as_ref()?.index;
    let target = match previous {
        true if back => at.checked_sub(1)?,
        false if next => at + 1,
        _ => return None,
    };
    Some(event(d.stamp, Event::Listen(id, Control::Select(target))))
}

pub(super) struct Order {
    list: Arc<offline::CatalogLocalOrder>,
    index: usize,
    jump: Option<usize>,
    finish: bool,
    pub(super) reduced: bool,
    timer: Option<(u32, Instant)>,
    pub(super) gain: MusicGain,
}

impl Order {
    pub(super) fn new(list: Arc<offline::CatalogLocalOrder>) -> Option<Self> {
        let index = list.index as usize;
        list.steps.get(index)?;
        Some(Self {
            list,
            index,
            jump: None,
            finish: false,
            reduced: false,
            timer: None,
            gain: Default::default(),
        })
    }

    pub(super) fn current(&self) -> offline::CatalogLocalStep {
        self.list.steps[self.index].clone()
    }

    fn request(&mut self, slot: usize) -> bool {
        if self.jump.is_some()
            || slot == self.index
            || slot >= self.list.steps.len()
        {
            return false;
        }
        self.jump = Some(slot);
        true
    }

    pub(super) fn advance(
        &mut self,
        complete: bool,
    ) -> Option<offline::CatalogLocalStep> {
        // Only an explicit choice can advance after an interruption.
        let next = self
            .jump
            .take()
            .or_else(|| (complete && !self.finish).then_some(self.index + 1))?;
        let step = self.list.steps.get(next)?.clone();
        self.finish = false;
        self.index = next;
        Some(step)
    }

    fn arm(&mut self, minutes: Option<u32>, now: Instant) {
        self.timer = match minutes {
            Some(n @ (15 | 30 | 60)) => {
                Some((n, now + Duration::from_secs(u64::from(n) * 60)))
            }
            None | Some(0) => None,
            _ => return,
        };
        self.finish = minutes == Some(0);
    }

    pub(super) fn due(&mut self, now: Instant) -> bool {
        self.timer.take_if(|(_, at)| now >= *at).is_some()
    }
}

#[derive(Clone, Copy)]
pub enum Control {
    Panel(ListeningPanel),
    Settings(bool),
    Level,
    Select(usize),
    Page(usize),
    Visual(audioviz::live::Change),
    Sleep(Option<u32>),
    Offset(i32),
}

pub(super) struct Page {
    id: Uuid,
    pub(super) panel: ListeningPanel,
    settings: bool,
    slots: pages::Slots,
    pub(super) offset: i32,
    notice: Option<String>,
}

impl Page {
    pub(super) fn for_item(state: &State, item: &CatalogDownload) -> Self {
        let key = format!("{}:{}", item.server, item.account);
        let selected = if state.interface_mode.is_tenfoot() {
            ListeningPanel::Lyrics
        } else {
            sequence::panels::for_profile(state, &key)
        };
        let media = item.media.as_ref();
        let panel = if selected == ListeningPanel::Lyrics
            && media.is_none_or(|n| n.lyrics.is_none())
        {
            ListeningPanel::UpNext
        } else {
            selected
        };
        let offset = media
            .and_then(|m| m.viewer.as_ref())
            .map_or(0, |v| v.lyric_offset_ms);
        Self {
            id: Uuid::new_v4(),
            panel,
            settings: false,
            slots: pages::Slots::default(),
            offset,
            notice: None,
        }
    }
    #[cfg(test)]
    pub(super) fn assert_control(&self, key: &str) {
        assert_eq!(
            self.settings,
            key == "music-settings",
            "offline panel after {key}"
        );
        let expected = match key {
            "music-queue" => ListeningPanel::UpNext,
            "music-lyrics" => ListeningPanel::Lyrics,
            _ => ListeningPanel::Artwork,
        };
        assert_eq!(self.panel, expected, "offline panel after {key}");
    }
    pub(super) fn timed(&self) -> bool {
        !self.settings && self.panel == ListeningPanel::Lyrics
    }
}

fn current(state: &State) -> Option<&reader::Reader> {
    let d = &state.catalog.downloads;
    if !d.matches(state) || !plays(state) {
        return None;
    }
    d.reader.as_ref().filter(|r| {
        r.attempt == state.domains.player.state.playback_attempt
            && !r.input.item.playback.video
            && r.input.valid()
    })
}

pub(in super::super) fn profile(state: &State) -> Option<String> {
    let item = &current(state)?.input.item;
    Some(format!("{}:{}", item.server, item.account))
}

pub(in super::super) fn analysis_id(state: &State) -> Option<Uuid> {
    let p = &current(state)?.page;
    (!p.settings && p.panel == ListeningPanel::Visualizer).then_some(p.id)
}

pub(in super::super) fn unsupported(state: &mut State) {
    if let Some(r) = &mut state.catalog.downloads.reader {
        r.page.panel = ListeningPanel::Artwork;
        r.page.notice = Some(
            "Visualizer unavailable on this output. Playback will continue."
                .into(),
        );
    }
}

pub(super) fn apply(
    state: &mut State,
    id: Uuid,
    control: Control,
) -> DomainUpdateResult {
    if current(state).is_none_or(|r| r.page.id != id) {
        return none();
    }
    let d = &mut state.catalog.downloads;
    let (Some(order), Some(reader)) = (&mut d.order, &mut d.reader) else {
        return none();
    };
    match control {
        Control::Settings(show) => reader.page.settings = show,
        Control::Level => {
            let next = order.gain.next_mode();
            if let Some(session) = state.domains.player.state.video_opt.as_mut()
                && session.snapshot().target.is_audio_only()
            {
                match session.set_music_gain(next) {
                    Ok(()) => {
                        order.gain = next;
                        reader.page.notice = None;
                    }
                    Err(failure) => reader.page.notice = Some(failure.message),
                }
            }
        }
        Control::Panel(choice) => {
            if choice == ListeningPanel::Lyrics
                && reader
                    .input
                    .item
                    .media
                    .as_ref()
                    .is_none_or(|n| n.lyrics.is_none())
            {
                return none();
            }
            reader.page.settings = false;
            reader.page.panel = choice;
            reader.page.notice = None;
            let item = &reader.input.item;
            let key = format!("{}:{}", item.server, item.account);
            return done(sequence::panels::remember(state, key, choice));
        }
        Control::Offset(delta) => {
            let offset = &mut reader.page.offset;
            *offset = if delta == 0 {
                0
            } else {
                offset.saturating_add(delta).clamp(-30000, 30000)
            };
        }
        Control::Visual(change) => {
            return done(audioviz::live::change(state, change));
        }
        Control::Page(at) => {
            if reader.page.panel != ListeningPanel::UpNext
                || reader.page.settings
            {
                return none();
            }
            if let Some(store) = d.store.clone() {
                return done(reader.page.fetch(d.stamp, store, order, at));
            }
        }
        Control::Select(slot) => {
            if order.request(slot) {
                return update_player(state, PlayerMessage::Stop);
            }
        }
        Control::Sleep(minutes) => order.arm(minutes, Instant::now()),
    }
    none()
}

pub(super) fn view(state: &State) -> Option<View<'_>> {
    let r = current(state)?;
    let order = state.catalog.downloads.order.as_ref()?;
    Some(responsive(move |size| page(state, r, order, size)).into())
}
fn steps(
    state: &State,
    k: &Kit,
    order: &Order,
    send: impl Fn(Control) -> DomainMessage,
) -> View<'static> {
    let p = &state.domains.player.state;
    let play = |message| DomainMessage::Player(message);
    let playing = p.playback_snapshot().is_some_and(|s| s.is_playing());
    let steps = row![
        action(k, "Previous track")
            .quiet()
            .only_icon(Icon::SkipBack)
            .on_press_maybe(
                order
                    .index
                    .checked_sub(1)
                    .map(|at| send(Control::Select(at)))
            ),
        action(k, if playing { "Pause" } else { "Play" })
            .lead()
            .id("music-play-pause")
            .only_icon(if playing { Icon::Pause } else { Icon::Play })
            .on_press(play(PlayerMessage::PlayPause)),
        action(k, "Next track")
            .quiet()
            .only_icon(Icon::SkipForward)
            .id("saved-next")
            .on_press_maybe(
                (order.index + 1 < order.list.steps.len())
                    .then(|| send(Control::Select(order.index + 1)))
            ),
    ]
    .spacing(k.px(4.))
    .align_y(Alignment::Center);
    steps.into()
}

fn artwork_for(r: &reader::Reader, side: f32) -> View<'static> {
    let copy = &r.input.item;
    super::super::view::scoped_cover(
        &copy.title,
        Size::new(side, side),
        r.input.cover.as_ref(),
        false,
        copy.album.as_deref(),
    )
    .map(DomainMessage::Ui)
}

fn page<'a>(
    state: &'a State,
    r: &'a reader::Reader,
    order: &'a Order,
    size: Size,
) -> View<'a> {
    let k = &state.domains.ui.state.size_provider.kit();
    let width = size.width / k.scale();
    let compact = width < 620.;
    let p = &state.domains.player.state;
    let copy = &r.input.item;
    let notes = copy.media.as_ref();
    let name = copy.title.title.as_str();
    let byline = notes
        .filter(|n| !n.artists.is_empty())
        .map(|n| n.artists.join(" · "))
        .or_else(|| copy.title.byline.clone())
        .unwrap_or_default();
    let stamp = state.catalog.downloads.stamp;
    let send = |command| event(stamp, Event::Listen(r.page.id, command));
    let play = |message| DomainMessage::Player(message);
    let stop = action(k, "Stop")
        .quiet()
        .only_icon(Icon::Square)
        .on_press(play(PlayerMessage::Stop));
    let cover = r.input.cover.as_ref();
    let show = |side: f32| artwork_for(r, side);
    let footer = listening::footer(
        state,
        k,
        width,
        steps(state, k, order, send),
        r.page.notice.as_deref(),
        false,
    );
    let change = |control| send(Control::Visual(control));
    if audioviz::live::immersive(state) {
        return listening::Large {
            name,
            byline,
            art: show(k.px(46.)),
            footer,
            stop: stop.into(),
        }
        .page(state, k, compact, change);
    }
    let header = row![
        state.is_authenticated.then(|| action(k, "Keep listening")
            .quiet()
            .only_icon(Icon::ChevronDown)
            .id("music-minimize")
            .on_press(DomainMessage::Ui(
                crate::domains::ui::shell_ui::UiShellMessage::NavigateBack
                    .into()
            ))),
        label(k, "Now playing").strong().size(Type::Heading).fill(),
        action(k, "Playback settings")
            .quiet()
            .id("music-settings")
            .only_icon(Icon::SlidersHorizontal)
            .on(r.page.settings)
            .on_press(send(Control::Settings(!r.page.settings))),
        action(k, "Fullscreen")
            .quiet()
            .only_icon(if p.is_fullscreen {
                Icon::Minimize2
            } else {
                Icon::Maximize2
            })
            .on_press(play(PlayerMessage::ToggleFullscreen)),
        stop,
    ]
    .spacing(k.px(6.))
    .align_y(Alignment::Center);
    let quality = copy
        .playback
        .audio_kbps
        .map(|v| format!("AAC · stereo · {v} kbps"))
        .or_else(|| {
            notes
                .map(|m| m.quality.clone())
                .filter(|q| !q.trim().is_empty())
        });
    let info = column![
        label(k, name)
            .size(Type::Statement)
            .strong()
            .lines(2)
            .fill(),
        (!byline.is_empty())
            .then(|| label(k, byline).ink(Ink::Soft).lines(2).fill()),
        copy.album
            .as_deref()
            .map(|album| label(k, album).ink(Ink::Soft).lines(2).fill()),
        label(
            k,
            quality.map_or_else(
                || "Downloaded".into(),
                |q| format!("Downloaded · {q}")
            )
        )
        .ink(Ink::Dim)
        .size(Type::Small)
        .fill()
    ]
    .spacing(k.px(4.))
    .width(Length::Fill);
    let mut tabs = row![].spacing(k.px(6.)).align_y(Alignment::Center);
    for (choice, id, caption, sign) in [
        (
            ListeningPanel::Artwork,
            "music-artwork",
            "Artwork",
            Icon::Disc3,
        ),
        (
            ListeningPanel::UpNext,
            "music-queue",
            "Up next",
            Icon::ListMusic,
        ),
        (ListeningPanel::Lyrics, "music-lyrics", "Lyrics", Icon::Mic),
        (
            ListeningPanel::Visualizer,
            "music-visualizer",
            "Visualizer",
            Icon::AudioLines,
        ),
    ] {
        if choice == ListeningPanel::Lyrics
            && notes.is_none_or(|m| m.lyrics.is_none())
        {
            continue;
        }
        let button = action(k, caption)
            .id(id)
            .quiet()
            .on(r.page.panel == choice && !r.page.settings)
            .on_press(send(Control::Panel(choice)));
        tabs = tabs.push(if compact {
            button.only_icon(sign)
        } else {
            button.icon(sign)
        });
    }
    let pane = if r.page.settings {
        let mut choices = row![].spacing(k.px(4.));
        let timer = if order.finish {
            Some(0)
        } else {
            order.timer.map(|t| t.0)
        };
        for (minutes, word) in [
            (None, "Off"),
            (Some(0), "End of track"),
            (Some(15), "15 min"),
            (Some(30), "30 min"),
            (Some(60), "60 min"),
        ] {
            choices = choices.push(
                action(k, word)
                    .quiet()
                    .on(timer == minutes)
                    .on_press(send(Control::Sleep(minutes))),
            );
        }
        let settings = column![
            row![
                label(k, "Playback settings").strong().fill(),
                action(k, "Close settings")
                    .quiet()
                    .only_icon(Icon::X)
                    .id("music-close-settings")
                    .on_press(send(Control::Settings(false)))
            ]
            .align_y(Alignment::Center),
            rule(tone::seam()),
            row![
                label(k, "Normalization").fill(),
                action(k, order.gain.label())
                    .quiet()
                    .disabled(
                        !p.playback_snapshot()
                            .is_some_and(|s| s.target.is_audio_only())
                    )
                    .on_press(send(Control::Level))
            ]
            .align_y(Alignment::Center),
            label(k, "Sleep timer").ink(Ink::Soft).size(Type::Small),
            choices.wrap(),
            label(
                k,
                if order.list.steps[order.index].independent.is_some() {
                    "Independent · position saved on this device"
                } else {
                    "Saved on this device"
                }
            )
            .size(Type::Small)
            .ink(Ink::Dim)
            .lines(2)
            .fill()
        ]
        .spacing(k.px(10.));
        // Give the scrolling settings pane definite bounds, as in the online player.
        let height = (size.height - k.px(330.)).clamp(k.px(170.), k.px(400.));
        Some(
            panel(scroll(k, settings).height(Length::Shrink))
                .padding(k.pad(12., 16.))
                .height(height)
                .into(),
        )
    } else {
        match r.page.panel {
            ListeningPanel::Artwork => None,
            ListeningPanel::Visualizer => {
                Some(listening::visuals(state, k, size, change))
            }
            ListeningPanel::Lyrics => notes.and_then(|n| {
                let sheet = r.lyrics.sheet;
                let at = sequence::cue_clock(state).unwrap_or_default();
                let cue = n.cue_for(at, r.page.offset, sheet);
                let text = r.lyrics.desktop(k, n, &cue, |a| {
                    event(stamp, Event::Lyrics(r.attempt, sheet, a))
                })?;
                let timing = r.lyrics.timed(n).then(|| {
                    row![
                        action(k, "Lyrics later")
                            .quiet()
                            .only_icon(Icon::Minus)
                            .on_press(send(Control::Offset(-100))),
                        action(k, format!("{} ms", r.page.offset))
                            .bare()
                            .explained("Reset for this play")
                            .on_press(send(Control::Offset(0))),
                        action(k, "Lyrics earlier")
                            .quiet()
                            .only_icon(Icon::Plus)
                            .on_press(send(Control::Offset(100))),
                    ]
                    .spacing(k.px(4.))
                });
                Some(column![text, timing].spacing(k.px(10.)).into())
            }),
            ListeningPanel::UpNext => {
                Some(pages::view(k, r, order, size, send))
            }
        }
    };
    listening::Frame {
        header: header.into(),
        info: info.into(),
        tabs: tabs.wrap().into(),
        pane,
        footer,
        background: artwork::wash(cover),
    }
    .page(k, size, show)
}

// A local copy never becomes a remote output. Only the compact
// selector can switch to controlling another, already-running session.
pub(crate) fn strip(
    state: &State,
    restore: DomainMessage,
) -> Option<View<'static>> {
    let d = &state.catalog.downloads;
    let order = d.order.as_ref()?;
    let r = current(state)?;
    let k = &state.domains.ui.state.size_provider.kit();
    let p = &state.domains.player.state;
    use crate::remote::controller::{self, Picker};
    if let Some(remote) = controller::remote_strip(state) {
        return Some(remote);
    }
    let selector = controller::switcher(state, Picker::Bar);
    let width = state.window_size.width / k.scale()
        - if selector.is_some() { 44. } else { 0. };
    let copy = &r.input.item;
    let send = |command| event(d.stamp, Event::Listen(r.page.id, command));
    let artist = copy
        .media
        .as_ref()
        .filter(|m| !m.artists.is_empty())
        .map(|m| m.artists.join(" · "))
        .or_else(|| copy.title.byline.clone())
        .unwrap_or_else(|| "Downloaded".into());
    let mut track = entry(k, copy.title.title.clone())
        .first()
        .detail(artist, Ink::Soft)
        .id("playback-restore")
        .on_press(restore);
    let duration = p.source_duration.unwrap_or(p.last_valid_duration);
    if duration.is_finite() && duration > 0. {
        track = track.progress(Some(
            (p.last_valid_position / duration).clamp(0., 1.) as f32,
        ));
    }
    if width >= 420. {
        track = track.lead(artwork_for(r, k.px(46.)));
    }
    let mut line = row![track, selector, steps(state, k, order, send)]
        .align_y(Alignment::Center)
        .spacing(k.px(6.));
    if width >= 760. {
        line = line.push(listening::volume(state, k, width >= 960.));
    }
    line = line.push(
        action(k, "Stop")
            .only_icon(Icon::Square)
            .quiet()
            .on_press(DomainMessage::Player(PlayerMessage::Stop)),
    );
    Some(
        panel(line)
            .height(Length::Shrink)
            .padding(iced::Padding::ZERO.right(k.px(12.)))
            .edge(ferrex_player_kit::paint::Side::Top, tone::seam_strong())
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn order() -> Order {
        let steps = ["first", "next", "first"]
            .into_iter()
            .enumerate()
            .map(|(i, key)| offline::CatalogLocalStep {
                key: key.into(),
                slot: (3 * i) as u32,
                independent: Some("a".into()),
            })
            .collect();
        Order::new(Arc::new(offline::CatalogLocalOrder { steps, index: 0 }))
            .unwrap()
    }
    #[test]
    fn repeats_use_the_original_granted_slot_and_only_advance_on_confirmed_end()
    {
        let mut session = order();
        assert!(session.advance(false).is_none());
        assert_eq!(session.current().slot, 0);
        assert!(!session.request(3));
        assert!(session.request(2));
        assert!(!session.request(1));
        let chosen = session.advance(false).unwrap();
        assert_eq!(
            (
                chosen.key.as_str(),
                chosen.slot,
                chosen.independent.as_deref()
            ),
            ("first", 6, Some("a"))
        );
        assert!(session.advance(true).is_none());
        assert!(session.request(0));
        assert_eq!(session.advance(false).unwrap().slot, 0);
        assert_eq!(session.advance(true).unwrap().slot, 3);
    }

    #[test]
    fn sleep_stays_on_this_device_and_fires_only_once() {
        let now = Instant::now();
        let mut session = order();
        session.arm(Some(15), now);
        assert_eq!(session.advance(true).unwrap().slot, 3);
        assert!(!session.due(now + Duration::from_secs(899)));
        assert!(session.due(now + Duration::from_secs(900)));
        assert!(!session.due(now + Duration::from_secs(901)));
        session.arm(Some(0), now);
        assert!(session.advance(true).is_none());
        session.arm(None, now);
        assert_eq!(session.advance(true).unwrap().slot, 6);
    }
}
