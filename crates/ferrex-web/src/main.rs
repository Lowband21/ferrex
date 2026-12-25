//! The server console in a browser.

mod app;
mod bench;
mod charts;
mod controls;
mod frame;
mod pages;
mod seam;
mod sign_in;
mod signs;
mod table;
#[cfg(test)]
mod tests;
mod web;

fn main() {
    dioxus::launch(app::App);
}
