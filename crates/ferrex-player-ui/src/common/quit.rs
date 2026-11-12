//! Local desktop shutdown state. The app shell owns its transitions; account
//! and content lifetimes must never gate quitting the process.

use iced::window;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    LeavingFullscreen,
    PresentingSdr,
    ReleasingMpv,
    Exiting,
}

#[derive(Debug)]
pub struct State {
    pub window: Option<window::Id>,
    pub stage: Stage,
    pub mode_probe_pending: bool,
    pub native_error: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Request,
    Signal(i32),
    Poll,
    WindowMode {
        window: window::Id,
        mode: window::Mode,
    },
}
