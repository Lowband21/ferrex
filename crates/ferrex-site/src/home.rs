use dioxus::prelude::*;

use crate::{
    film::{PlayFilm, Screening},
    shell::{Arrow, DOCS},
};

#[component]
pub(super) fn Home() -> Element {
    rsx! {
        section { class: "intro", "aria-labelledby": "headline",
            div { class: "frame opening",
                h1 { id: "headline",
                    "Your library,"
                    " "
                    span { "in every room." }
                }
                p { "Ferrex is an open-source media server for your movies and shows, with native players for TV, phone and desktop." }
                div { class: "actions",
                    a { class: "button", href: "/get-started/", "Get Ferrex" Arrow {} }
                    a { class: "tour", href: "#features",
                        "See how it works"
                        svg { class: "arrow", view_box: "0 0 24 24", "aria-hidden": "true",
                            path { d: "M12 3v17M5 13l7 7 7-7" }
                        }
                    }
                }
            }
            figure { class: "cinema",
                picture {
                    source {
                        "media": "(max-width: 620px)",
                        "srcset": "/assets/countertop-480.webp 480w, /assets/countertop-816.webp 816w, /assets/countertop-1200.webp 1200w",
                        "sizes": "100vw", "width": "816", "height": "1451"
                    }
                    img {
                        src: "/assets/together-1600.webp",
                        "srcset": "/assets/together-960.webp 960w, /assets/together-1600.webp 1600w, /assets/together-2400.webp 2400w",
                        "sizes": "(max-width: 1880px) 100vw, 1880px",
                        width: "1600", height: "900", "fetchpriority": "high",
                        alt: "A movie plays on a living room TV and a phone in the kitchen. On both screens a hydrofoil races beneath an eclipse."
                    }
                }
                figcaption {
                    span { class: "tv-tag",
                        svg { view_box: "0 0 24 24", "aria-hidden": "true",
                            rect { x: "2", y: "4", width: "20", height: "14", rx: "2" }
                            path { d: "M8 21h8" }
                        }
                        "Living room"
                    }
                    span { class: "phone-tag",
                        svg { view_box: "0 0 24 24", "aria-hidden": "true",
                            rect { x: "6", y: "2", width: "12", height: "20", rx: "2" }
                            path { d: "M11 19h2" }
                        }
                        "Kitchen"
                    }
                    PlayFilm {}
                }
            }
        }
        Screening {}
        section { class: "frame scenes", id: "features", "aria-label": "Features",
            article { class: "scene", id: "devices",
                div { class: "copy",
                    p { class: "eyeline", "Devices" }
                    h2 { "Keep watching while the popcorn pops." }
                    p {
                        "Start a movie on your TV. Under Devices, choose "
                        strong { "Add" }
                        " next to your Android phone. Take the movie into the kitchen while everyone on the couch keeps watching."
                    }
                    p {
                        "Watching alone? Choose "
                        strong { "Move" }
                        " to pick up on your phone and stop the TV."
                    }
                    a { class: "text-link", href: "/get-started/#connect",
                        "Connect your screens" Arrow {}
                    }
                }
                Pair {
                    name: "route", legend: "Explore Devices",
                    first: "Add a phone", second: "Both screens",
                    left: "devices", right: "paired",
                    before: "The TV is playing The Crossing. Add is selected beside Jules’s phone, with Move next to it.",
                    after: "The living room TV and Jules’s phone are playing together. Remove stops the second screen.",
                }
            }
            article { class: "scene", id: "channels",
                div { class: "copy",
                    p { class: "eyeline", "Personal channels" }
                    h2 { "A channel that waits for you." }
                    p {
                        "Let two shows take turns on your Weeknights channel. Pause Signal Grove at 17:36. Tomorrow you’ll pick up there, with Out of Range up next."
                    }
                    p { class: "small", "With discovery enabled, describe your ideal channel on desktop and review the schedule before saving." }
                    a { class: "text-link", href: "{DOCS}start/channels/",
                        "Make a channel" Arrow { outward: true }
                    }
                }
                Pair {
                    name: "channel", legend: "Explore Weeknights",
                    first: "Saved place", second: "Channel setup",
                    left: "resume", right: "lineup",
                    before: "The Weeknights guide offers Resume at 17:36 in Signal Grove.",
                    after: "The channel editor shows a schedule preview alternating Signal Grove and Out of Range.",
                }
            }
            article { class: "scene", id: "connections",
                div { class: "copy",
                    p { class: "eyeline", "Connections" }
                    h2 { "Two picks. One movie." }
                    p {
                        "You pick The Crossing. They pick Tides of Winter. Connections looks for a third film in your library that fits both."
                    }
                    p {
                        em { "The Harbour at Dusk" }
                        " has your sea crossing and their coastal mystery. The ferry comes home with every passenger accounted for and one extra ticket punched."
                    }
                    a { class: "text-link", href: "{DOCS}start/connections/",
                        "Explore Connections" Arrow { outward: true }
                    }
                }
                Pair {
                    name: "match", legend: "Explore Connections",
                    first: "See the match", second: "Open the film",
                    left: "connections", right: "harbour",
                    before: "Connections suggests The Harbour at Dusk and explains what it shares with each pick.",
                    after: "The Harbour at Dusk in the Ferrex player. A red ferry comes in at sunset.",
                }
            }
            article { class: "scene", id: "story",
                div { class: "copy",
                    p { class: "eyeline", "Story" span { "Experimental" } }
                    h2 { "Wait, what did she say?" }
                    p {
                        "That extra ticket sounds familiar. Pause the film, open Story and choose "
                        strong { "Show me why" }
                        ". The replay starts at 1:25, just before the line “They stamped one extra ticket.” Then you’re back at 18:40, still paused."
                    }
                    p { class: "small", "Once your server operator enables Story, you can opt in. Story uses text subtitles and remembers which scenes you’ve watched." }
                    a { class: "text-link", href: "{DOCS}start/story/",
                        "How Story works" Arrow { outward: true }
                    }
                }
                Pair {
                    name: "replay", legend: "Explore Story",
                    first: "Pause at 18:40", second: "Earlier scene",
                    left: "question", right: "ticket",
                    before: "The Story menu offers Show me why over the paused film at 18:40.",
                    after: "Story replays the ticket scene, with a Return to video button.",
                }
            }
            p { class: "screens-note",
                "The player screenshots use sample titles and devices."
            }
        }
        section { class: "invite", id: "watch-party", "aria-labelledby": "party-title",
            div { class: "frame",
                p { class: "eyeline", "Watch together" }
                h2 { id: "party-title", "Room for one more." }
                p {
                    "Share a channel called "
                    em { "Friday at Eight" }
                    ". A friend with access can press Play and join you mid-scene from another home. Or start a watch party and build a queue together."
                }
                a { class: "button", href: "/get-started/", "Get Ferrex" Arrow {} }
            }
            picture { class: "party-film",
                source {
                    "media": "(max-width: 620px)",
                    "srcset": "/assets/party-tall.webp",
                    "width": "900", "height": "1600"
                }
                img {
                    src: "/assets/party-wide.webp",
                    width: "2000", height: "1125",
                    alt: "Two homes, two bowls of popcorn and the same ferry coming into the harbour on both TVs.",
                    loading: "lazy", decoding: "async"
                }
            }
            div { class: "frame",
                p { class: "platforms", "Android TV · Android · iPhone · Linux · Windows · macOS" }
                p { class: "small", "In active development. Player availability varies by release." }
            }
        }
    }
}

/// The controls are native radio groups. Keyboard navigation, form state and
/// images are available before any client-side code runs.
#[component]
fn Pair(
    name: &'static str,
    legend: &'static str,
    first: &'static str,
    second: &'static str,
    left: &'static str,
    right: &'static str,
    before: &'static str,
    after: &'static str,
) -> Element {
    rsx! {
        fieldset { class: "visual pair",
            legend { class: "sr-only", "{legend}" }
            input { class: "sr-only first", id: "{name}-first", r#type: "radio", name, checked: true }
            label { r#for: "{name}-first", "{first}" }
            input { class: "sr-only second", id: "{name}-second", r#type: "radio", name }
            label { r#for: "{name}-second", "{second}" }
            div { class: "views",
                Capture { file: left, alt: before }
                Capture { file: right, alt: after }
            }
        }
    }
}

#[component]
fn Capture(file: &'static str, alt: &'static str) -> Element {
    rsx! {
        a { class: "capture", href: "/assets/{file}-4k.webp", title: "Open 4K screenshot",
            span { class: "sr-only", "Open 4K screenshot. " }
            img {
                src: "/assets/{file}.webp", alt, width: "1280",
                height: "720", loading: "lazy", decoding: "async"
            }
            span { class: "expand", "aria-hidden": "true",
                "4K"
                svg { class: "arrow", view_box: "0 0 24 24",
                    path { d: "M4 9V4h5m6 0h5v5m0 6v5h-5m-6 0H4v-5" }
                }
            }
        }
    }
}
