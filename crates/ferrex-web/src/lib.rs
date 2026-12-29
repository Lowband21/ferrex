//! The server console in a browser.

mod app;
mod bench;
mod charts;
mod controls;
mod frame;
mod look;
mod pages;
mod seam;
mod security;
mod sign_in;
mod signs;
mod table;
#[cfg(test)]
mod tests;
mod web;

/// Opens the console in the page that loaded it.
pub fn launch() {
    dioxus::launch(app::App);
}
