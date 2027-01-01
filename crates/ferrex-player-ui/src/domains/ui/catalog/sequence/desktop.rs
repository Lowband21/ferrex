//! The native player stays mounted under Music. The same checked transport
//! serves the small bar, Now Playing and the video control strip.
use super::*;
use crate::remote::party;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, entry, keyed, label, panel, prose, rule,
    scroll, tone,
};
use ferrex_player_playback::view::format_time;
use iced::widget::column;
use iced::{
    Alignment, Size,
    widget::{Row, opaque, responsive},
};

mod queue;
mod settings;
pub(super) use queue::reveal;

type View<'a> = Element<'a, DomainMessage>;

struct Player<'a> {
    state: &'a State,
    s: &'a Surface,
    k: Kit,
}

impl<'a> Player<'a> {
    fn new(state: &'a State, s: &'a Surface) -> Self {
        Self {
            state,
            s,
            k: state.domains.ui.state.size_provider.kit(),
        }
    }

    fn send(&self, control: Transport) -> DomainMessage {
        msg(Message::Transport(self.s.token(), control))
    }

    fn art(&self, detail: &CatalogDetail, side: f32) -> View<'static> {
        self.s
            .album_view(
                &detail.summary,
                Size::new(side, side),
                detail.album.as_deref(),
            )
            .map(DomainMessage::Ui)
    }

    fn volume(&self, wide: bool) -> View<'static> {
        listening::volume(self.state, &self.k, wide)
    }

    fn steps(&self, cursor: &CatalogWindow, compact: bool) -> View<'static> {
        let k = &self.k;
        let playing = self
            .state
            .domains
            .player
            .state
            .playback_snapshot()
            .is_some_and(|v| v.is_playing());
        let can_play = party::transport(self.state).can_play();
        let (previous, next) = if self.s.playlist_output {
            party::playlist_buttons(self.state).unwrap_or_default()
        } else {
            (
                cursor.index > 0 || cursor.repeat == CatalogRepeat::All,
                cursor.index + 1 < cursor.total
                    || cursor.repeat == CatalogRepeat::All,
            )
        };
        let mut steps = row![].spacing(k.px(4.)).align_y(Alignment::Center);
        if !compact
            && !self.s.playlist_output
            && !play_order_ui::on_programme(self.state)
            && cursor.total > 0
        {
            steps = steps.push(
                action(
                    k,
                    if cursor.shuffled {
                        "Restore order"
                    } else {
                        "Shuffle"
                    },
                )
                .quiet()
                .only_icon(Icon::Shuffle)
                .on(cursor.shuffled)
                .on_press(self.send(Transport::Shuffle)),
            );
        }
        let step = |back: bool, enabled: bool| {
            let (name, sign) = if back {
                ("Previous track", Icon::SkipBack)
            } else {
                ("Next track", Icon::SkipForward)
            };
            action(k, name).only_icon(sign).quiet().on_press_maybe(
                enabled.then(|| self.send(Transport::Step(back))),
            )
        };
        steps = steps
            .push(step(true, previous))
            .push(
                action(k, if playing { "Pause" } else { "Play" })
                    .only_icon(if playing { Icon::Pause } else { Icon::Play })
                    .lead()
                    .id("music-play-pause")
                    .disabled(!can_play)
                    .on_press(self.send(Transport::Pause)),
            )
            .push(step(false, next));
        if !compact
            && !self.s.playlist_output
            && !play_order_ui::on_programme(self.state)
            && cursor.total > 0
        {
            let (name, sign) = match cursor.repeat {
                CatalogRepeat::Off => ("Repeat off", Icon::Repeat),
                CatalogRepeat::All => ("Repeat all", Icon::Repeat),
                CatalogRepeat::One => ("Repeat one", Icon::Repeat1),
            };
            steps = steps.push(
                action(k, name)
                    .only_icon(sign)
                    .quiet()
                    .on(cursor.repeat != CatalogRepeat::Off)
                    .on_press(self.send(Transport::Repeat)),
            );
        }
        steps.into()
    }

    fn stop(&self) -> View<'static> {
        let (title, icon) = if self.s.playlist_output {
            ("Leave group", Icon::LogOut)
        } else {
            ("Stop", Icon::Square)
        };
        action(&self.k, title)
            .only_icon(icon)
            .quiet()
            .on_press(self.send(Transport::Stop))
            .into()
    }
}

fn artist(title: &CatalogTitle, notes: Option<&CatalogNotes>) -> String {
    notes
        .filter(|n| !n.artists.is_empty())
        .map(|n| n.artists.join(" · "))
        .or_else(|| title.byline.clone())
        .unwrap_or_default()
}

pub(in super::super) fn strip<'a>(
    state: &'a State,
    s: &'a Surface,
    d: &'a CatalogDetail,
) -> View<'a> {
    let player = Player::new(state, s);
    let k = &player.k;
    let p = &state.domains.player.state;
    let mut cursor = s.sequence.lineup.window(0, 0);
    play_order_ui::project(state, &mut cursor);
    if let Some(strip) = crate::remote::controller::remote_strip(state) {
        return strip;
    }
    let selector = crate::remote::controller::switcher(
        state,
        crate::remote::controller::Picker::Bar,
    );
    let width = state.window_size.width / k.scale()
        - if selector.is_some() { 44. } else { 0. };
    let mut track = entry(k, d.summary.title.as_str())
        .first()
        .detail(artist(&d.summary, d.media.as_ref()), Ink::Soft)
        .id("music-expand")
        .on_press(player.send(Transport::Expand));
    if width >= 420. {
        track = track.lead(player.art(d, k.px(46.)));
    }
    let duration = p.source_duration.unwrap_or(p.last_valid_duration);
    if duration.is_finite() && duration > 0. {
        track = track.progress(Some(
            (p.last_valid_position / duration).clamp(0., 1.) as f32,
        ));
    }
    let mut line = row![track];
    if let Some(selector) = selector {
        line = line.push(selector);
    }
    line = line
        .push(player.steps(&cursor, true))
        .align_y(Alignment::Center)
        .spacing(k.px(6.));
    if width >= 760. {
        line = line
            .push(
                label(k, format_time(p.last_valid_position))
                    .size(Type::Small)
                    .ink(Ink::Soft)
                    .mono(),
            )
            .push(player.volume(width >= 960.));
    }
    if width >= 660. {
        line = line.push(
            action(k, "Playback settings")
                .only_icon(Icon::SlidersHorizontal)
                .quiet()
                .id("music-dock-settings")
                .on_press(player.send(Transport::Settings)),
        );
    }
    if s.playlist_output {
        line = line.push(
            action(k, "Group controls")
                .only_icon(Icon::Users)
                .quiet()
                .on_press(player.send(Transport::Group)),
        );
    } else if cursor.total > 0 && width >= 480. {
        line = line.push(
            action(k, "Queue")
                .only_icon(Icon::ListMusic)
                .quiet()
                .id("music-open-queue")
                .on_press(player.send(Transport::OpenQueue)),
        );
    }
    panel(line.push(player.stop()))
        .height(Length::Shrink)
        .padding(iced::Padding::ZERO.right(k.px(12.)))
        .edge(ferrex_player_kit::paint::Side::Top, tone::seam_strong())
        .into()
}

pub(super) fn overlay<'a>(
    state: &'a State,
    s: &'a Surface,
    d: &'a CatalogDetail,
    n: &'a CatalogNotes,
    base: View<'a>,
) -> View<'a> {
    let player = &state.domains.player.state;
    if n.video && player.menu_is_open() {
        return base;
    }
    let desktop = Player::new(state, s);
    let view = responsive(move |size| desktop.page(size, d, n));
    Stack::new().push(base).push(view).into()
}

impl<'a> Player<'a> {
    fn credit(
        &self,
        d: &CatalogDetail,
        word: String,
        artist: bool,
    ) -> View<'static> {
        use ferrex_player_kit::{icon, paint::Paint, press};
        let k = &self.k;
        let (kind, name, id) = if artist {
            ("music.artist", "artist", "music-open-artist")
        } else {
            ("music.release", "album", "music-open-album")
        };
        let mut choices =
            d.overview.iter().flat_map(|g| &g.parents).filter(|p| {
                p.available
                    && p.target.library.0.to_string()
                        == d.summary.target.library
                    && p.kind == kind
                    && (!artist
                        || p.title.to_lowercase() == word.to_lowercase())
            });
        let text = label(k, word.clone()).ink(Ink::Soft).fill();
        let text = if artist {
            text.size(Type::Heading)
        } else {
            text
        };
        if let (Some(parent), None) = (choices.next(), choices.next())
            && dock::can_explore(self.state, &d.summary.target.library)
        {
            let row = row![text, icon(k, Icon::ChevronRight).ink(Ink::Dim)]
                .align_y(Alignment::Center)
                .spacing(k.px(4.));
            press(k, row, |status| {
                if status.hovered {
                    Paint::fill(tone::hover())
                } else {
                    Paint::none()
                }
            })
            .named(format!("Open {name} {word}"))
            .id(id)
            .on_press(self.send(Transport::Explore(parent.target.into())))
            .into()
        } else {
            text.into()
        }
    }

    fn page(
        &self,
        size: Size,
        d: &'a CatalogDetail,
        n: &'a CatalogNotes,
    ) -> View<'a> {
        let k = &self.k;
        let p = &self.s.sequence;
        let width = size.width / k.scale();
        let compact = width < 620.;
        let mut cursor = p.lineup.window(0, 0);
        play_order_ui::project(self.state, &mut cursor);
        let cue = cue_clock(self.state)
            .map(|t| n.cue_for(t, p.adjustment, p.lyrics.sheet))
            .unwrap_or_default();
        let tabs = self.tabs(
            n,
            &cursor,
            compact
                || (!n.video
                    && width < 1120.
                    && (p.show_lyrics
                        || p.settings
                        || p.expanded
                        || p.visualizing
                        || p.alternatives)),
        );
        if n.video {
            return self.native(size, n, &cue, tabs);
        }
        if audioviz::live::immersive(self.state) {
            return self.immersive(width, compact, d, n, &cursor);
        }
        let header = self.header(compact, &cursor);
        let title = &d.summary;
        let quality = self.s.audio_kbps.map_or_else(
            || n.quality.clone(),
            |r| format!("AAC · stereo · {r} kbps"),
        );
        let info = if size.height < k.px(570.)
            && (p.expanded
                || p.settings
                || p.alternatives
                || p.show_lyrics
                || p.visualizing)
        {
            column![
                label(k, title.title.as_str())
                    .size(Type::Heading)
                    .strong()
                    .fill(),
                self.credit(d, artist(title, Some(n)), true),
            ]
            .spacing(k.px(3.))
            .width(Length::Fill)
        } else {
            column![
                label(k, title.title.as_str())
                    .size(Type::Statement)
                    .strong()
                    .lines(2)
                    .fill(),
                self.credit(d, artist(title, Some(n)), true),
                d.album.as_ref().map(|album| self.credit(
                    d,
                    album.clone(),
                    false
                )),
                label(k, quality).size(Type::Small).ink(Ink::Dim).fill()
            ]
            .spacing(k.px(4.))
            .width(Length::Fill)
        };
        let pane = p.settings
            || p.expanded
            || p.alternatives
            || !n.cue_tracks.is_empty()
            || (p.show_lyrics && n.lyrics.is_some())
            || (p.visualizing && !p.show_lyrics)
            || cue.skip.is_some();
        let cover = title
            .cover_path
            .as_ref()
            .and_then(|path| self.s.covers.get(path));
        listening::Frame {
            header,
            info: info.into(),
            tabs,
            pane: pane.then(|| self.pane(n, &cue, size)),
            footer: self.footer(width, compact, &cursor),
            background: artwork::wash(cover),
        }
        .page(k, size, |side| self.art(d, side))
    }

    fn native(
        &self,
        size: Size,
        n: &'a CatalogNotes,
        cue: &CatalogCue,
        tabs: View<'static>,
    ) -> View<'a> {
        let k = &self.k;
        let p = &self.s.sequence;
        let player = &self.state.domains.player.state;
        let visible = p.expanded
            || p.alternatives
            || n.video
                && (p.show_lyrics
                    || !n.cue_tracks.is_empty()
                    || cue.skip.is_some());
        if n.video && !player.controls && !visible {
            return Space::new().into();
        }
        let content = {
            let mut content = column![].push(
                (player.controls || p.expanded || p.alternatives)
                    .then_some(tabs),
            );
            if p.show_lyrics
                && !p.expanded
                && !p.alternatives
                && p.lyrics.timed(n)
            {
                if !n.lyric_tracks.is_empty() && player.controls {
                    content = content.push(
                        action(k, n.lyric_label(p.lyrics.sheet))
                            .icon(Icon::Languages)
                            .on_press(self.send(Transport::Lyrics(
                                p.lyrics.sheet,
                                LyricAction::Language,
                            ))),
                    );
                }
                if let Some(line) = cue.line.and_then(|i| {
                    n.lyric_sheet(p.lyrics.sheet)?.lines.get(i as usize)
                }) {
                    content = content.push(prose(
                        k,
                        line.text.as_str(),
                        Type::Title,
                        Ink::Text,
                    ));
                }
                content
            } else {
                content.push(visible.then(|| self.pane(n, cue, size)))
            }
        };
        let sheet = scroll(k, content.spacing(k.px(8.))).height(Length::Shrink);
        let overlay = container(opaque(
            panel(sheet).padding(k.pad(6., 10.)).height(Length::Shrink),
        ))
        .max_width(k.px(680.))
        .max_height((size.height - k.px(225.)).max(k.px(62.)));
        let y = k.px(72.);
        container(overlay)
            .padding(iced::Padding::ZERO.top(y))
            .center_x(Length::Fill)
            .into()
    }

    fn immersive(
        &self,
        width: f32,
        compact: bool,
        d: &'a CatalogDetail,
        n: &'a CatalogNotes,
        cursor: &CatalogWindow,
    ) -> View<'a> {
        let k = &self.k;
        listening::Large {
            name: &d.summary.title,
            byline: artist(&d.summary, Some(n)),
            art: self.art(d, k.px(46.)),
            stop: self.stop(),
            footer: self.footer(width, compact, cursor),
        }
        .page(self.state, k, compact, |change| {
            self.send(Transport::Visualizer(change))
        })
    }

    // Device handoff is an output action, separate from the panels
    // that change the content below. Keep the panel row stable when
    // the order becomes ready to share.
    fn output_action(
        &self,
        cursor: &CatalogWindow,
        compact: bool,
    ) -> Option<View<'static>> {
        if party::active(self.state)
            || self.s.playlist_output
            || cursor.total == 0
        {
            return None;
        }
        let k = &self.k;
        let managed = play_order_ui::owns(self.state);
        let legacy = self.s.controls.resume_queue && !managed;
        let destination = if legacy {
            playback::device_order(self.state)
                .map(|_| self.send(Transport::Devices))
        } else {
            play_order_ui::devices(self.state)
        };
        if !legacy && destination.is_none() {
            return None;
        }
        let devices = action(k, "Play on my devices")
            .quiet()
            .id("music-play-devices")
            .on_press_maybe(destination);
        Some(
            if compact {
                devices.only_icon(Icon::MonitorSpeaker)
            } else {
                devices.icon(Icon::MonitorSpeaker)
            }
            .into(),
        )
    }

    fn header(&self, compact: bool, cursor: &CatalogWindow) -> View<'static> {
        let k = &self.k;
        let player = &self.state.domains.player.state;
        let mut header = row![
            action(k, "Keep listening")
                .only_icon(Icon::ChevronDown)
                .quiet()
                .id("music-minimize")
                .disabled(!self.s.playlist_output && party::active(self.state))
                .on_press(self.send(Transport::Minimize)),
            label(k, "Now playing").strong().size(Type::Heading).fill(),
            self.output_action(cursor, true),
            action(k, "Playback settings")
                .quiet()
                .on(self.s.sequence.settings)
                .id("music-settings")
                .only_icon(Icon::SlidersHorizontal)
                .on_press(self.send(Transport::Settings)),
            action(k, "Fullscreen")
                .quiet()
                .only_icon(if player.is_fullscreen {
                    Icon::Minimize2
                } else {
                    Icon::Maximize2
                })
                .on_press(DomainMessage::Player(
                    PlayerMessage::ToggleFullscreen
                )),
            self.stop()
        ]
        .align_y(Alignment::Center)
        .spacing(k.px(6.));
        if self.s.playlist_output {
            let group = action(k, "Group controls")
                .on_press(self.send(Transport::Group));
            header = header.push(if compact {
                group.only_icon(Icon::Users)
            } else {
                group.icon(Icon::Users)
            });
        }
        header.into()
    }

    fn footer(
        &self,
        width: f32,
        _compact: bool,
        cursor: &CatalogWindow,
    ) -> View<'a> {
        let hint = party::transport(self.state)
            .hint()
            .or(self.s.notice.as_deref());
        listening::footer(
            self.state,
            &self.k,
            width,
            self.steps(cursor, false),
            hint,
            true,
        )
    }

    fn tabs(
        &self,
        n: &CatalogNotes,
        cursor: &CatalogWindow,
        compact: bool,
    ) -> View<'static> {
        let k = &self.k;
        let p = &self.s.sequence;
        let tab = |title: &'static str, glyph| {
            let b = action(k, title);
            if !n.video {
                b.only_icon(glyph)
            } else {
                b.icon(glyph)
            }
        };
        let mut tabs = Row::new().spacing(k.px(6.)).align_y(Alignment::Center);
        if !n.video {
            let artwork = action(k, "Artwork")
                .quiet()
                .on(!p.visualizing
                    && !p.expanded
                    && !p.show_lyrics
                    && !p.settings
                    && !p.alternatives)
                .id("music-artwork")
                .on_press(
                    self.send(Transport::Listening(ListeningPanel::Artwork)),
                );
            tabs = tabs.push(artwork.only_icon(Icon::Disc3));
        }
        if self.s.playlist_output && n.video {
            let (previous, next) =
                party::playlist_buttons(self.state).unwrap_or_default();
            tabs = tabs
                .push(
                    action(k, "Previous track")
                        .only_icon(Icon::SkipBack)
                        .quiet()
                        .on_press_maybe(
                            previous.then(|| self.send(Transport::Step(true))),
                        ),
                )
                .push(
                    action(k, "Group controls")
                        .icon(Icon::Users)
                        .on_press(self.send(Transport::Group)),
                )
                .push(
                    action(k, "Next track")
                        .only_icon(Icon::SkipForward)
                        .quiet()
                        .on_press_maybe(
                            next.then(|| self.send(Transport::Step(false))),
                        ),
                );
        }
        if cursor.total > 0 && !self.s.playlist_output {
            if n.video {
                tabs = tabs
                    .push(
                        action(k, "Previous track")
                            .only_icon(Icon::SkipBack)
                            .quiet()
                            .on_press(self.send(Transport::Step(true))),
                    )
                    .push(
                        action(k, "Next track")
                            .only_icon(Icon::SkipForward)
                            .quiet()
                            .on_press(self.send(Transport::Step(false))),
                    );
            }
            let show = action(
                k,
                format!("Up Next · {} / {}", cursor.index + 1, cursor.total),
            );
            let show = if n.video {
                show.icon(Icon::ListMusic)
            } else {
                show.only_icon(Icon::ListMusic)
            };
            tabs = tabs.push(
                show.quiet()
                    .on(p.expanded && !p.settings && !p.alternatives)
                    .id("music-queue")
                    .on_press(self.send(if n.video {
                        Transport::Panel
                    } else {
                        Transport::Listening(ListeningPanel::UpNext)
                    })),
            );
            if n.video
                && let Some(devices) = self.output_action(cursor, compact)
            {
                tabs = tabs.push(devices);
            }
        }
        if n.lyrics.is_some() {
            tabs = tabs.push(
                tab(
                    if n.video && p.show_lyrics {
                        "Hide lyrics"
                    } else {
                        "Lyrics"
                    },
                    Icon::Mic,
                )
                .quiet()
                .id("music-lyrics")
                .on(p.show_lyrics
                    && !p.expanded
                    && !p.settings
                    && !p.alternatives)
                .on_press(self.send(if n.video {
                    Transport::ShowLyrics
                } else {
                    Transport::Listening(ListeningPanel::Lyrics)
                })),
            );
        }
        if !n.video {
            tabs = tabs.push(
                tab("Visualizer", Icon::AudioLines)
                    .quiet()
                    .id("music-visualizer")
                    .on(p.visualizing
                        && !p.expanded
                        && !p.show_lyrics
                        && !p.settings
                        && !p.alternatives)
                    .on_press(self.send(Transport::Listening(
                        ListeningPanel::Visualizer,
                    ))),
            );
        }
        if !n.related.is_empty()
            && !party::active(self.state)
            && !play_order_ui::on_programme(self.state)
        {
            tabs = tabs.push(
                tab("Versions", Icon::Layers)
                    .quiet()
                    .on(p.alternatives)
                    .on_press(self.send(Transport::Alternatives)),
            );
        }
        // Keep panel buttons at fixed positions when the active panel
        // changes. The heading describes only the open pane.
        if !n.video && !p.settings {
            let heading = if p.alternatives {
                Some("Versions".to_owned())
            } else if p.expanded && !self.s.playlist_output && cursor.total > 0
            {
                Some(format!(
                    "Up Next  ·  {} / {}",
                    cursor.index + 1,
                    cursor.total
                ))
            } else if p.show_lyrics {
                Some("Lyrics".to_owned())
            } else if p.visualizing {
                Some("Visualizer".to_owned())
            } else {
                None
            };
            if let Some(title) = heading {
                return row![label(k, title).strong().fill(), tabs.wrap()]
                    .align_y(Alignment::Center)
                    .spacing(k.px(8.))
                    .into();
            }
        }
        tabs.wrap().into()
    }
}

impl<'a> Player<'a> {
    fn pane(
        &self,
        n: &'a CatalogNotes,
        cue: &CatalogCue,
        size: Size,
    ) -> View<'a> {
        let k = &self.k;
        let p = &self.s.sequence;
        if p.settings && !n.video {
            return self.settings(n, size);
        }
        let mut content = column![].spacing(k.px(12.));
        if p.expanded
            && !self.s.playlist_output
            && let Some(window) = p.lineup.queue_page()
        {
            return self.queue(window, size, n.video);
        }
        if p.alternatives && !party::active(self.state) {
            for link in &n.related {
                let how = match (link.video, link.same_timeline) {
                    (true, true) => "Watch here",
                    (false, true) => "Listen here",
                    (true, false) => "Start video cut",
                    (false, false) => "Start recording",
                };
                content =
                    content.push(
                        entry(k, link.title.as_str())
                            .icon(if link.video {
                                Icon::Video
                            } else {
                                Icon::Music
                            })
                            .detail(how, Ink::Soft)
                            .on_press(self.send(Transport::Alternative(
                                link.item.clone(),
                            ))),
                    );
            }
            return content.into();
        }
        if let Some(marker) = &cue.skip {
            let title = match marker.kind {
                MarkerKind::Opening => "Skip opening",
                MarkerKind::Ending => "Skip ending",
                _ => "Skip recap",
            };
            content = content.push(
                action(k, title)
                    .icon(Icon::FastForward)
                    .on_press(self.send(Transport::Skip)),
            );
        }
        if !n.video && p.visualizing && !p.show_lyrics {
            content = content.push(listening::visuals(
                self.state,
                k,
                size,
                |control| self.send(Transport::Visualizer(control)),
            ));
        } else if p.show_lyrics
            && let Some(lyrics) = p.lyrics.desktop(k, n, cue, |a| {
                self.send(Transport::Lyrics(p.lyrics.sheet, a))
            })
        {
            content = content.push(lyrics);
            if !n.video && p.lyrics.timed(n) {
                let mut timing = row![
                    action(k, "Lyrics later")
                        .only_icon(Icon::Minus)
                        .quiet()
                        .on_press(self.send(Transport::Offset(-100))),
                    action(k, format!("{} ms", p.adjustment))
                        .bare()
                        .explained("Reset lyric timing")
                        .on_press(self.send(Transport::Offset(0))),
                    action(k, "Lyrics earlier")
                        .only_icon(Icon::Plus)
                        .quiet()
                        .on_press(self.send(Transport::Offset(100)))
                ]
                .spacing(k.px(4.));
                if n.viewer.as_ref().is_some_and(|v| {
                    v.lyric_offset_ms != p.adjustment || !p.lyrics.can_save()
                }) {
                    timing = timing.push(
                        action(k, p.lyrics.save_label())
                            .busy(!p.lyrics.can_save())
                            .on_press(self.send(Transport::SaveTiming)),
                    );
                }
                content = content.push(timing.wrap());
            }
        }
        for (index, t) in n.cue_tracks.iter().enumerate() {
            content = content.push(
                entry(k, format!("{} · {}", t.number, t.title))
                    .height(44.)
                    .selected(cue.track == Some(index as u32))
                    .on_press(self.send(Transport::Index(t.number))),
            );
        }
        content.into()
    }
}

#[cfg(test)]
mod tests;
