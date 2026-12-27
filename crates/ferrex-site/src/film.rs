//! One featured film, with a separate composition for portrait playback.
use dioxus::prelude::*;

const TITLE: &str = "The Crossing";
const SECONDS: u16 = 6;
const DESCRIPTION: &str = "A hydrofoil skims over the water on both the TV and phone. Silent animation.";
const NOTE: &str = "An illustration of two screens playing together.";
const STEM: &str = "both";
const WIDE_POSTER: &str = "together-1600.webp";
const TALL_POSTER: &str = "countertop-816.webp";
const CAPTIONS: Option<&str> = None;

pub(super) fn files() -> impl Iterator<Item = String> {
    ["wide", "tall"]
        .into_iter()
        .flat_map(|shape| {
            ["mp4", "webm"].map(|format| format!("{STEM}-{shape}.{format}"))
        })
        .chain([WIDE_POSTER, TALL_POSTER].map(String::from))
        .chain(CAPTIONS.map(String::from))
}

fn runtime() -> String {
    format!("{}:{:02}", SECONDS / 60, SECONDS % 60)
}

#[component]
pub(super) fn PlayFilm() -> Element {
    let duration = runtime();
    rsx! {
        a {
            class: "play-scene",
            href: "/assets/{STEM}-wide.mp4",
            "data-portrait": "/assets/{STEM}-tall.mp4",
            "data-seconds": "{SECONDS}",
            "aria-label": "Play {TITLE}, {duration}",
            title: "Play {TITLE}",
            svg { view_box: "0 0 24 24", "aria-hidden": "true",
                path { d: "M7 3.8a1 1 0 0 1 1.52-.86l13 8.2a1.02 1.02 0 0 1 0 1.72l-13 8.2A1 1 0 0 1 7 20.2Z" }
            }
            "{duration}"
        }
    }
}

#[component]
pub(super) fn Screening() -> Element {
    let duration = runtime();
    let captions = CAPTIONS.map(|file| format!("/assets/{file}"));
    rsx! {
        dialog { id: "screening", "aria-labelledby": "film-name",
            div { class: "film-bar",
                p { id: "film-name", "{TITLE} · {duration}" }
                button { r#type: "button", "Close"
                    svg { class: "arrow", view_box: "0 0 24 24", "aria-hidden": "true",
                        path { d: "M5 5l14 14M5 19 19 5" }
                    }
                }
            }
            video {
                controls: true, preload: "none", "playsinline": true,
                "aria-label": DESCRIPTION,
                "data-wide": "/assets/{WIDE_POSTER}",
                "data-tall": "/assets/{TALL_POSTER}",
                "data-captions": captions,
            }
            p { class: "film-note small",
                "{NOTE} "
                a { href: "/assets/{STEM}-wide.mp4", "Open video" }
            }
        }
    }
}
