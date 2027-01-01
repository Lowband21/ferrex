//! Shared listening layout for authenticated streams and pinned recordings.
//! Each source supplies its own controls, artwork, permissions and history.
use super::*;
use crate::remote::party;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, label, prose, rule, scroll, slider, tone,
};
use ferrex_player_playback::view::format_time;
use iced::{
    Alignment, Size,
    widget::{column, opaque, row},
};

type View<'a> = Element<'a, DomainMessage>;

pub(in super::super) fn volume(
    state: &State,
    k: &Kit,
    wide: bool,
) -> View<'static> {
    let p = &state.domains.player.state;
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

fn timeline(state: &State, k: &Kit) -> View<'static> {
    let p = &state.domains.player.state;
    let duration = p.source_duration.unwrap_or(p.last_valid_duration);
    let ready = duration.is_finite() && duration > 0.;
    let duration = if ready { duration } else { 1. };
    let at = p.last_valid_position.clamp(0., duration);
    let bar = slider(k, 0.0..=duration as f32, at as f32, |v| {
        DomainMessage::Player(PlayerMessage::Seek(f64::from(v)))
    })
    .step(0.1)
    .on_release(DomainMessage::Player(PlayerMessage::SeekRelease))
    .disabled(!ready || !party::transport(state).can_seek(p))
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
pub(in super::super) fn footer<'a>(
    state: &'a State,
    k: &Kit,
    width: f32,
    steps: View<'a>,
    hint: Option<&'a str>,
    outputs: bool,
) -> View<'a> {
    let compact = width < 620.;
    let player = &state.domains.player.state;
    let mut footer = column![].spacing(k.px(8.));
    if let Some(hint) = hint {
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
    let tools = row![volume(state, k, width >= 800.)]
        .push(outputs.then_some(output))
        .spacing(k.px(8.))
        .align_y(Alignment::Center);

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
        .push(timeline(state, k))
        .push(container(transport).center_x(Length::Fill));
    footer.into()
}

pub(in super::super) struct Frame<'a> {
    pub header: View<'a>,
    pub info: View<'a>,
    pub tabs: View<'a>,
    pub pane: Option<View<'a>>,
    pub footer: View<'a>,
    pub background: iced::Background,
}

impl<'a> Frame<'a> {
    pub(in super::super) fn page(
        self,
        k: &Kit,
        size: Size,
        artwork: impl FnOnce(f32) -> View<'a>,
    ) -> View<'a> {
        let Self {
            header,
            info,
            tabs,
            pane: content,
            footer,
            background,
        } = self;
        let width = size.width / k.scale();
        let height = size.height / k.scale();
        let pane = content.is_some();
        let compact = width < 620. || (pane && width < 760.);
        let short = height < 570. && pane;
        let side = if short {
            k.px(48.)
        } else if compact || height < 460. {
            k.px(76.)
        } else {
            k.px((width * if pane { 0.33 } else { 0.55 })
                .min(height - 326.)
                .clamp(104., 420.))
        };
        let art = artwork(side);
        let main: View<'a> = if compact || short {
            column![
                row![art, info]
                    .align_y(Alignment::Center)
                    .spacing(k.px(16.)),
                tabs
            ]
            .push(content)
            .spacing(k.px(if short { 6. } else { 12. }))
            .into()
        } else if let Some(body) = content {
            row![
                column![art, info].width(side).spacing(k.px(16.)),
                column![tabs, body].width(Length::Fill).spacing(k.px(16.))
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
            .padding(k.pad(if short { 2. } else { 14. }, 16.));
        let body = scroll(k, container(center).center_x(Length::Fill))
            .height(Length::Shrink);
        let page = column![
            header,
            rule(tone::seam()),
            container(body).center(Length::Fill),
            container(footer).max_width(k.px(900.))
        ]
        .align_x(Alignment::Center)
        .spacing(k.px(10.));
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
}

pub(in super::super) fn visuals<'a>(
    state: &State,
    k: &Kit,
    size: Size,
    change: impl Fn(audioviz::live::Change) -> DomainMessage,
) -> View<'a> {
    let mut content = column![].spacing(k.px(12.));
    use audioviz::{
        Effect,
        live::{self, Change},
    };
    let settings = live::options(state);
    let height = (size.height * 0.38).clamp(k.px(120.), k.px(360.));
    if !live::supported(state) {
        content = content.push(
            label(
                k,
                "No analysis on this audio output. Music will keep playing.",
            )
            .ink(Ink::Soft),
        );
    } else {
        let mut styles = row![].spacing(k.px(4.));
        for effect in Effect::ALL {
            styles = styles.push(
                action(k, effect.name())
                    .id(format!("visualizer-style-{}", effect as u32))
                    .quiet()
                    .on(settings.effect == effect)
                    .on_press(change(Change::Effect(effect))),
            );
        }
        styles = styles.push(
            action(k, "Expand visualizer")
                .id("visualizer-expand")
                .quiet()
                .only_icon(Icon::Maximize2)
                .on_press(change(Change::Fill(true))),
        );
        content = content.push(styles.wrap());
        if let Some(view) = live::draw(state, height) {
            content = content.push(view);
        } else {
            content = content.push(
                container(label(k, "Listening for audio…").ink(Ink::Soft))
                    .center_x(Length::Fill)
                    .center_y(height),
            );
        }
        let options = row![
            action(k, format!("Color · {}", settings.palette.name()))
                .id("visualizer-palette")
                .quiet()
                .on_press(change(Change::Palette)),
            action(k, format!("Level · {}", settings.sensitivity.name()))
                .id("visualizer-sensitivity")
                .quiet()
                .on_press(change(Change::Sensitivity)),
            action(k, format!("Motion · {}", settings.motion.name()))
                .id("visualizer-motion")
                .quiet()
                .on_press(change(Change::Motion))
        ]
        .spacing(k.px(4.))
        .wrap();
        content = content.push(options);
    }
    content.into()
}

pub(in super::super) struct Large<'a> {
    pub name: &'a str,
    pub byline: String,
    pub art: View<'a>,
    pub footer: View<'a>,
    pub stop: View<'a>,
}

impl<'a> Large<'a> {
    pub(in super::super) fn page(
        self,
        state: &State,
        k: &Kit,
        compact: bool,
        change: impl Fn(audioviz::live::Change) -> DomainMessage,
    ) -> View<'a> {
        use audioviz::live::{self, Change};
        let settings = live::options(state);
        let Self {
            name,
            byline,
            art,
            footer,
            stop,
        } = self;
        let close = action(k, "Return to Now Playing")
            .id("visualizer-shrink")
            .quiet()
            .only_icon(Icon::ArrowLeft)
            .on_press(change(Change::Fill(false)));
        let player = &state.domains.player.state;
        let mut head = row![
            close,
            art,
            column![
                label(k, name).strong().fill(),
                label(k, byline).ink(Ink::Dim).size(Type::Small).fill()
            ]
            .width(Length::Fill),
        ]
        .spacing(k.px(8.))
        .align_y(Alignment::Center);
        if !compact {
            let current = audioviz::Effect::ALL
                .iter()
                .position(|v| *v == settings.effect)
                .unwrap_or(0);
            let next = audioviz::Effect::ALL
                [(current + 1) % audioviz::Effect::ALL.len()];
            head = head.push(
                action(k, settings.effect.name())
                    .icon(Icon::ChevronRight)
                    .quiet()
                    .explained("Next visualizer")
                    .id("visualizer-next-style")
                    .on_press(change(Change::Effect(next))),
            );
        }
        head = head
            .push(
                action(k, "Fullscreen")
                    .quiet()
                    .only_icon(if player.is_fullscreen {
                        Icon::Minimize2
                    } else {
                        Icon::Maximize2
                    })
                    .on_press(DomainMessage::Player(
                        PlayerMessage::ToggleFullscreen,
                    )),
            )
            .push(stop);
        let picture = live::draw(state, Length::Fill).unwrap_or_else(|| {
            container(
                label(
                    k,
                    if player.playback_snapshot().is_some_and(|p| p.is_paused())
                    {
                        "Play to see the visualizer"
                    } else {
                        "Listening for audio…"
                    },
                )
                .ink(Ink::Soft),
            )
            .center(Length::Fill)
            .into()
        });
        let edges = k.pad(10., if compact { 10. } else { 24. });
        let page = column![
            container(head).width(Length::Fill).padding(edges),
            picture,
            container(footer).max_width(k.px(960.)).padding(edges)
        ]
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill);
        opaque(container(page).style(|_| {
            container::Style::default().background(iced::Color::BLACK)
        }))
        .into()
    }
}
