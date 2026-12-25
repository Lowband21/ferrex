//! Where others find this server.

use crate::infra::app_state::AppState;
use ferrex_settings::{Settings, catalog::network};
use url::{Host, Url};

/// Where a browser on another device finds this server, without a slash at
/// the end. Nothing, if nobody entered it, or only one that leads every
/// device to itself.
pub fn web(settings: &Settings) -> Option<String> {
    let address = Url::parse(&settings.get(&network::ADDRESS)?).ok()?;
    (!means_itself(&address)).then(|| plain(address))
}

/// An address that somebody entered, without a slash at the end. Whoever
/// copies it from a browser often has the page as well.
pub fn plain(mut address: Url) -> String {
    address.set_query(None);
    address.set_fragment(None);
    address.as_str().trim_end_matches('/').to_owned()
}

/// Whether an address means the machine itself that uses it, as `localhost`
/// does. In a container, that is only the container.
pub fn means_itself(address: &Url) -> bool {
    match address.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(address)) => {
            address.is_loopback() || address.is_unspecified()
        }
        Some(Host::Ipv6(address)) => {
            address.is_loopback() || address.is_unspecified()
        }
        None => false,
    }
}

/// Whether this server itself speaks `http` or `https`.
pub fn scheme(state: &AppState) -> &'static str {
    let certificate = state.settings().get(&network::CERTIFICATE);
    if certificate.is_some() {
        "https"
    } else {
        "http"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_settings::{Declared, Layer, Value};

    #[test]
    fn only_what_other_devices_can_open_is_told() {
        let told = |entered: &str| {
            let mut set = Layer::default();
            let entered = Some(Value::from(entered));
            set.set(network::ADDRESS.setting(), entered);
            web(&Settings::new(Declared::default(), set))
        };
        for (entered, address) in [
            ("https://films.example.org/", "https://films.example.org"),
            ("http://nas:3000/#overview", "http://nas:3000"),
            ("https://a.example/films/?b=c", "https://a.example/films"),
        ] {
            assert_eq!(told(entered).as_deref(), Some(address));
        }
        for itself in [
            "",
            "http://localhost:3000",
            "http://127.0.0.1:3000",
            "http://0.0.0.0:3000",
            "http://[::1]:3000",
            "http://[::]:3000",
        ] {
            assert_eq!(told(itself), None, "{itself}");
        }
    }
}
