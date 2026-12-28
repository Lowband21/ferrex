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
                    span { "down to the scene." }
                }
                p { "Ferrex is an open-source media server you host yourself. Watch your movies and shows in native players on desktop, phone and TV." }
                div { class: "actions",
                    a { class: "button", href: "/get-started/", "Get Ferrex" Arrow {} }
                    a { class: "tour", href: "#features",
                        "Take a tour"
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
        section { class: "frame scenes", id: "features", "aria-label": "Film discovery and scene replays",
            Connections {}
            article { class: "scene", id: "story",
                div { class: "copy",
                    p { class: "eyeline", "Story" span { "Experimental" } }
                    h2 { "When did she say that?" }
                    p {
                        "You pause " em { "The Harbour at Dusk" }
                        " at 18:40. Someone just mentioned an extra ticket. You’ve heard that before. Open Story and choose "
                        strong { "Show me why" } "."
                    }
                    p {
                        "Ferrex replays the original scene, starting just before the line “They stamped one extra ticket.” Then you’re back at 18:40, still paused."
                    }
                    p { class: "small",
                        "When you and your server host enable Story, " strong { "Catch me up" }
                        " can also recap a show. It skips unwatched gaps by default."
                    }
                    a { class: "text-link", href: "{DOCS}start/story/",
                        "Turn on Story" Arrow { outward: true }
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
        }
        section { class: "invite", id: "watch-party", "aria-labelledby": "party-title",
            div { class: "frame",
                p { class: "eyeline", "Watch parties" }
                h2 { id: "party-title", "Save a seat for friends across town." }
                p {
                    "Send a six-character code to friends on your server. Up to "
                    strong { "10 screens" }
                    " share one queue. Each viewer keeps their own history and picks their own audio and subtitles."
                }
                a { class: "text-link", href: "{DOCS}start/watch-parties/",
                    "Host a watch party" Arrow { outward: true }
                }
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
            div { class: "frame timing",
                h3 { "If one TV buffers, the others keep playing." }
                p {
                    "The TV catches up when it’s ready. When you see "
                    strong { "In sync" } ", the player has measured less than 15 milliseconds of drift from the party clock."
                }
                details {
                    summary { "How does a player catch up?" }
                    p {
                        "Say you pause at 42:10. The server starts the clock as soon as it gets "
                        strong { "Play for all" } ". A TV that hears about it 80 milliseconds later aims for 42:10.080."
                    }
                    p {
                        "Players check their position as the film plays. If a player can’t confirm close timing, it can still play at "
                        strong { "Best effort" } "."
                    }
                }
            }
        }
        section { class: "frame scenes", "aria-label": "Watching at home and away",
            article { class: "scene", id: "devices",
                div { class: "copy",
                    p { class: "eyeline", "Devices" }
                    h2 { "Keep watching in the kitchen." }
                    p {
                        "Your turn to make popcorn? Open Devices on the TV and choose "
                        strong { "Add" } " beside your Android phone. The movie plays in both rooms while everyone on the couch keeps watching."
                    }
                    p {
                        "Watching alone? Choose "
                        strong { "Move" }
                        " to carry on from the same scene on your phone and leave the TV quiet."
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
                    h2 { "Program your own TV." }
                    p {
                        "“Alternate " em { "Signal Grove" } " and " em { "Out of Range" }
                        ", one episode at a time.”"
                    }
                    p {
                        "Build that lineup by hand, or describe it on desktop with discovery enabled. Check the order, then save it as "
                        em { "Weeknights" } "."
                    }
                    p {
                        "Stop at 17:36 and the channel waits for you. New episodes join the rotation as they arrive."
                    }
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
            article { class: "scene", id: "away",
                div { class: "copy",
                    p { class: "eyeline", "Direct access" }
                    h2 { "Stream straight from home." }
                    p {
                        "Open your private Ferrex link or scan your server’s QR code on your phone. With direct access enabled, the video travels from your server to your player over an encrypted QUIC connection."
                    }
                    p { class: "small",
                        "On compatible networks, an optional relay helps the two devices connect without manual port forwarding. Your video stays off the relay."
                    }
                    a { class: "text-link", href: "{DOCS}operator/direct-remote-access/",
                        "Set up direct access" Arrow { outward: true }
                    }
                }
                figure { class: "visual path-diagram",
                    img { src: "/assets/direct.svg", width: "960", height: "288", loading: "lazy",
                        alt: "A relay helps the home server and a remote player connect. The video goes straight between the two."
                    }
                }
            }
            article { class: "scene", id: "server",
                div { class: "copy",
                    p { class: "eyeline", "Server console" }
                    h2 { "See what each screen needs." }
                    p {
                        em { "Arrival" } " plays straight from the file on the living room TV. A phone on a slower connection keeps HDR. In the study, only the audio needs converting."
                    }
                    p {
                        "Open " strong { "Activity → Now" } " to see why. From the same console, manage libraries, set permissions and check your backups."
                    }
                    a { class: "text-link", href: "{DOCS}operator/console/",
                        "Explore the console" Arrow { outward: true }
                    }
                }
                a { class: "visual console", href: "/assets/console.webp", title: "Open the full console image",
                    img { src: "/assets/console.webp", width: "1480", height: "1000", loading: "lazy",
                        alt: "The console shows three streams, their conversion needs, a library scan and a backup that needs attention."
                    }
                }
            }
            p { class: "screens-note", "The player and console examples use sample libraries and devices." }
        }
        section { class: "start", "aria-labelledby": "start-title",
            div { class: "frame",
                p { class: "eyeline", "Open source · Built in Rust" }
                h2 { id: "start-title", "Start with one folder." }
                p { "Run Ferrex, PostgreSQL and FFmpeg in one container. Mount a movie folder read-only and try it alongside your current server." }
                div { class: "actions",
                    a { class: "button", href: "/get-started/", "Get Ferrex" Arrow {} }
                    a { class: "tour", href: "/get-started/#players", "Choose a player" Arrow {} }
                }
                p { class: "platforms", "Linux · Windows · macOS · Android · Android TV · iPhone" }
                p { class: "small", "In active development. Player availability varies by release." }
            }
        }
    }
}

/// The first example uses familiar films. The player views use a sample
/// library so visitors can see an actual match and the detail page it opens.
#[component]
fn Connections() -> Element {
    rsx! {
        article { class: "scene", id: "connections",
            div { class: "copy",
                p { class: "eyeline", "Connections" }
                h2 { "Find a film between two picks." }
                div { class: "examples",
                    div { class: "by-credit",
                        p {
                            "You pick " em { "Blade Runner 2049" } ". They pick "
                            em { "Enchanted" } ". You have two hours."
                        }
                        p {
                            "If " em { "Arrival" } " is in your library, it’s a match. You get the director of your pick and the star of theirs. At 116 minutes, it fits with four minutes to spare."
                        }
                    }
                    div { class: "by-theme",
                        p {
                            "You want an adventure at sea like "
                            em { "The Crossing" } ". They want a coastal mystery like "
                            em { "Tides of Winter" } "."
                        }
                        p {
                            em { "The Harbour at Dusk" } " has both. A ferry comes home with every passenger accounted for and one extra ticket punched."
                        }
                    }
                }
            }
            fieldset { class: "visual pair picks",
                legend { class: "sr-only", "Explore a credit match or a theme match in the player" }
                input { class: "sr-only credits", id: "match-credits", r#type: "radio", name: "match", checked: true }
                label { r#for: "match-credits", "Credits" }
                input { class: "sr-only first", id: "match-first", r#type: "radio", name: "match" }
                label { r#for: "match-first", "Themes" }
                input { class: "sr-only second", id: "match-second", r#type: "radio", name: "match" }
                label { r#for: "match-second", "Film details" }
                div { class: "views",
                    Capture {
                        file: "connections",
                        alt: "Connections suggests The Harbour at Dusk, a coastal mystery with a sea crossing, in 104 minutes.",
                    }
                    Capture {
                        file: "harbour",
                        alt: "The Harbour at Dusk in the Ferrex player. A red ferry comes in at sunset.",
                    }
                    figure { class: "credit-map",
                        div { class: "pick city",
                            span { class: "cover" }
                            span { "Blade Runner" br {} "2049" }
                        }
                        div { class: "credit director", span { "Director" } "Denis Villeneuve" }
                        div { class: "pick result",
                            span { class: "cover" }
                            span { "Arrival" }
                            small { "116 min" }
                        }
                        div { class: "credit actor", span { "Cast" } "Amy Adams" }
                        div { class: "pick fairytale",
                            span { class: "cover" }
                            span { "Enchanted" }
                        }
                        figcaption { class: "sr-only",
                            "Denis Villeneuve directed Blade Runner 2049 and Arrival. Amy Adams stars in Enchanted and Arrival."
                        }
                    }
                }
            }
            div { class: "learn",
                p { class: "small",
                    "Turn over a poster, open Connections and add the other title. Ferrex uses your catalog and needs no AI service."
                }
                a { class: "text-link", href: "{DOCS}start/connections/",
                    "Explore Connections" Arrow { outward: true }
                }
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
