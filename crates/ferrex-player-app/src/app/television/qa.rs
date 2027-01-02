//! Only built by the explicit tv-shell-qa feature. The driver never mutates
//! State or sends domain messages. A second process can read the QR code
//! from the same rendered pixels a phone would see.
use super::{State, Television};
use crate::app::presets::PlayerScenario;
use anyhow::{Context, Result, bail, ensure};
use ferrex_player_ui::domains::ui::{
    home_rows,
    shell_ui::{Scope, tenfoot::HeaderTarget},
    types::ViewState,
    views::tenfoot::home::TenFootFocusId,
};
use ferrex_tv_shell::{Command, Driver, Remote};
use iced::window::Screenshot;
use std::{
    env, fs,
    path::PathBuf,
    time::{Duration, Instant},
};

#[cfg(all(
    feature = "webos",
    target_os = "linux",
    not(feature = "mpv-vulkan-composited")
))]
mod decoder;

const PAGES: &[&str] = &[
    "SignIn",
    "TenFootHome",
    "Browse",
    "Collections",
    "Account",
    "TenFootDetail",
    "TenFootSeriesDetail",
    "TenFootEpisodeDetail",
    "TenFootSeasonDetailScrolled",
    "TenFootChannelsBrowse",
    "TenFootChannelsCreate",
    "TenFootChannelsLineup",
    "TenFootChannelsTurn",
];

pub(super) fn run(program: Television) -> Result<()> {
    let Ok(case) = env::var("FERREX_TV_QA") else {
        return ferrex_tv_shell::run(program);
    };
    let root = PathBuf::from(
        env::var_os("FERREX_TV_QA_OUTPUT")
            .context("Isolated TV exercise directory required")?,
    );
    ensure!(
        root.is_absolute()
            && root.is_dir()
            && program.config.server_url().starts_with("http://127.0.0.1:"),
        "Use scripts/qa/tv-shell with an isolated profile and a loopback server"
    );
    let mut screen = ferrex_tv_shell::Screen::open(&program)?;
    #[cfg(all(
        feature = "webos",
        target_os = "linux",
        not(feature = "mpv-vulkan-composited")
    ))]
    if case == "decoder" {
        return decoder::run(&mut screen, &root, None);
    }
    let device = case == "device";
    let single = [case.as_str()];
    let cases = if device || case == "gallery" {
        PAGES
    } else {
        &single
    };
    for case in cases {
        let target = match *case {
            "Account" => Some(HeaderTarget::Account),
            "Browse" => Some(HeaderTarget::Browse),
            "Collections" => Some(HeaderTarget::Collections),
            _ => None,
        };
        let scenario = match *case {
            "service" => None,
            _ if target.is_some() => Some(PlayerScenario::TenFootHome),
            _ if PAGES.contains(case) => {
                Some(PlayerScenario::parse(case).context("Unknown TV page")?)
            }
            _ => bail!("Unknown TV exercise"),
        };
        let page = Television {
            config: program.config.clone().with_test_stubs(scenario.is_some()),
            scenario,
        };
        let mut exercise = Exercise {
            root: root.clone(),
            device,
            target,
            scenario,
            step: 0,
            frame: 0,
            start: Instant::now(),
            ready: Instant::now(),
            label: "",
            finished: false,
            anchor: None,
        };
        if let Err(error) = screen.run_with(page, &mut exercise) {
            if device {
                let code = error
                    .chain()
                    .filter_map(|e| e.downcast_ref::<std::io::Error>())
                    .find_map(std::io::Error::raw_os_error)
                    .unwrap_or(0);
                println!(
                    "FAULT page={case} step={} frame={} errno={code}",
                    exercise.step, exercise.frame
                );
            }
            return Err(error);
        }
        ensure!(
            exercise.finished,
            "Player closed during the remote exercise"
        );
    }
    #[cfg(all(
        feature = "webos",
        target_os = "linux",
        not(feature = "mpv-vulkan-composited")
    ))]
    if device {
        let fixtures = env::current_exe()?
            .parent()
            .context("App directory")?
            .join("fixtures");
        decoder::run(&mut screen, &fixtures, Some(&root))?;
    }
    Ok(())
}

struct Exercise {
    device: bool,
    root: PathBuf,
    target: Option<HeaderTarget>,
    scenario: Option<PlayerScenario>,
    step: usize,
    frame: usize,
    start: Instant,
    ready: Instant,
    label: &'static str,
    finished: bool,
    anchor: Option<(TenFootFocusId, f32, uuid::Uuid)>,
}

impl Exercise {
    fn shot(&mut self, label: &'static str) -> Command {
        self.label = label;
        Command::Capture
    }
    fn save_home(&mut self, state: &State) -> Result<()> {
        let home = &state.domains.ui.state.tenfoot_home;
        self.anchor = Some((
            home.focus_id.clone().context("Empty Home focus")?,
            home.scroll_y,
            home_rows::visit(state),
        ));
        Ok(())
    }
    fn returned_home(&self, state: &State) -> bool {
        let ui = &state.domains.ui.state;
        matches!(ui.view, ViewState::Library)
            && ui.scope == Scope::Home
            && !state.domains.search.state.presentation.is_open()
            && self.anchor.as_ref().is_some_and(|(focus, y, visit)| {
                ui.tenfoot_home.focus_id.as_ref() == Some(focus)
                    && (ui.tenfoot_home.scroll_y - *y).abs() < 1.
                    && *visit == home_rows::visit(state)
            })
    }
    fn open_page(
        &mut self,
        state: &State,
        target: HeaderTarget,
    ) -> Result<Command> {
        use ferrex_player_ui::domains::ui::views::tenfoot::{self, Route};
        let header = state.domains.ui.state.tenfoot_shell.header_focus;
        match self.step {
            0 => {
                if header == Some(target) {
                    self.step = 1;
                    return Ok(Command::Press(Remote::Enter));
                }
                Ok(Command::Press(if header.is_none() {
                    Remote::Left
                } else {
                    Remote::Down
                }))
            }
            1 => {
                let loaded = matches!(
                    (target, tenfoot::route(state)),
                    (HeaderTarget::Account, Some(Route::Settings))
                        | (HeaderTarget::Browse, Some(Route::Browse(_)))
                        | (HeaderTarget::Collections, Some(Route::Collections))
                );
                if !loaded {
                    return Ok(Command::Wait);
                }
                self.step = 2;
                Ok(self.shot(target.label()))
            }
            _ => Ok(Command::Done),
        }
    }

    fn home(&mut self, state: &State) -> Result<Command> {
        use Command::{Done, Press, Wait};
        use Remote::*;
        let home = &state.domains.ui.state.tenfoot_home;
        let search = &state.domains.search.state;
        let command = match self.step {
            0 => self.shot("TenFootHome"),
            1..=4 => Press(Down),
            5 => {
                if home.scroll_y <= 0. {
                    return Ok(Wait);
                }
                self.save_home(state)?;
                self.shot("HomeScrolled")
            }
            6 => Press(Search),
            7 if !search.presentation.is_open() => return Ok(Wait),
            7 if !search.tenfoot_keyboard.is_open() => return Ok(Wait),
            7 => Press(Enter),
            8 if search.query.is_empty() => return Ok(Wait),
            8 => self.shot("SearchTyped"),
            9 => Press(Back),
            10 if search.presentation.is_open() => Press(Back),
            10 | 11 => {
                if !self.returned_home(state) {
                    return Ok(Wait);
                }
                self.step = 11;
                self.shot("HomeRestored")
            }
            12..=17 => Press(Up),
            18 if home.scroll_y > 0. => return Ok(Wait),
            18 => self.shot("HomeTop"),
            _ => Done,
        };
        self.step += 1;
        Ok(command)
    }
    fn service(&mut self, state: &State) -> Result<Command> {
        use Command::{Done, Press, Wait};
        use Remote::*;
        let ui = &state.domains.ui.state;
        if !state.is_authenticated {
            let Some(focus) = ui.tenfoot_shell.access.focus.focused() else {
                return Ok(Wait);
            };
            return Ok(match focus.entity.as_str() {
                "phone-sign-in" if self.step == 0 => {
                    self.step = 1;
                    self.shot("SignIn")
                }
                "phone-sign-in" if self.step == 1 => {
                    self.step = 2;
                    Press(Enter)
                }
                "cancel-phone" => self.shot("Pair"),
                "skip-pin" => Press(Enter),
                "quit" => bail!("Sign in with phone unavailable"),
                _ if matches!(state.domains.auth.state.auth_flow,
                    ferrex_player_auth::types::AuthenticationFlow::SettingUpPin{..})=>Press(Down),
                _ if self.step == 2 => Wait,
                _ => Press(Down),
            });
        }
        let ready = home_rows::snapshot(state).is_some_and(|snapshot| {
            snapshot.wire().rows.iter().any(|row| !row.items.is_empty())
        });
        let command = match self.step {
            2 if ready && ui.tenfoot_home.focus_id.is_some() => {
                self.save_home(state)?;
                self.shot("Library")
            }
            3 => Press(Enter),
            4 => {
                let ViewState::MovieDetail { movie_id } = ui.view else {
                    return Ok(Wait);
                };
                if ui.repo_accessor.get(&movie_id).is_err() {
                    return Ok(Wait);
                }
                self.shot("Movie")
            }
            5 => Press(Back),
            6 if self.returned_home(state) => self.shot("LibraryRestored"),
            7 => Done,
            _ => return Ok(Wait),
        };
        self.step += 1;
        Ok(command)
    }
}

impl Driver<State> for Exercise {
    fn next(&mut self, state: &State) -> Result<Command> {
        self.frame += 1;
        ensure!(
            self.start.elapsed() < Duration::from_secs(90),
            "TV exercise timed out at step {} after {} frames (signed in {}, search {}, keyboard {}, Home y {})",
            self.step,
            self.frame,
            state.is_authenticated,
            state.domains.search.state.presentation.is_open(),
            state.domains.search.state.tenfoot_keyboard.is_open(),
            state.domains.ui.state.tenfoot_home.scroll_y
        );
        if self.frame < 5 || Instant::now() < self.ready {
            return Ok(Command::Wait);
        }
        let command = if let Some(target) = self.target {
            self.open_page(state, target)?
        } else {
            match self.scenario {
                Some(PlayerScenario::TenFootHome) => self.home(state)?,
                Some(preset) if self.step == 0 => {
                    self.step = 1;
                    self.shot(preset.as_str())
                }
                Some(_) => Command::Done,
                None => self.service(state)?,
            }
        };
        match command {
            Command::Press(key) if self.device => println!("TRACE key={key:?}"),
            Command::Press(key) => eprintln!("Remote {key:?}"),
            Command::Done => self.finished = true,
            _ => {}
        }
        self.ready = Instant::now() + Duration::from_millis(220);
        Ok(command)
    }

    fn capture(&mut self, frame: Screenshot) -> Result<()> {
        ensure!(
            frame.size.width == 1920
                && frame.size.height == 1080
                && frame.rgba.len() == 1920 * 1080 * 4,
            "Wrong TV capture dimensions"
        );
        let lit = frame
            .rgba
            .chunks_exact(4)
            .filter(|pixel| {
                pixel[3] > 128 && pixel[..3].iter().any(|v| *v > 120)
            })
            .count();
        ensure!(lit > 1000, "Blank TV capture for {}", self.label);
        if self.device || (cfg!(target_arch = "arm") && self.scenario.is_some())
        {
            // The test IPK captures generated scenes in the jail’s tmpfs.
            println!("FRAME page={} bright={lit}", self.label);
            if !self.device {
                return Ok(());
            }
        }
        let next = self.root.join("frame.tmp");
        crate::screenshot::write_png(&next, &frame)?;
        fs::rename(next, self.root.join(format!("{}.png", self.label)))?;
        if self.device {
            println!("TRACE saved={}", self.label);
        }
        eprintln!("Captured {} at 1920x1080, {lit} bright pixels", self.label);
        Ok(())
    }
}
