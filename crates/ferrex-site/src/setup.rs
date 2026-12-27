use dioxus::prelude::*;

use crate::shell::{Arrow, DOCS, RELEASES, REPO};

#[component]
pub(super) fn Setup() -> Element {
    rsx! {
        div { class: "frame setup",
            header { class: "setup-top",
                p { class: "eyeline", "Get Ferrex" }
                h1 { "Start with " span { "one movie." } }
                p { "Ferrex plays your own media. Run a server for your library, or sign in to one you already have access to." }
                div { class: "actions",
                    a { class: "button", href: "#host", "Host a server" Arrow {} }
                    a { class: "tour", href: "#connect", "Join a server" Arrow {} }
                }
            }
            section { class: "setup-row", id: "host",
                h2 { "Host a server" }
                div {
                    p {
                        "Already running a media server? Try Ferrex alongside it. Mount one small folder of movies read-only and give Ferrex a separate place for its configuration."
                    }
                    ol {
                        li { "Start with an x86-64 machine, Docker Compose, local storage for " code { "/config" } " and TCP port 3000 available on your home network." }
                        li {
                            "In the Compose file, mount the folder read-only at " code { "/media" } ". "
                            "If you’re trying a nightly player on a new server, change the image tag from "
                            code { ":latest" } " to " code { ":nightly" } " before the first start."
                        }
                        li { "Follow the Compose guide to start the container and create the first administrator." }
                        li { "Open the server console. Add your TMDB API key for titles and artwork, choose the Films library type and scan the folder." }
                    }
                    a { class: "button", href: "{DOCS}install/compose/", "Docker Compose setup" Arrow { outward: true } }
                    a { class: "text-link", href: "{DOCS}install/", "Other ways to install" Arrow { outward: true } }
                }
            }
            section { class: "setup-row", id: "connect",
                h2 { "Join a server" }
                div {
                    p { "You’ll need the server address and your own Ferrex account. Ask the person running the server if you need access." }
                    p { a { class: "inline", href: "#players", "Choose a compatible player" }
                        ". Open it, enter the address and sign in."
                    }
                    p { "On Android TV, you can also " a { class: "inline", href: "{DOCS}start/#set-up-android-tv", "sign in with your phone" } "." }
                    h3 { "A second screen" }
                    p {
                        "Sign in to both players with the same account. Start a movie on the TV. In the player controls, open "
                        a { class: "inline", href: "{DOCS}start/devices/", "Devices" }
                        " and choose "
                        strong { "Add" }
                        " next to the Android phone. Choose "
                        strong { "Remove" }
                        " when you’re done with the second screen. On iPhone, start playback from the phone itself."
                    }
                    h3 { "A shared channel" }
                    p {
                        "Someone already watching? Open the same "
                        a { class: "inline", href: "{DOCS}start/channels/#watch-together", "shared or public channel" }
                        " and choose Play or Resume. You’ll join the current scene without a code. You need access to the same copy and permission to join."
                    }
                    p { "With shared progress, everyone can pause and you share one saved place. With individual progress, the first viewer controls playback and each guest keeps their own place." }
                    h3 { "A watch party" }
                    p {
                        "Use separate accounts on the same server. Each person needs permission to play the same copy. Open "
                        a { class: "inline", href: "{DOCS}start/watch-parties/", "Watch party" }
                        " and enter the code from the host."
                    }
                }
            }
            section { class: "setup-row", id: "players",
                div {
                    h2 { "Choose a player" }
                    p { "data-release": "fallback",
                        "Look for a download on "
                        a { class: "inline", href: RELEASES, "GitHub Releases" }
                        " or use the build guides for the latest source."
                    }
                    div { "data-release": "offered", hidden: true,
                        p { class: "edition", "data-release": "edition", "Player downloads" }
                        p { class: "small",
                            span { "data-release": "description" }
                            " Check the signing notes for Android, Windows and macOS."
                        }
                        a { class: "text-link", "data-release": "notes", href: RELEASES,
                            "Release notes and checksums" Arrow { outward: true }
                        }
                        a { class: "alternate", "data-release": "nightly", hidden: true, href: RELEASES,
                            "See the nightly prerelease" Arrow { outward: true }
                        }
                    }
                }
                div {
                    dl {
                        dt { "Android TV and Android" }
                        dd {
                            "Android 9 or later. Use the TV build with a remote and the phone build with touch."
                            div { class: "packages",
                                Package { file: "ferrex-tv.apk", label: "TV APK" }
                                Package { file: "ferrex-phone.apk", label: "Phone APK" }
                                a { class: "inline", href: "{REPO}/blob/main/mobile/android/README.md#build-debug-apks", "Build the APKs" }
                            }
                        }
                        dt { "iPhone" }
                        dd {
                            "iOS 17 or later with a signed build."
                            div { class: "packages",
                                a { class: "inline", href: "{REPO}/blob/main/mobile/ios/README.md#build-on-a-mac", "Build on a Mac" }
                            }
                        }
                        dt { "macOS" }
                        dd {
                            "A Mac with Apple silicon."
                            div { class: "packages",
                                Package { file: "ferrex-player-macos-aarch64.zip", label: "Mac app (ZIP)" }
                                a { class: "inline", href: "{REPO}/blob/main/crates/ferrex-player/README.md#build-and-run", "Run with Nix" }
                            }
                        }
                        dt { "Windows" }
                        dd {
                            "An x86-64 PC with a Vulkan 1.3 graphics driver from NVIDIA, AMD or Intel."
                            div { class: "packages",
                                Package { file: "ferrex-player-windows-x86_64-setup.exe", label: "Windows installer" }
                                Package { file: "ferrex-player-windows-x86_64.zip", label: "Portable ZIP" }
                                a { class: "inline", href: "{REPO}/blob/main/crates/ferrex-player/README.md#windows", "Build the installer on Linux" }
                            }
                        }
                        dt { "Linux" }
                        dd {
                            "An AMD GPU with Mesa RADV, Vulkan 1.3 and access to the graphics device."
                            div { class: "packages",
                                Package { file: "ferrex-player-linux-x86_64.flatpak", label: "Linux Flatpak" }
                                a { class: "inline", href: "{REPO}/blob/main/crates/ferrex-player/README.md#build-and-run", "Run with Nix" }
                            }
                        }
                    }
                    a { class: "button", href: "{DOCS}start/players/", "Player guide" Arrow { outward: true } }
                    a { class: "text-link", href: "{DOCS}start/", "Connect a player" Arrow { outward: true } }
                }
            }
        }
    }
}

/// Pages only reveals a link when the public release lists this exact file.
/// Every platform retains a guide on plain static hosts and during outages.
#[component]
fn Package(file: &'static str, label: &'static str) -> Element {
    rsx! {
        a {
            class: "download", href: RELEASES, hidden: true,
            "aria-label": "Download {label}", "data-package": file,
            svg { view_box: "0 0 24 24", class: "arrow", "aria-hidden": "true",
                path { d: "M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4" }
            }
            "{label}"
        }
    }
}
