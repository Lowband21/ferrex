//! App-owned compatibility identity for SteamOS's Xwayland window-ready list.
//!
//! Ferrex keeps rendering and receiving input through its native Wayland root.
//! Gamescope 3.16.30.1 reports only Xwayland windows to Steam's focusable list.
//! A normal, non-input identity window lets Steam recognize the running app.

use x11rb::{
    connection::Connection,
    properties::WmHints,
    protocol::{
        Event,
        xproto::{
            AtomEnum, ConnectionExt, CreateWindowAux, EventMask, PropMode,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

pub(super) fn gaming_mode() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
        desktop
            .split(':')
            .any(|part| part.eq_ignore_ascii_case("gamescope"))
    })
}

fn app_id(
    app: Option<&str>,
    game: Option<&str>,
) -> Result<Option<u32>, String> {
    let app = app
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u32>())
        .transpose()
        .map_err(|_| "invalid SteamAppId")?
        .filter(|id| *id != 0);
    let shortcut = game
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u64>())
        .transpose()
        .map_err(|_| "invalid SteamGameId")?
        .filter(|id| id & 0xffff_ffff == 0x0200_0000)
        .map(|id| (id >> 32) as u32)
        .filter(|id| *id != 0);
    if let (Some(app), Some(shortcut)) = (app, shortcut) {
        if app != shortcut {
            return Err("Steam's app and shortcut identities disagree".into());
        }
    }
    Ok(shortcut.or(app))
}

#[derive(Debug)]
pub(super) struct Identity {
    connection: RustConnection,
    window: u32,
    protocols: u32,
    delete: u32,
    focus: FocusMonitor,
    app: u32,
}

/// Steam's root Xwayland publishes focus ownership; applications normally use
/// another Xwayland server. Never interpret a missing app-root property as a
/// platform focus loss. Each server also has its own atom namespace.
#[derive(Debug)]
struct FocusMonitor {
    connection: RustConnection,
    root: u32,
    atom: u32,
}
impl FocusMonitor {
    fn discover() -> Result<Self, Box<dyn std::error::Error>> {
        Self::from_displays(&Self::local_displays())
    }
    fn local_displays() -> Vec<String> {
        let mut displays = Vec::new();
        if let Ok(display) = std::env::var("DISPLAY") {
            displays.push(display);
        }
        let mut local = std::collections::BTreeSet::new();
        if let Ok(entries) = std::fs::read_dir("/tmp/.X11-unix") {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name();
                if let Some(number) =
                    name.to_str().and_then(|name| name.strip_prefix('X'))
                    && !number.is_empty()
                    && number.bytes().all(|c| c.is_ascii_digit())
                {
                    local.insert(format!(":{number}"));
                }
            }
        }
        // Flatpak mounts only the selected filesystem socket, while its shared
        // network namespace still permits authenticated abstract X11 sockets.
        // Retain only local X11 listener names, never unrelated socket data.
        if let Ok(sockets) = std::fs::read_to_string("/proc/net/unix") {
            for line in sockets.lines() {
                if let Some(number) = line
                    .split_whitespace()
                    .last()
                    .and_then(|path| path.strip_prefix("@/tmp/.X11-unix/X"))
                    && !number.is_empty()
                    && number.bytes().all(|c| c.is_ascii_digit())
                {
                    local.insert(format!(":{number}"));
                }
            }
        }
        for display in local.into_iter().take(16) {
            if !displays.contains(&display) {
                displays.push(display);
            }
        }
        displays
    }
    fn from_displays(
        displays: &[String],
    ) -> Result<Self, Box<dyn std::error::Error>> {
        for display in displays {
            let Ok((connection, screen)) = x11rb::connect(Some(display)) else {
                continue;
            };
            let root = connection.setup().roots[screen].root;
            let atom = connection
                .intern_atom(true, b"GAMESCOPE_FOCUSED_APP")?
                .reply()?
                .atom;
            if atom == 0 {
                continue;
            }
            let reply = connection
                .get_property(false, root, atom, AtomEnum::CARDINAL, 0, 1)?
                .reply()?;
            if reply.type_ == u32::from(AtomEnum::CARDINAL)
                && reply.format == 32
            {
                log::info!("SteamOS controller focus backchannel: {display}");
                return Ok(Self {
                    connection,
                    root,
                    atom,
                });
            }
        }
        Err("Gamescope's Steam focus backchannel is unavailable on accessible local displays".into())
    }
    fn owner(&self) -> Result<Option<u32>, String> {
        let reply = self
            .connection
            .get_property(false, self.root, self.atom, AtomEnum::CARDINAL, 0, 1)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        Ok(reply.value32().and_then(|mut values| values.next()))
    }
    fn display_pixels(&self) -> Result<iced::Size, String> {
        let geometry = self
            .connection
            .get_geometry(self.root)
            .map_err(|error| error.to_string())?
            .reply()
            .map_err(|error| error.to_string())?;
        Ok(iced::Size::new(
            f32::from(geometry.width),
            f32::from(geometry.height),
        ))
    }
}

impl Identity {
    pub(super) fn from_environment() -> Result<Option<Self>, String> {
        if !gaming_mode() {
            return Ok(None);
        }
        let app = std::env::var("SteamAppId").ok();
        let game = std::env::var("SteamGameId").ok();
        let Some(app) = app_id(app.as_deref(), game.as_deref())? else {
            return Ok(None);
        };
        Self::connect(app).map(Some).map_err(|error| {
            format!("SteamOS window identity failed (the package needs X11 and Wayland access): {error}")
        })
    }

    fn connect(app: u32) -> Result<Self, Box<dyn std::error::Error>> {
        let (connection, screen) = x11rb::connect(None)?;
        let root = &connection.setup().roots[screen];
        let window = connection.generate_id()?;
        connection
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                window,
                root.root,
                0,
                0,
                64,
                64,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(root.black_pixel)
                    .event_mask(EventMask::STRUCTURE_NOTIFY),
            )?
            .check()?;
        let atom = |name: &[u8]| -> Result<u32, Box<dyn std::error::Error>> {
            Ok(connection.intern_atom(false, name)?.reply()?.atom)
        };
        let steam = atom(b"STEAM_GAME")?;
        let protocols = atom(b"WM_PROTOCOLS")?;
        let delete = atom(b"WM_DELETE_WINDOW")?;
        connection
            .change_property32(
                PropMode::REPLACE,
                window,
                steam,
                AtomEnum::CARDINAL,
                &[app],
            )?
            .check()?;
        connection
            .change_property32(
                PropMode::REPLACE,
                window,
                protocols,
                AtomEnum::ATOM,
                &[delete],
            )?
            .check()?;
        connection
            .change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                b"Ferrex Player",
            )?
            .check()?;
        // Never claim keyboard focus, raise a window, or set always-on-top.
        WmHints {
            input: Some(false),
            ..Default::default()
        }
        .set(&connection, window)?
        .check()?;
        // Do not publish getpid() as _NET_WM_PID: inside Flatpak it is a
        // namespace PID. Gamescope can obtain the actual client PID via XRes.
        connection.map_window(window)?.check()?;
        connection.flush()?;
        let focus = FocusMonitor::discover()?;
        log::info!(
            "SteamOS window identity ready: steam_app={app}, window={window}"
        );
        Ok(Self {
            connection,
            window,
            protocols,
            delete,
            focus,
            app,
        })
    }

    /// Gamescope's controller owner differs from its graphics and text focus.
    pub(super) fn controller_focused(&self) -> Result<bool, String> {
        Ok(self.focus.owner()? == Some(self.app))
    }

    /// The same positively identified Gamescope server that owns Steam input
    /// advertises its current output geometry. No app/helper-window bounds.
    pub(super) fn display_pixels(&self) -> Result<iced::Size, String> {
        self.focus.display_pixels()
    }

    pub(super) fn close_requested(&self) -> Result<bool, String> {
        while let Some(event) = self
            .connection
            .poll_for_event()
            .map_err(|e| e.to_string())?
        {
            match event {
                Event::ClientMessage(event)
                    if event.window == self.window
                        && event.type_ == self.protocols
                        && event.data.as_data32()[0] == self.delete =>
                {
                    return Ok(true);
                }
                Event::DestroyNotify(event) if event.window == self.window => {
                    return Ok(true);
                }
                _ => {}
            }
        }
        Ok(false)
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        let _ = self.connection.destroy_window(self.window);
        let _ = self.connection.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_identity_matches_the_observed_steam_launch_and_never_guesses_zero()
     {
        assert_eq!(
            app_id(Some("3696929842"), Some("15878192767030001664")),
            Ok(Some(3696929842))
        );
        assert_eq!(
            app_id(Some("0"), Some("15878192767030001664")),
            Ok(Some(3696929842))
        );
        assert_eq!(app_id(None, None), Ok(None));
        assert_eq!(app_id(Some("0"), Some("33554432")), Ok(None));
        assert!(app_id(Some("769"), Some("15878192767030001664")).is_err());
        assert!(app_id(Some("4294967296"), None).is_err());
        assert!(app_id(None, Some("invalid")).is_err());
    }

    #[test]
    #[ignore = "requires isolated Xvfb servers with FERREX_TEST_X11=1"]
    fn controller_focus_uses_steam_server_when_the_app_server_has_no_backchannel()
     {
        use std::{
            io::{BufRead, BufReader},
            process::{Child, Command, Stdio},
        };
        struct Server(Child);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        assert_eq!(std::env::var("FERREX_TEST_X11").as_deref(), Ok("1"));
        let root_display = std::env::var("DISPLAY").unwrap();
        let (root_connection, screen) =
            x11rb::connect(Some(&root_display)).unwrap();
        let root = root_connection.setup().roots[screen].root;
        let root_atom = root_connection
            .intern_atom(false, b"GAMESCOPE_FOCUSED_APP")
            .unwrap()
            .reply()
            .unwrap()
            .atom;
        root_connection
            .change_property32(
                PropMode::REPLACE,
                root,
                root_atom,
                AtomEnum::CARDINAL,
                &[3696929842],
            )
            .unwrap()
            .check()
            .unwrap();
        let mut server = Server(
            Command::new("Xvfb")
                .args(["-displayfd", "1", "-nolisten", "tcp"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let mut number = String::new();
        BufReader::new(server.0.stdout.take().unwrap())
            .read_line(&mut number)
            .unwrap();
        let number = number.trim();
        assert!(number.parse::<u32>().is_ok());
        let app_display = format!(":{number}");
        let (app_connection, _) = x11rb::connect(Some(&app_display)).unwrap();
        // The old implementation created the atom on the app server, but its
        // root property was still absent. Both servers can reuse numeric IDs.
        app_connection
            .intern_atom(false, b"GAMESCOPE_FOCUSED_APP")
            .unwrap()
            .reply()
            .unwrap();
        // Hide the driver-owned Steam test server's filesystem socket, as
        // Flatpak does for a game using another display. Its abstract listener
        // remains alive. No user desktop or other process is changed.
        let root_number = root_display.strip_prefix(':').unwrap();
        assert!(root_number.parse::<u32>().is_ok());
        std::fs::remove_file(format!("/tmp/.X11-unix/X{root_number}")).unwrap();
        assert!(FocusMonitor::local_displays().contains(&root_display));
        let monitor =
            FocusMonitor::from_displays(&[app_display, root_display]).unwrap();
        assert_eq!(monitor.owner().unwrap(), Some(3696929842));
        root_connection
            .change_property32(
                PropMode::REPLACE,
                root,
                root_atom,
                AtomEnum::CARDINAL,
                &[769],
            )
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(monitor.owner().unwrap(), Some(769));
    }

    #[test]
    #[ignore = "requires an isolated Xvfb server with FERREX_TEST_X11=1"]
    fn steam_identity_is_normal_non_input_and_accepts_window_manager_close() {
        use x11rb::protocol::xproto::{ClientMessageEvent, MapState};

        assert_eq!(std::env::var("FERREX_TEST_X11").as_deref(), Ok("1"));
        let (observer, screen) = x11rb::connect(None).unwrap();
        let root = observer.setup().roots[screen].root;
        let focused_app = observer
            .intern_atom(false, b"GAMESCOPE_FOCUSED_APP")
            .unwrap()
            .reply()
            .unwrap()
            .atom;
        observer
            .change_property32(
                PropMode::REPLACE,
                root,
                focused_app,
                AtomEnum::CARDINAL,
                &[],
            )
            .unwrap()
            .check()
            .unwrap();
        let identity = Identity::connect(3696929842).unwrap();
        let geometry = observer.get_geometry(root).unwrap().reply().unwrap();
        assert_eq!(
            identity.display_pixels().unwrap(),
            iced::Size::new(
                f32::from(geometry.width),
                f32::from(geometry.height),
            )
        );
        assert!(geometry.width > 64 && geometry.height > 64);
        let attributes = observer
            .get_window_attributes(identity.window)
            .unwrap()
            .reply()
            .unwrap();
        assert_eq!(attributes.map_state, MapState::VIEWABLE);
        assert!(!attributes.override_redirect);
        assert_eq!(
            WmHints::get(&observer, identity.window)
                .unwrap()
                .reply()
                .unwrap()
                .unwrap()
                .input,
            Some(false)
        );
        let steam = observer
            .intern_atom(false, b"STEAM_GAME")
            .unwrap()
            .reply()
            .unwrap()
            .atom;
        let property = observer
            .get_property(
                false,
                identity.window,
                steam,
                AtomEnum::CARDINAL,
                0,
                1,
            )
            .unwrap()
            .reply()
            .unwrap();
        assert_eq!(
            property.value32().unwrap().collect::<Vec<_>>(),
            [3696929842]
        );
        assert!(!identity.controller_focused().unwrap());
        for focused in [3696929842, 769, 3696929842] {
            observer
                .change_property32(
                    PropMode::REPLACE,
                    root,
                    focused_app,
                    AtomEnum::CARDINAL,
                    &[focused],
                )
                .unwrap()
                .check()
                .unwrap();
            assert_eq!(
                identity.controller_focused().unwrap(),
                focused == 3696929842
            );
        }
        assert!(!identity.close_requested().unwrap());
        observer
            .send_event(
                false,
                identity.window,
                EventMask::NO_EVENT,
                ClientMessageEvent::new(
                    32,
                    identity.window,
                    identity.protocols,
                    [identity.delete, 0, 0, 0, 0],
                ),
            )
            .unwrap()
            .check()
            .unwrap();
        // The reply orders the close event before this read, without sleeps.
        observer.get_input_focus().unwrap().reply().unwrap();
        assert!(identity.close_requested().unwrap());
    }
}
