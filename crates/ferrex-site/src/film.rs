//! The same landscape film plays from the desktop and phone covers.
use dioxus::prelude::*;

const TITLE: &str = "See you at eight";
const SECONDS: u16 = 62;
const STEM: &str = "ferrex-quartet-wide";
const DESCRIPTION: &str = "Jules moves a film from phone to TV. Across the bay, Robin joins Friday at Eight. When Robin pauses for popcorn, both screens stop.";

pub(super) fn files() -> impl Iterator<Item = String> {
    ["mp4", "webm", "webp", "en.vtt"]
        .into_iter()
        .map(|extension| format!("{STEM}.{extension}"))
}

fn runtime() -> String {
    format!("{}:{:02}", SECONDS / 60, SECONDS % 60)
}

#[component]
pub(super) fn PlayFilm(on_poster: bool) -> Element {
    let duration = runtime();
    let class = if on_poster {
        "play-scene"
    } else {
        "tour watch-film"
    };
    rsx! {
        a {
            class,
            href: "/assets/{STEM}.mp4",
            "data-film": "",
            "data-seconds": "{SECONDS}",
            "aria-label": "Watch the film, {TITLE}, {duration}",
            title: "Watch {TITLE}",
            svg { view_box: "0 0 24 24", "aria-hidden": "true",
                path { d: "M7 3.8a1 1 0 0 1 1.52-.86l13 8.2a1.02 1.02 0 0 1 0 1.72l-13 8.2A1 1 0 0 1 7 20.2Z" }
            }
            if on_poster { "{duration}" } else { "Watch the film" }
        }
    }
}

#[component]
pub(super) fn Screening() -> Element {
    let duration = runtime();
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
                "data-poster": "/assets/{STEM}.webp",
                "data-captions": "/assets/{STEM}.en.vtt",
            }
            p { class: "film-note small",
                span { "Music by Dvořák, performed by the Musopen String Quartet. " }
                a { href: "/assets/{STEM}.mp4", "Open video" }
            }
        }
    }
}
