use dioxus::prelude::*;

use crate::shell::{Arrow, DOCS, RELEASES, REPO};

#[component]
pub(super) fn Setup() -> Element {
    rsx! {
        div { class: "frame setup",
            header { class: "setup-top",
                p { class: "eyeline", "Get Ferrex" }
                h1 { "Start with " span { "one movie." } }
                p { "Run Ferrex for your own library or join a friend’s server. Manage the server in a browser and watch in a native player." }
                div { class: "actions",
                    a { class: "button", href: "#host", "Host a server" Arrow {} }
                    a { class: "tour", href: "#players", "Choose a player" Arrow {} }
                }
            }
            section { class: "setup-row", id: "host",
                h2 { "Host a server" }
                div {
                    p {
                        "Try Ferrex alongside your current server with a single read-only folder. One container includes Ferrex, PostgreSQL and FFmpeg."
                    }
                    ol {
                        li {
                            "On an x86-64 host with Docker Compose, save "
                            a { class: "inline", href: "{REPO}/blob/main/docker-compose.yml", "docker-compose.yml" }
                            " in an empty folder. Keep " code { "./config" } " on local storage. On Windows, "
                            a { class: "inline", href: "{DOCS}install/compose/#docker-desktop-on-windows", "use a managed volume" } "."
                        }
                        li {
                            "Replace " code { "./media" } " with your movie folder. Keep " code { ":/media:ro" }
                            " and set " code { "PUID" } " and " code { "PGID" } " to IDs that can read it. "
                            "Trying a nightly player on a new server? Change the image tag from "
                            code { ":latest" } " to " code { ":nightly" } " before starting it."
                        }
                        li {
                            "Run " code { "docker compose up -d" } ", then "
                            code { "docker compose logs -f ferrex" } ". Copy the setup code and press " code { "Ctrl+C" } "."
                        }
                        li {
                            "Open " code { "http://localhost:3000" } " on the host. Create the first administrator. In "
                            strong { "Metadata" } ", add your TMDB API key for titles, artwork and credits. Add a Films library and scan your folder."
                        }
                    }
                    a { class: "button", href: "{DOCS}install/compose/", "Docker Compose guide" Arrow { outward: true } }
                    a { class: "text-link", href: "{DOCS}install/", "NAS, NixOS and more" Arrow { outward: true } }
                }
            }
            section { class: "setup-row", id: "players",
                div {
                    h2 { "Choose a player" }
                    p { "Already have the app? " a { class: "inline", href: "#connect", "Sign in to your server" } "." }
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
                            "Android 9 or later. Choose the TV build for a remote or the phone build for touch."
                            div { class: "packages",
                                Package { file: "ferrex-tv.apk", label: "TV APK" }
                                Package { file: "ferrex-phone.apk", label: "Phone APK" }
                                a { class: "inline", href: "{REPO}/blob/main/mobile/android/README.md#build-debug-apks", "Build the APKs" }
                            }
                        }
                        dt { "LG TV" }
                        dd {
                            "LG C6H with webOS 26. Add the Ferrex list to Homebrew Channel, then sign in with a phone."
                            div { class: "packages",
                                Package { file: "ferrex-webos.json", label: "Homebrew list" }
                                Package { file: "ferrex-player-webos-arm.ipk", label: "TV app (IPK)" }
                                a { class: "inline", href: "{DOCS}start/lg-tv/", "Install on LG TV" }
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
                            "Apple silicon. HDR adapts to the active display."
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
                            "An AMD GPU with Mesa RADV, Vulkan 1.3 and access to the graphics device. HDR works on compatible Wayland setups."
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
            section { class: "setup-row", id: "connect",
                h2 { "Join a server" }
                div {
                    p {
                        "Open your player, enter the server address and sign in with your own Ferrex account. Ask the person running the server for access if you need it."
                    }
                    h3 { "Sign in to Android TV with your phone" }
                    p {
                        "On an Android phone or iPhone signed in to Ferrex, scan the TV’s QR code over the same local network. Confirm to send the server address. Check the TV name and code, then "
                        a { class: "inline", href: "{DOCS}start/#set-up-android-tv", "approve the sign-in" } " separately."
                    }
                    h3 { "Add a second screen" }
                    p {
                        "Sign in to both players with the same account. Start a movie on the TV, open "
                        a { class: "inline", href: "{DOCS}start/devices/", "Devices" }
                        " and choose " strong { "Add" } " next to your Android phone. "
                        strong { "Remove" } " stops just the phone. On iPhone, start playback from the phone itself."
                    }
                    h3 { "Watch with friends" }
                    p {
                        "On separate accounts, open "
                        a { class: "inline", href: "{DOCS}start/watch-parties/", "Watch party" }
                        " and enter the host’s six-character code. Each person needs access to the same copy."
                    }
                    p {
                        "Is someone watching a "
                        a { class: "inline", href: "{DOCS}start/channels/#watch-together", "shared channel" }
                        "? If you have permission to join, choose " strong { "Play" } " or " strong { "Resume" }
                        " to pick up at the current scene without a code."
                    }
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
