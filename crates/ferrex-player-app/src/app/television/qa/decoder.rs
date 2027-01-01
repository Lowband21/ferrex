//! Drive the actual PlaybackSession, UI slot and SDL event path on generated
//! local material. The normal desktop and TV binaries do not include this.
use anyhow::{Context, Result, bail, ensure};
use ferrex_player_playback::{
    contract::{
        BackendRequest, PlaybackSource, PlaybackState, PresenterState,
        SessionGeneration,
    },
    session::PlaybackSession,
    video::open_playback_session,
    webos_presenter::VideoWindow,
};
use ferrex_tv_shell::{Command, Driver, Remote, Screen, TvProgram};
use iced::{
    Color, Element, Length, Program, Settings, Subscription, Task, Theme,
    widget, window,
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

mod tracks;

pub(super) fn run(
    screen: &mut Screen,
    root: &Path,
    frames: Option<&Path>,
) -> Result<()> {
    let _window = VideoWindow::open("org.ferrexmedia.c6.decoder")?;
    let mut played = 0;
    for (index, (name, jump)) in [
        ("avc.mp4", true),
        ("hevc.mkv", false),
        ("hdr.mkv", false),
        ("hlg.mp4", false),
        ("dv5.mp4", false),
        ("dv7.mkv", false),
        ("dv8.mp4", false),
        ("tracks.mkv", false),
    ]
    .into_iter()
    .enumerate()
    {
        let path = root.join(name);
        ensure!(path.is_file(), "Missing generated test file");
        let url = if name == "hdr.mkv"
            && let Ok(port) = std::env::var("FERREX_TV_QA_RECONNECT")
        {
            let port = port.parse::<u16>()?;
            url::Url::parse(&format!("http://127.0.0.1:{port}/{name}"))?
        } else {
            url::Url::from_file_path(&path)
                .map_err(|_| anyhow::anyhow!("Bad fixture path"))?
        };
        let film = Film {
            url,
            generation: index as u64 + 1,
        };
        let mut test = Trial {
            overlay: frames.map(|dir| dir.join(format!("{name}.png"))),
            started: Instant::now(),
            name,
            jump,
            standby: name == "hevc.mkv"
                && std::env::var_os("FERREX_TV_QA_STANDBY").is_some(),
            step: 0,
            frozen: None,
            attached: false,
            video: false,
            audio: false,
            load: 0,
            captured: false,
            finished: false,
            switches: (name == "tracks.mkv").then(tracks::Switches::default),
        };
        println!("MOVIE begin={name}");
        screen.run_with(film, &mut test)?;
        ensure!(test.finished, "Player closed during decoder test");
        played += 1;
    }
    println!("MOVIES finished={played}");
    Ok(())
}
struct Film {
    url: url::Url,
    generation: u64,
}
#[derive(Debug, Clone, Copy)]
enum Message {
    Refresh,
    Key(Remote),
}
struct State {
    session: Result<
        PlaybackSession,
        ferrex_player_playback::contract::PlaybackError,
    >,
}
impl TvProgram for Film {
    fn visibility(&self, state: &mut State, visible: bool) {
        if let Ok(session) = &mut state.session {
            session.set_tv_visible(visible);
        }
    }
    fn remote(
        &self,
        _: &State,
        _: window::Id,
        key: Remote,
        _: bool,
    ) -> Message {
        Message::Key(key)
    }
}
impl Program for Film {
    type State = State;
    type Message = Message;
    type Theme = Theme;
    type Renderer = iced_wgpu::Renderer;
    type Executor = iced::executor::Default;
    fn name() -> &'static str {
        "ferrex_decoder"
    }
    fn settings(&self) -> Settings {
        Settings::default()
    }
    fn window(&self) -> Option<window::Settings> {
        Some(window::Settings::default())
    }
    fn boot(&self) -> (State, Task<Message>) {
        let source = PlaybackSource::new(self.url.clone());
        let session = open_playback_session(
            &source,
            Duration::ZERO,
            SessionGeneration::new(self.generation),
            BackendRequest::Auto,
        );
        (State { session }, Task::none())
    }
    fn title(&self, _: &State, _: window::Id) -> String {
        "Ferrex".into()
    }
    fn theme(&self, _: &State, _: window::Id) -> Option<Theme> {
        Some(Theme::Dark)
    }
    fn subscription(&self, _: &State) -> Subscription<Message> {
        iced::time::every(Duration::from_millis(25)).map(|_| Message::Refresh)
    }
    fn update(&self, state: &mut State, msg: Message) -> Task<Message> {
        if let Ok(session) = &mut state.session {
            session.synchronize_snapshot();
            session.refresh_native_presenter();
            match msg {
                Message::Key(Remote::Pause) => session.set_paused(true),
                Message::Key(Remote::Play) => session.set_paused(false),
                Message::Key(Remote::Enter | Remote::PlayPause) => {
                    session.set_paused(!session.paused())
                }
                Message::Key(Remote::Right) => {
                    if let Err(e) =
                        session.seek(Duration::from_millis(2125), false)
                    {
                        state.session = Err(e);
                    }
                }
                Message::Key(key) => {
                    if let Err(e) = tracks::select(session, key) {
                        state.session = Err(e);
                    }
                }
                _ => (),
            }
        }
        Task::none()
    }
    fn view<'a>(
        &self,
        state: &'a State,
        id: window::Id,
    ) -> Element<'a, Message, Theme, iced_wgpu::Renderer> {
        let Ok(session) = &state.session else {
            return widget::Space::new().into();
        };
        let snapshot = session.snapshot();
        let video = session.widget::<Theme>(Some(id)).map(|_| Message::Refresh);
        let label = widget::container(
            widget::text(format!(
                "Ferrex     {:?}     {:.1} s",
                snapshot.state,
                snapshot.position.as_secs_f32()
            ))
            .size(34)
            .color(Color::WHITE),
        )
        .padding(20)
        .style(|_| {
            widget::container::Style::default()
                .background(Color::from_rgb8(12, 25, 41))
        });
        widget::stack![
            video,
            widget::container(label)
                .padding(65)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(iced::Alignment::End)
        ]
        .into()
    }
}

struct Trial {
    overlay: Option<std::path::PathBuf>,
    name: &'static str,
    jump: bool,
    standby: bool,
    started: Instant,
    step: u8,
    frozen: Option<(f64, Instant)>,
    attached: bool,
    video: bool,
    audio: bool,
    load: u32,
    captured: bool,
    finished: bool,
    switches: Option<tracks::Switches>,
}
impl Driver<State> for Trial {
    fn capture(&mut self, frame: window::Screenshot) -> Result<()> {
        ensure!(
            frame.size.width == 1920 && frame.size.height == 1080,
            "Bad UI dimensions"
        );
        if let Some(check) = &mut self.switches
            && check.capture(&frame)
        {
            return Ok(());
        }
        let clear = frame.rgba.chunks_exact(4).filter(|p| p[3] == 0).count();
        let controls = frame
            .rgba
            .chunks_exact(4)
            .filter(|p| p[3] > 128 && p[1] > 140)
            .count();
        println!("PLANE transparent={clear} controls={controls}");
        ensure!(
            clear > 1_600_000 && controls > 150,
            "TV overlay covers video or has no controls"
        );
        if let Some(path) = self.overlay.take() {
            crate::screenshot::write_png(&path, &frame)?;
        }
        self.captured = true;
        Ok(())
    }
    fn next(&mut self, state: &State) -> Result<Command> {
        let session = state
            .session
            .as_ref()
            .map_err(|e| anyhow::anyhow!("TV session setup: {e}"))?;
        let snapshot = session.snapshot();
        let status = session.tv_status();
        let pos = status.position.unwrap_or(-1.);
        if status.error.is_some()
            || snapshot.last_error.is_some()
            || self.started.elapsed() >= Duration::from_secs(18)
        {
            println!(
                "FAULT stage={} loads={} releases={} video={} audio={} drains={} retries={} clock_ms={:.0} error={:?}",
                self.step,
                status.loads,
                status.releases,
                status.video,
                status.audio,
                status.drains,
                status.retries,
                pos * 1000.,
                status.error
            );
        }
        ensure!(
            self.started.elapsed() < Duration::from_secs(18),
            "Decoder deadline at {} with {:?}, {:?}, {:?}",
            self.step,
            snapshot.state,
            snapshot.presenter,
            status
        );
        if let Some(error) = status.error {
            bail!("Decoder failed: {error}");
        }
        if let Some(e) = &snapshot.last_error {
            bail!("Playback error: {e}");
        }
        if self.load != status.loads {
            let signal = status.signal.unwrap_or("none");
            println!("DECODER load={} signal={signal}", status.loads);
            let expected = match self.name {
                "hdr.mkv" => "HDR10",
                "hlg.mp4" => "HLG",
                "dv5.mp4" => "DV5",
                "dv7.mkv" | "dv8.mp4" => "DV8",
                _ => "SDR",
            };
            ensure!(signal == expected, "Unexpected HDR declaration");
            self.load = status.loads;
            self.video = false;
            self.audio = false;
        }
        self.attached |= snapshot.presenter == PresenterState::Attached;
        self.video |= status.picture_seen;
        self.audio |= status.sound_seen;
        if !self.captured && self.attached && status.playing && pos >= 0.12 {
            return Ok(Command::Capture);
        }
        if let Some(check) = &mut self.switches
            && self.captured
            && !check.complete()
        {
            ensure!(
                snapshot.state != PlaybackState::Ended,
                "Unfinished track exercise"
            );
            return check.advance(session);
        }
        if self.standby {
            match self.step {
                0 if self.captured && status.playing && pos > 1.25 => {
                    self.frozen = Some((pos, Instant::now()));
                    self.step = 1;
                    return Ok(Command::Standby(Duration::from_millis(600)));
                }
                1 if session.paused()
                    && status.releases == 1
                    && !status.playing =>
                {
                    let (_, start) =
                        self.frozen.context("Missing standby time")?;
                    ensure!(
                        start.elapsed() >= Duration::from_millis(580)
                            && status.loads == 1,
                        "Decoder reclaimed while hidden"
                    );
                    self.step = 2;
                    return Ok(Command::Press(Remote::Enter));
                }
                2 if status.loads == 2 && status.playing && pos > 0. => {
                    let (before, _) =
                        self.frozen.context("Missing standby time")?;
                    ensure!(
                        (before - pos).abs() < 1.1,
                        "Lost position on standby"
                    );
                    println!(
                        "STANDBY before_ms={:.0} after_ms={:.0} releases={}",
                        before * 1000.,
                        pos * 1000.,
                        status.releases
                    );
                    self.step = 3;
                }
                _ => (),
            }
        }
        if self.jump {
            match self.step {
                0 if self.captured && status.playing && pos > 0.35 => {
                    self.step = 1;
                    return Ok(Command::Press(Remote::Pause));
                }
                1 if session.paused() && !status.playing && pos > 0. => {
                    self.step = 2;
                    self.frozen = Some((pos, Instant::now()));
                }
                2 if self.frozen.context("Missing pause")?.1.elapsed()
                    > Duration::from_millis(400) =>
                {
                    let drift =
                        (pos - self.frozen.context("Missing pause")?.0).abs();
                    ensure!(drift < 0.05, "Clock advanced while paused");
                    println!("PAUSE drift_ms={:.0}", drift * 1000.);
                    self.step = 3;
                    return Ok(Command::Press(Remote::Play));
                }
                3 if status.playing
                    && pos > self.frozen.context("Missing pause")?.0 + 0.22 =>
                {
                    self.step = 4;
                    return Ok(Command::Press(Remote::Right));
                }
                4 if status.loads >= 2 && pos >= 1.85 && status.playing => {
                    self.step = 5;
                    println!("JUMP ms={:.0}", pos * 1000.);
                }
                _ => (),
            }
        }
        if snapshot.state == PlaybackState::Ended
            && status.releases == status.loads
            && status.loads > 0
        {
            println!(
                "MOVIE end={} loads={} releases={} video={} audio={} picture={} sound={} drains={} stage={} buffer={} stalls={} drops={}",
                self.name,
                status.loads,
                status.releases,
                status.video,
                status.audio,
                u8::from(self.video),
                u8::from(self.audio),
                status.drains,
                self.step,
                status.peak_bytes,
                status.stalls,
                status.dropped
            );
            ensure!(
                self.attached
                    && self.captured
                    && self.audio
                    && self.video
                    && status.drains == 1,
                "No complete presentation"
            );
            ensure!(!self.jump || self.step == 5, "Missing seek or pause");
            ensure!(
                !self.standby || (self.step == 3 && status.loads == 2),
                "Missing standby or resume"
            );
            self.finished = true;
            return Ok(Command::Done);
        }
        Ok(Command::Wait)
    }
}
