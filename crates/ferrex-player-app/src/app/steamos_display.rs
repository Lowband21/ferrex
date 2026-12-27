//! Gaming Mode uses the compositor's logical display budget, without guessing
//! its aspect ratio or applying the physical-pixel/DPI conversion a second time.
use std::time::{Duration, Instant};

use iced::{Size, Task, window};

use ferrex_player_ui::{domains::ui::windows::WindowKind, state::State};

#[derive(Debug, Clone)]
pub(super) struct Message {
    window: window::Id,
    nonce: u64,
    size: Option<Size>,
}

#[derive(Debug)]
pub(super) struct Display {
    window: Option<window::Id>,
    size: Option<Size>,
    pending: Option<(u64, Instant)>,
    nonce: u64,
    next_probe: Instant,
    observed_window: Option<(Size, bool)>,
}

impl Display {
    pub(super) fn for_environment() -> Option<Self> {
        super::steamos_identity::gaming_mode().then(Self::new)
    }

    pub(super) fn new() -> Self {
        Self {
            window: None,
            size: None,
            pending: None,
            nonce: 0,
            next_probe: Instant::now(),
            observed_window: None,
        }
    }

    pub(super) fn probe(&mut self, state: &State) -> Task<Message> {
        let Some(window) = state.windows.get(WindowKind::Main) else {
            return Task::none();
        };
        if self.window != Some(window) {
            *self = Self::new();
            self.window = Some(window);
        }
        let observed = (state.window_size, state.is_fullscreen);
        if self.observed_window != Some(observed) {
            log::info!(
                "SteamOS window viewport observed: {}x{} logical; fullscreen={}",
                observed.0.width,
                observed.0.height,
                observed.1
            );
            self.observed_window = Some(observed);
        }
        // Iced drops a monitor query's sender if the native window has not
        // been created yet. Retire that request and retry, with a fresh nonce
        // so a late result cannot settle the replacement query.
        if self.pending.is_some_and(|(_, started)| {
            started.elapsed() < Duration::from_secs(1)
        }) || Instant::now() < self.next_probe
        {
            return Task::none();
        }
        self.nonce = self.nonce.wrapping_add(1);
        let nonce = self.nonce;
        self.pending = Some((nonce, Instant::now()));
        window::monitor_size(window).map(move |size| Message {
            window,
            nonce,
            size,
        })
    }

    pub(super) fn request_fit(&mut self, state: &State) -> Task<Message> {
        self.size = None;
        self.pending = None;
        self.next_probe = Instant::now();
        self.probe(state)
    }

    pub(super) fn update(
        &mut self,
        state: &State,
        message: Message,
        gamescope_pixels: Option<Size>,
    ) -> Task<Message> {
        if self.window != Some(message.window)
            || state.windows.get(WindowKind::Main) != Some(message.window)
            || self.pending.as_ref().map(|(nonce, _)| *nonce)
                != Some(message.nonce)
        {
            return Task::none();
        }
        if message.size.is_none()
            && let Some(pixels) = gamescope_pixels
        {
            // Gamescope can advertise an output without associating a native
            // Wayland surface with it. Winit's current_monitor then stays None.
            // Read the identified Steam output, and divide by Iced's actual
            // window scale, exactly as its native monitor-size operation does.
            return window::scale_factor(message.window).map(move |scale| {
                Message {
                    size: Some(Size::new(
                        pixels.width / scale,
                        pixels.height / scale,
                    )),
                    ..message.clone()
                }
            });
        }
        self.pending = None;
        let Some(size) = message.size.filter(|size| {
            size.width.is_finite()
                && size.height.is_finite()
                && size.width > 0.0
                && size.height > 0.0
        }) else {
            // Wayland may not have delivered the first output-enter yet.
            self.next_probe = Instant::now() + Duration::from_millis(100);
            return Task::none();
        };
        self.next_probe = Instant::now() + Duration::from_secs(2);
        if self.size == Some(size) {
            return Task::none();
        }
        let initial = self.size.is_none();
        self.size = Some(size);
        if !initial
            && !state.interface_mode.is_tenfoot()
            && !state.is_fullscreen
        {
            return Task::none();
        }
        log::info!(
            "SteamOS display viewport: {}x{} logical; initial={initial}",
            size.width,
            size.height
        );
        // Gamescope's xdg fullscreen transition selects its game-resolution
        // budget (1280×800 on the tested Legion), even after a native resize.
        // An undecorated native-size window fills Gaming Mode without that
        // downsample or a focus/level change. Refit only for an output change
        // or an explicit Fit action, never for a Steam/OSK size constraint.
        window::resize(message.window, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;
    use iced_runtime::{Action, task::into_stream};

    async fn observe(
        display: &mut Display,
        state: &State,
        size: Size,
    ) -> Message {
        display.next_probe = Instant::now();
        let mut query = into_stream(display.probe(state)).unwrap();
        let Some(Action::Window(window::Action::GetMonitorSize(id, channel))) =
            query.next().await
        else {
            panic!("query the actual Iced logical monitor size");
        };
        assert_eq!(Some(id), state.windows.get(WindowKind::Main));
        channel.send(Some(size)).unwrap();
        let Some(Action::Output(message)) = query.next().await else {
            panic!("native monitor reply reaches the host");
        };
        assert!(query.next().await.is_none());
        message
    }

    async fn actions(task: Task<Message>) -> Vec<Action<Message>> {
        match into_stream(task) {
            Some(stream) => stream.collect().await,
            None => vec![],
        }
    }

    #[tokio::test]
    async fn gamescope_without_surface_monitor_uses_output_pixels_and_window_dpi_once()
     {
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        let window = window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        let mut display = Display::new();
        let mut query = into_stream(display.probe(&state)).unwrap();
        let Some(Action::Window(window::Action::GetMonitorSize(_, channel))) =
            query.next().await
        else {
            panic!("native monitor query");
        };
        channel.send(None).unwrap();
        let Some(Action::Output(missing)) = query.next().await else {
            panic!("missing monitor reply");
        };
        let pixels = Size::new(1920.0, 1200.0);
        let mut dpi =
            into_stream(display.update(&state, missing, Some(pixels))).unwrap();
        let Some(Action::Window(window::Action::GetScaleFactor(id, channel))) =
            dpi.next().await
        else {
            panic!("use the current window DPI");
        };
        assert_eq!(id, window);
        channel.send(1.25).unwrap();
        let Some(Action::Output(logical)) = dpi.next().await else {
            panic!("logical viewport reply");
        };
        let fitted =
            actions(display.update(&state, logical, Some(pixels))).await;
        assert!(matches!(fitted.as_slice(), [
            Action::Window(window::Action::Resize(id, size)),
        ] if *id == window && *size == Size::new(1536.0, 960.0)));
    }

    #[tokio::test]
    async fn native_aspect_and_docking_fit_once_without_reclaiming_steam_constraints()
     {
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        let window = window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        let mut display = Display::new();
        let native = Size::new(1920.0, 1200.0);
        let message = observe(&mut display, &state, native).await;
        let initial = actions(display.update(&state, message, None)).await;
        assert!(matches!(initial.as_slice(), [
            Action::Window(window::Action::Resize(id, size)),
        ] if *id == window && *size == native));

        // A keyboard/system overlay can constrain the app, while the logical
        // monitor is unchanged. The host must not resize or reclaim focus.
        state.window_size = Size::new(1920.0, 600.0);
        state.interface_mode = ferrex_player_ui::state::InterfaceMode::TenFoot;
        let message = observe(&mut display, &state, native).await;
        assert!(
            actions(display.update(&state, message, None))
                .await
                .is_empty()
        );

        let docked = Size::new(3840.0, 2160.0);
        let message = observe(&mut display, &state, docked).await;
        assert!(
            matches!(actions(display.update(&state, message, None)).await.as_slice(),
            [Action::Window(window::Action::Resize(id, size))]
                if *id == window && *size == docked)
        );
        state.interface_mode = ferrex_player_ui::state::InterfaceMode::Desktop;
        let message = observe(&mut display, &state, native).await;
        assert!(
            actions(display.update(&state, message, None))
                .await
                .is_empty()
        );
    }

    #[tokio::test]
    async fn lost_native_query_retries_and_late_or_replaced_window_replies_cannot_fit()
     {
        let mut state = Box::new(State::new("http://127.0.0.1:9".into()));
        let window = window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        let mut display = Display::new();
        let mut query = into_stream(display.probe(&state)).unwrap();
        let Some(Action::Window(window::Action::GetMonitorSize(_, channel))) =
            query.next().await
        else {
            panic!("monitor query");
        };
        drop(channel); // Iced has not created the native window yet.
        assert!(query.next().await.is_none());
        let old = display.nonce;
        display.pending = Some((old, Instant::now() - Duration::from_secs(2)));
        let mut retry = into_stream(display.probe(&state)).unwrap();
        let Some(Action::Window(window::Action::GetMonitorSize(_, channel))) =
            retry.next().await
        else {
            panic!("retry lost monitor query");
        };
        let nonce = display.nonce;
        for (window, nonce) in [(window, old), (window::Id::unique(), nonce)] {
            assert!(
                actions(display.update(
                    &state,
                    Message {
                        window,
                        nonce,
                        size: Some(Size::new(1280.0, 720.0)),
                    },
                    None,
                ))
                .await
                .is_empty()
            );
        }
        assert_eq!(display.pending.map(|(nonce, _)| nonce), Some(nonce));
        channel.send(Some(Size::new(1920.0, 1200.0))).unwrap();
        let Some(Action::Output(message)) = retry.next().await else {
            panic!("current monitor result");
        };
        assert_eq!(
            actions(display.update(&state, message, None)).await.len(),
            1
        );
    }
}
