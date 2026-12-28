use dioxus::prelude::*;

use crate::{home::Home, setup::Setup};

pub(super) const REPO: &str = "https://github.com/Lowband21/ferrex";
pub(super) const DOCS: &str = "https://docs.ferrexmedia.org/";
pub(super) const RELEASES: &str =
    "https://github.com/Lowband21/ferrex/releases";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Page {
    Home,
    Setup,
    Missing,
}

#[component]
pub(super) fn Site(page: Page) -> Element {
    let (title, description, url) = match page {
        Page::Home => (
            "Ferrex · Your library, down to the scene",
            "Ferrex is a self-hosted media server with native players for desktop, phone and TV. Find a film between two picks, revisit a scene and watch together.",
            "https://ferrexmedia.org/",
        ),
        Page::Setup => (
            "Get Ferrex · Set up a server or connect a player",
            "Run Ferrex alongside your current setup with one folder of movies, or connect a native player to an existing Ferrex server.",
            "https://ferrexmedia.org/get-started/",
        ),
        Page::Missing => (
            "Page not found · Ferrex",
            "Find the Ferrex homepage, setup instructions or documentation.",
            "",
        ),
    };
    rsx! {
        head {
            meta { charset: "utf-8" }
            meta { name: "viewport", content: "width=device-width, initial-scale=1" }
            title { "{title}" }
            meta { name: "description", content: description }
            meta { name: "theme-color", content: "#070e13" }
            if page == Page::Missing {
                meta { name: "robots", content: "noindex" }
            } else {
                link { rel: "canonical", href: url }
                meta { property: "og:url", content: url }
                meta { property: "og:type", content: "website" }
                meta { property: "og:site_name", content: "Ferrex" }
                meta { property: "og:title", content: title }
                meta { property: "og:description", content: description }
                meta { property: "og:image", content: "https://ferrexmedia.org/assets/share.jpg" }
                meta { property: "og:image:width", content: "1200" }
                meta { property: "og:image:height", content: "630" }
                meta { property: "og:image:alt",
                    content: "A movie from the same library on a TV and a phone."
                }
                meta { name: "twitter:card", content: "summary_large_image" }
            }
            link { rel: "icon", href: "/assets/ferrex-mark.svg", r#type: "image/svg+xml" }
            link {
                rel: "icon", href: "/assets/ferrex-mark-dark.svg",
                r#type: "image/svg+xml", "media": "(prefers-color-scheme: dark)"
            }
            link {
                rel: "preload", href: "/assets/inter.woff2", r#as: "font",
                r#type: "font/woff2", crossorigin: "anonymous"
            }
            link { rel: "stylesheet", href: "/assets/site.css" }
            if page == Page::Home {
                script { src: "/assets/scene.js", defer: true }
            }
        }
        body {
            a { class: "skip", href: "#main", "Skip to content" }
            header { class: "frame mast",
                Brand {}
                nav { "aria-label": "Main navigation",
                    a { class: "features-link", href: "/#features", "Features" }
                    a { class: "server-link", href: "/#server", "Server" }
                    a { href: "/get-started/#players", "Players" }
                    a { class: "docs-link", href: DOCS, "Docs" }
                    a { class: "repo-link", href: REPO, "GitHub" Arrow { outward: true } }
                    if page == Page::Home {
                        a { class: "top-action", href: "/get-started/", "Get Ferrex" }
                    } else {
                        a { class: "top-action", href: "/", "Home" }
                    }
                }
            }
            main { id: "main",
                match page {
                    Page::Home => rsx! { Home {} },
                    Page::Setup => rsx! { Setup {} },
                    Page::Missing => rsx! {
                        section { class: "frame not-found",
                            p { class: "eyeline", "404" }
                            h1 { "We couldn’t find that page." }
                            a { href: "/", class: "button", "Back to Ferrex" Arrow {} }
                            a { href: DOCS, class: "text-link", "Find a guide" Arrow { outward: true } }
                        }
                    },
                }
            }
            footer { class: "frame closing",
                Brand {}
                nav { "aria-label": "Footer",
                    a { href: "/get-started/", "Get Ferrex" }
                    a { href: DOCS, "Documentation" }
                    a { href: RELEASES, "Releases" }
                    a { href: REPO, "GitHub" Arrow { outward: true } }
                }
                p { "Open source · MIT or Apache 2.0" }
            }
        }
    }
}

#[component]
fn Brand() -> Element {
    rsx! {
        a { class: "brand", href: "/", "aria-label": "Ferrex home",
            img { src: "/assets/ferrex-dark.svg", alt: "Ferrex", width: "141", height: "36" }
        }
    }
}

#[component]
pub(super) fn Arrow(#[props(default)] outward: bool) -> Element {
    let d = if outward {
        "M5 19 19 5M6 5h13v13"
    } else {
        "M4 12h16m-7-7 7 7-7 7"
    };
    rsx! {
        svg {
            class: "arrow", view_box: "0 0 24 24", "aria-hidden": "true",
            path { d }
        }
    }
}
