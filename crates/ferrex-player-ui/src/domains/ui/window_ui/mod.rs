pub mod update;

use crate::domains::ui::messages::UiMessage;
use iced::{Point, Size, window};

pub use update::update_window_ui;

#[derive(Clone)]
pub enum WindowUiMessage {
    MainWindowOpened {
        id: window::Id,
        position: Option<Point>,
        size: Size,
    },
    MainWindowResized {
        id: window::Id,
        size: Size,
    },
    /// Async size query; reject if a newer resize has changed the viewport.
    MainWindowSizeObserved {
        id: window::Id,
        observed_at_size: Size,
        size: Size,
    },
    MainWindowPixelRatioObserved {
        id: window::Id,
        observed_at_size: Size,
        request: u64,
        pixel_ratio: f32,
    },
    MainWindowModeObserved {
        id: window::Id,
        size: Size,
        mode: window::Mode,
    },
    /// Synthetic resize used by deterministic screenshot and layout tests.
    WindowResized(Size),
    WindowMoved(Option<Point>),
}

impl From<WindowUiMessage> for UiMessage {
    fn from(msg: WindowUiMessage) -> Self {
        UiMessage::Window(msg)
    }
}

impl WindowUiMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::MainWindowOpened { .. } => "UI::MainWindowOpened",
            Self::MainWindowResized { .. } => "UI::MainWindowResized",
            Self::MainWindowSizeObserved { .. } => "UI::MainWindowSizeObserved",
            Self::MainWindowPixelRatioObserved { .. } => {
                "UI::MainWindowPixelRatioObserved"
            }
            Self::MainWindowModeObserved { .. } => "UI::MainWindowModeObserved",
            Self::WindowResized(_) => "UI::WindowResized",
            Self::WindowMoved(_) => "UI::WindowMoved",
        }
    }
}

impl std::fmt::Debug for WindowUiMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MainWindowOpened { id, position, size } => {
                write!(
                    f,
                    "UI::MainWindowOpened({id:?}, {position:?}, {size:?})"
                )
            }
            Self::MainWindowResized { id, size } => {
                write!(f, "UI::MainWindowResized({id:?}, {size:?})")
            }
            Self::MainWindowSizeObserved {
                id,
                observed_at_size,
                size,
            } => {
                write!(
                    f,
                    "UI::MainWindowSizeObserved({id:?}, {observed_at_size:?}, {size:?})"
                )
            }
            Self::MainWindowPixelRatioObserved {
                id,
                observed_at_size,
                request,
                pixel_ratio,
            } => write!(
                f,
                "UI::MainWindowPixelRatioObserved({id:?}, {observed_at_size:?}, {request}, {pixel_ratio})"
            ),
            Self::MainWindowModeObserved { id, size, mode } => {
                write!(
                    f,
                    "UI::MainWindowModeObserved({id:?}, {size:?}, {mode:?})"
                )
            }
            Self::WindowResized(size) => {
                write!(f, "UI::WindowResized({:?})", size)
            }
            Self::WindowMoved(position) => {
                write!(f, "UI::WindowMoved({:?})", position)
            }
        }
    }
}
