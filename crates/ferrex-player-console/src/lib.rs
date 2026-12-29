//! The server console on the desktop.
//!
//! What to ask the server, when, what the answers mean and what follows from
//! a press is decided in [`ferrex_console`]. This crate draws it with the
//! square kit and keeps what belongs to this window.
//!
//! The app that shows a [`Window`] passes messages to [`Window::update`] and
//! carries out the [`Effect`]s it returns.

#[cfg(feature = "mpv")]
mod audition;
mod frame;
mod pages;
mod window;

pub use window::{Effect, Message, Window};
