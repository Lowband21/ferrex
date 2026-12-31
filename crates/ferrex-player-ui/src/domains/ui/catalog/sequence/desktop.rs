//! The native player stays mounted under Music. The same checked transport
//! serves the small bar, Now Playing and the video control strip.
use super::*;
use crate::remote::party;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, entry, keyed, label, panel, prose, rule,
    scroll, slider, tone,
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

    fn art(&self, title: &CatalogTitle, side: f32) -> View<'static> {
        self.s
            .art_view(title, Size::new(side, side))
            .map(DomainMessage::Ui)
    }

    fn volume(&self, wide: bool) -> View<'static> {
        let k = &self.k;
        let p = &self.state.domains.player.state;
        let mute = action(k, if p.is_muted { "Unmute" } else { "Mute" })
            .quiet()
            .only_icon(if p.is_muted {
                Icon::VolumeX
            } else {
                Icon::Volume2
            })
            .on_press(DomainMessage::Player(PlayerMessage::ToggleMute));
        let volume = slider(k, 0.0..=1.0, p.volume as f32, |v| {
            DomainMessage::Player(PlayerMessage::SetVolume(f64::from(v)))
        })
        .step(0.01)
        .width(k.px(if wide { 104. } else { 66. }))
        .id("music-volume");
        row![mute, volume].align_y(Alignment::Center).into()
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
        if !compact && !self.s.playlist_output && cursor.total > 0 {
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
        if !compact && !self.s.playlist_output && cursor.total > 0 {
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

    fn timeline(&self) -> View<'static> {
        let k = &self.k;
        let p = &self.state.domains.player.state;
        let duration = p.source_duration.unwrap_or(p.last_valid_duration);
        let ready = duration.is_finite() && duration > 0.;
        let duration = if ready { duration } else { 1. };
        let at = p.last_valid_position.clamp(0., duration);
        let bar = slider(k, 0.0..=duration as f32, at as f32, |v| {
            DomainMessage::Player(PlayerMessage::Seek(f64::from(v)))
        })
        .step(0.1)
        .on_release(DomainMessage::Player(PlayerMessage::SeekRelease))
        .disabled(!ready || !party::transport(self.state).can_seek(p))
        .id("music-seek");
        let time = |t| label(k, t).mono().size(Type::Small).ink(Ink::Soft);
        row![
            time(format_time(at)),
            bar,
            time(if ready {
                format_time(duration)
            } else {
                "--:--".into()
            })
        ]
        .spacing(k.px(12.))
        .align_y(Alignment::Center)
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
    let cursor = s.sequence.lineup.window(0, 0);
    let width = state.window_size.width / k.scale();
    let mut track = entry(k, d.summary.title.as_str())
        .first()
        .detail(artist(&d.summary, d.media.as_ref()), Ink::Soft)
        .id("music-expand")
        .on_press(player.send(Transport::Expand));
    if width >= 420. {
        track = track.lead(player.art(&d.summary, k.px(46.)));
    }
    let duration = p.source_duration.unwrap_or(p.last_valid_duration);
    if duration.is_finite() && duration > 0. {
        track = track.progress(Some(
            (p.last_valid_position / duration).clamp(0., 1.) as f32,
        ));
    }
    let mut line = row![track, player.steps(&cursor, true)]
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
        let height = size.height / k.scale();
        let compact = width < 620.;
        let cursor = p.lineup.window(0, 0);
        let cue = cue_clock(self.state)
            .map(|t| n.cue_for(t, p.adjustment, p.lyrics.sheet))
            .unwrap_or_default();
        let tabs = self.tabs(n, &cursor, compact);
        if n.video {
            return self.native(size, n, &cue, tabs);
        }
        let header = self.header(compact);
        let title = &d.summary;
        let quality = self.s.audio_kbps.map_or_else(
            || n.quality.clone(),
            |r| format!("AAC · stereo · {r} kbps"),
        );
        let info = column![
            label(k, title.title.as_str())
                .size(Type::Statement)
                .strong()
                .lines(2)
                .fill(),
            self.credit(d, artist(title, Some(n)), true),
            d.album
                .as_ref()
                .map(|album| self.credit(d, album.clone(), false)),
            label(k, quality).size(Type::Small).ink(Ink::Dim).fill()
        ]
        .spacing(k.px(4.))
        .width(Length::Fill);
        let pane = p.settings
            || p.expanded
            || p.alternatives
            || !n.cue_tracks.is_empty()
            || (p.show_lyrics && n.lyrics.is_some())
            || (p.visualizing && !p.show_lyrics)
            || cue.skip.is_some();
        let side = if compact || height < 460. {
            k.px(76.)
        } else {
            k.px((width * if pane { 0.33 } else { 0.55 })
                .min(height - 326.)
                .clamp(104., 420.))
        };
        let art = self.art(title, side);
        let main: View<'a> = if compact || height < 460. {
            column![
                row![art, info]
                    .align_y(Alignment::Center)
                    .spacing(k.px(16.)),
                tabs
            ]
            .push(pane.then(|| self.pane(n, &cue, size)))
            .spacing(k.px(16.))
            .into()
        } else if pane {
            row![
                column![art, info].width(side).spacing(k.px(16.)),
                column![tabs, self.pane(n, &cue, size)]
                    .width(Length::Fill)
                    .spacing(k.px(16.))
            ]
            .spacing(k.px(36.))
            .align_y(Alignment::Center)
            .into()
        } else {
            column![art, container(info).width(side), tabs]
                .spacing(k.px(12.))
                .align_x(Alignment::Center)
                .into()
        };
        let center = container(main)
            .max_width(k.px(1160.))
            .padding(k.pad(14., 16.));
        let body = scroll(k, container(center).center_x(Length::Fill))
            .height(Length::Shrink);
        let footer = self.footer(width, compact, &cursor);
        let page = column![
            header,
            rule(tone::seam()),
            container(body).center(Length::Fill),
            container(footer).max_width(k.px(900.))
        ]
        .align_x(Alignment::Center)
        .spacing(k.px(10.));
        let cover = title
            .cover_path
            .as_ref()
            .and_then(|path| self.s.covers.get(path));
        let background = artwork::wash(cover);
        opaque(
            container(page)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| {
                    container::Style::default().background(background)
                })
                .padding(k.pad(14., if compact { 12. } else { 28. })),
        )
        .into()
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

    fn header(&self, compact: bool) -> View<'static> {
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
        compact: bool,
        cursor: &CatalogWindow,
    ) -> View<'a> {
        let k = &self.k;
        let player = &self.state.domains.player.state;
        let mut footer = column![].spacing(k.px(8.));
        if let Some(hint) = party::transport(self.state)
            .hint()
            .or(self.s.notice.as_deref())
        {
            footer = footer.push(prose(k, hint, Type::Small, Ink::Attention));
        }
        if let Some(status) =
            ferrex_player_playback::view::playback_surface_status(player)
        {
            use ferrex_player_playback::view::PlaybackSurfaceStatus;
            let word = match status {
                PlaybackSurfaceStatus::Loading => "Loading track…",
                _ => status.title(),
            };
            footer = footer.push(prose(k, word, Type::Small, Ink::Soft));
        }
        let output = action(k, "Devices")
            .quiet()
            .only_icon(Icon::Cast)
            .on_press(DomainMessage::Player(PlayerMessage::OpenOutputPicker));
        let tools = row![self.volume(width >= 800.), output]
            .spacing(k.px(8.))
            .align_y(Alignment::Center);
        let steps = self.steps(cursor, false);
        let transport: View<'a> = if compact {
            column![steps, tools].align_x(Alignment::Center).into()
        } else {
            row![
                Space::new().width(Length::Fill),
                steps,
                container(tools).align_right(Length::Fill)
            ]
            .align_y(Alignment::Center)
            .into()
        };
        let footer = footer
            .push(self.timeline())
            .push(container(transport).center_x(Length::Fill));
        footer.into()
    }

    fn tabs(
        &self,
        n: &CatalogNotes,
        cursor: &CatalogWindow,
        compact: bool,
    ) -> View<'static> {
        let k = &self.k;
        let p = &self.s.sequence;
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
            tabs = tabs.push(if compact {
                artwork.only_icon(Icon::Disc3)
            } else {
                artwork.icon(Icon::Disc3)
            });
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
            tabs = tabs.push(
                action(
                    k,
                    format!(
                        "Up Next · {} / {}",
                        cursor.index + 1,
                        cursor.total
                    ),
                )
                .icon(Icon::ListMusic)
                .quiet()
                .on(p.expanded && !p.settings && !p.alternatives)
                .id("music-queue")
                .on_press(self.send(if n.video {
                    Transport::Panel
                } else {
                    Transport::Listening(ListeningPanel::UpNext)
                })),
            );
            if !party::active(self.state) && self.s.controls.resume_queue {
                let devices =
                    action(k, "Play on my devices").quiet().on_press_maybe(
                        playback::device_order(self.state)
                            .map(|_| self.send(Transport::Devices)),
                    );
                tabs = tabs.push(if compact {
                    devices.only_icon(Icon::MonitorSpeaker)
                } else {
                    devices.icon(Icon::MonitorSpeaker)
                });
            }
        }
        if n.lyrics.is_some() {
            tabs = tabs.push(
                action(
                    k,
                    if n.video && p.show_lyrics {
                        "Hide lyrics"
                    } else {
                        "Lyrics"
                    },
                )
                .icon(Icon::Mic)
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
        if !n.video && p.spectrum {
            tabs = tabs.push(
                action(k, "Visualizer")
                    .icon(Icon::AudioLines)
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
        if !n.related.is_empty() && !party::active(self.state) {
            tabs = tabs.push(
                action(k, "Versions")
                    .icon(Icon::Layers)
                    .quiet()
                    .on(p.alternatives)
                    .on_press(self.send(Transport::Alternatives)),
            );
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
            match self
                .state
                .domains
                .player
                .state
                .video_opt
                .as_ref()
                .and_then(|v| v.spectrum())
            {
                Some(levels) if !levels.is_empty() => {
                    content = content.push(spectrum::view(levels, size.height))
                }
                _ => {
                    content = content
                        .push(label(k, "Waiting for spectrum…").ink(Ink::Soft))
                }
            }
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
