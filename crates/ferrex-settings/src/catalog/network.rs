//! How the server is reached on the local network.

use super::Rule;

section! {
    "network", "Network", "How the server is reached at home and through your own proxy.";

    ADDRESS: Option<String> = "network.address" {
        "Web address",
        "Where a browser on another device finds this server, such as https://films.example.org. Phone apps and messages lead to the console there, and programs that bring films and series try it as well.",
        Kind::Url { https: false },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        older: [OlderName::Same("FERREX_SERVER_URL")],
    }
    LISTEN: String = "network.listen" {
        "Listen on",
        "0.0.0.0 answers on every network of this machine, 127.0.0.1 only on the machine itself.",
        Kind::Text { optional: false },
        Fallback::Text("0.0.0.0"),
        older: [OlderName::Same("SERVER_HOST")],
    }
    PORT: u16 = "network.port" {
        "Port",
        "Apps that are already signed in look for the server on the port they know.",
        Kind::Number { min: 1, max: 65_535, unit: "", automatic: false },
        Fallback::Number(3000),
        older: [OlderName::Same("SERVER_PORT")],
    }
    CERTIFICATE: Option<PathBuf> = "network.https.certificate" {
        "Certificate",
        "A PEM file with the whole chain, if Ferrex itself should answer over HTTPS.",
        Kind::Path { folder: false, optional: true },
        Fallback::Text(""),
        older: [OlderName::Same("TLS_CERT_PATH")],
    }
    CERTIFICATE_KEY: Option<PathBuf> = "network.https.key" {
        "Certificate key",
        "The PEM file with the private key that belongs to the certificate.",
        Kind::Path { folder: false, optional: true },
        Fallback::Text(""),
        older: [OlderName::Same("TLS_KEY_PATH")],
    }
    REQUIRE_HTTPS: String = "network.https.require" {
        "Refuse plain HTTP",
        "Automatic refuses it once there is a certificate or a trusted proxy. Without either, passwords cross your home network unencrypted.",
        Kind::Choice { of: &[
            Choice { value: "automatic", title: "Automatic" },
            Choice { value: "always", title: "Always" },
            Choice { value: "never", title: "Never" },
        ] },
        Fallback::Text("automatic"),
        older: [OlderName::Switch {
            name: "ENFORCE_HTTPS",
            on: "always",
            off: "never",
        }],
    }
    OLDEST_TLS: String = "network.https.oldest" {
        "Oldest TLS version",
        "Ferrex apps use 1.3. Allow 1.2 only for an old browser or player.",
        Kind::Choice { of: &[
            Choice { value: "1.3", title: "TLS 1.3" },
            Choice { value: "1.2", title: "TLS 1.2" },
        ] },
        Fallback::Text("1.3"),
        level: Level::Advanced,
        older: [OlderName::Same("TLS_MIN_VERSION")],
    }
    TLS_CIPHERS: Vec<String> = "network.https.ciphers" {
        "TLS ciphers",
        "Leave it empty for all that are safe.",
        Kind::List { of: Item::Text },
        Fallback::List(&[]),
        level: Level::Advanced,
        older: [OlderName::Same("TLS_CIPHER_SUITES")],
    }
    BEHIND_PROXY: bool = "network.proxy.trusted" {
        "Behind a proxy",
        "Turn this on only if every request comes through your own proxy. Ferrex then believes what the proxy says about the visitor's address and HTTPS.",
        Kind::Switch,
        Fallback::Switch(false),
        older: [OlderName::Same("TRUST_PROXY_HEADERS")],
    }
    HSTS_SECONDS: u64 = "network.https.hsts_seconds" {
        "Remember HTTPS",
        "How many seconds browsers insist on HTTPS after a visit. 0 turns it off.",
        Kind::Number { min: 0, max: 63_072_000, unit: "seconds", automatic: false },
        Fallback::Number(31_536_000),
        level: Level::Advanced,
        older: [OlderName::Same("HSTS_MAX_AGE")],
    }
    HSTS_SUBDOMAINS: bool = "network.https.hsts_subdomains" {
        "Remember HTTPS for subdomains",
        "Affects every other service below the same name.",
        Kind::Switch,
        Fallback::Switch(false),
        level: Level::Advanced,
        older: [OlderName::Same("HSTS_INCLUDE_SUBDOMAINS")],
    }
    HSTS_PRELOAD: bool = "network.https.hsts_preload" {
        "Allow HTTPS preloading",
        "Lets browsers ship with the name on their HTTPS list. It is hard to undo.",
        Kind::Switch,
        Fallback::Switch(false),
        level: Level::Advanced,
        older: [OlderName::Same("HSTS_PRELOAD")],
    }
    ORIGINS: Vec<String> = "network.browsers.origins" {
        "Other web pages that may use the server",
        "Web addresses such as https://dash.example. Ferrex's own pages do not need an entry.",
        Kind::List { of: Item::Text },
        Fallback::List(&["http://localhost:3000", "http://localhost:5173"]),
        level: Level::Advanced,
        private: true,
        older: [OlderName::Same("CORS_ALLOWED_ORIGINS")],
    }
    ORIGIN_METHODS: Vec<String> = "network.browsers.methods" {
        "Methods for other web pages",
        "HTTP methods that those pages may use.",
        Kind::List { of: Item::Text },
        Fallback::List(&["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]),
        level: Level::Advanced,
        older: [OlderName::Same("CORS_ALLOWED_METHODS")],
    }
    ORIGIN_HEADERS: Vec<String> = "network.browsers.headers" {
        "Headers for other web pages",
        "HTTP headers that those pages may send.",
        Kind::List { of: Item::Text },
        Fallback::List(&["Authorization", "Content-Type", "X-CSRF-Token"]),
        level: Level::Advanced,
        older: [OlderName::Same("CORS_ALLOWED_HEADERS")],
    }
    ORIGIN_CREDENTIALS: bool = "network.browsers.credentials" {
        "Sign-ins from other web pages",
        "Lets those pages send the visitor's sign-in along.",
        Kind::Switch,
        Fallback::Switch(false),
        level: Level::Advanced,
        older: [OlderName::Same("CORS_ALLOW_CREDENTIALS")],
    }
}

/// Whether requests can arrive encrypted at all.
pub fn has_https(settings: &crate::Settings) -> bool {
    settings.get(&BEHIND_PROXY)
        || (settings.get(&CERTIFICATE).is_some()
            && settings.get(&CERTIFICATE_KEY).is_some())
}

pub(super) const RULES: &[Rule] = &[
    Rule {
        key: "network.https.require",
        broken: |settings| {
            settings.get(&REQUIRE_HTTPS) == "always" && !has_https(settings)
        },
        message: "needs a certificate with its key, or a trusted proxy. \
                  Otherwise nobody could reach the server any more",
    },
    Rule {
        key: "network.https.certificate",
        broken: |settings| {
            settings.get(&CERTIFICATE).is_some()
                != settings.get(&CERTIFICATE_KEY).is_some()
        },
        message: "and its key belong together. Set both or neither",
    },
];
