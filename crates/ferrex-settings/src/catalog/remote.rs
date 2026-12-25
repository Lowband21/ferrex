//! The encrypted connection for devices away from home.

use super::Rule;

section! {
    "remote", "Away from home", "An encrypted connection straight to this server, without a proxy or VPN.";

    ENABLED: bool = "remote.enabled" {
        "Reach the server from anywhere",
        "Devices connect directly. Your router usually has to forward the port.",
        Kind::Switch,
        Fallback::Switch(false),
        older: [OlderName::Same("FERREX_DIRECT_ENABLED")],
    }
    LISTEN: String = "remote.listen" {
        "Listen on",
        "The address and UDP port for these connections.",
        Kind::Socket,
        Fallback::Text("0.0.0.0:33111"),
        older: [OlderName::Same("FERREX_DIRECT_BIND")],
    }
    ADDRESSES: Vec<String> = "remote.addresses" {
        "Addresses for devices",
        "Up to eight names or addresses with a port where the server can be reached, such as media.example.org:33111.",
        Kind::List { of: Item::Text },
        Fallback::List(&[]),
        private: true,
        older: [OlderName::Same("FERREX_DIRECT_ADDRESSES")],
    }
    MAP_PORT: bool = "remote.map_port" {
        "Ask the router to forward the port",
        "Works with routers that support UPnP or NAT-PMP.",
        Kind::Switch,
        Fallback::Switch(false),
        older: [OlderName::Same("FERREX_DIRECT_MAP_PORT")],
    }
    RELAY: Option<String> = "remote.relay" {
        "Relay",
        "Helps devices find a direct path when the router forwards nothing. It never carries films.",
        Kind::Url { https: true },
        Fallback::Text(""),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_DIRECT_RELAY_URL")],
    }
    DIRECTORY: Option<String> = "remote.directory" {
        "Address directory",
        "Tells paired devices your new address when it changes.",
        Kind::Url { https: true },
        Fallback::Text(""),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_DIRECT_DIRECTORY_URL")],
    }
    PUBLISH: bool = "remote.publish" {
        "Publish the address",
        "Keeps the entry in the address directory up to date.",
        Kind::Switch,
        Fallback::Switch(false),
        level: Level::Advanced,
        older: [OlderName::Same("FERREX_DIRECT_PUBLISH")],
    }
    IDENTITY: Option<PathBuf> = "remote.identity" {
        "Identity file",
        "Proves to paired devices that this is their server. Without it they have to be paired again. Leave it empty to keep it in the server's own folder.",
        Kind::Path { folder: false, optional: true },
        Fallback::Text(""),
        level: Level::Advanced,
        place: Place::Machine,
        older: [OlderName::Same("FERREX_DIRECT_KEY_FILE")],
    }
}

pub(super) const RULES: &[Rule] = &[
    Rule {
        key: "remote.publish",
        broken: |settings| {
            settings.get(&PUBLISH)
                && !(settings.get(&ENABLED)
                    && settings.get(&DIRECTORY).is_some()
                    && (settings.get(&MAP_PORT)
                        || !settings.get(&ADDRESSES).is_empty()))
        },
        message: "needs the connection turned on, a directory, and either \
                  addresses for devices or a forwarded port",
    },
    Rule {
        key: "remote.addresses",
        broken: |settings| {
            let addresses = settings.get(&ADDRESSES);
            addresses.len() > 8 || addresses.iter().any(|one| one.len() > 300)
        },
        message: "can hold eight addresses of ordinary length",
    },
];
