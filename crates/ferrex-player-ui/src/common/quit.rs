//! Local desktop shutdown state. The app shell owns its transitions; account
//! and content lifetimes must never gate quitting the process.

use iced::window;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    ReleasingMpv,
    DrainingWatch,
    Exiting,
}

#[derive(Debug)]
pub struct State {
    pub window: Option<window::Id>,
    pub stage: Stage,
    pub native_error: bool,
    pub watch_deadline: Option<std::time::Instant>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Request,
    Signal(i32),
    WatchDrained,
    Poll,
}
