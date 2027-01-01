//! Where requests to an origin may go.
//!
//! An administrator chose the address of an origin, but not where the origin
//! sends us from there. A provider on the Internet has no business with the
//! router at home, so it cannot lead this server to it.

use reqwest::{
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::Policy,
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
};
use url::{Host, Url};

/// How often an origin may send a request on.
const HOPS: usize = 5;

/// Lets requests go to the origin itself, and to where it may lead.
#[derive(Debug, Clone)]
pub struct Fence {
    host: String,
    port: Option<u16>,
    /// The origin is in the same house, and may send us to another machine
    /// there.
    home: bool,
}

impl Fence {
    /// Looks up where `base` is.
    pub async fn around(base: &Url) -> Self {
        let found = look_up(base).await;
        Self::at(base, !found.is_empty() && is_private(&found))
    }

    /// The same for an origin that somebody connected earlier. Its name can
    /// lead elsewhere by now, but one that was outside does not lead home.
    pub async fn kept(base: &Url, home: bool) -> Self {
        // Nobody may be able to look it up at the moment.
        Self::at(base, home && is_private(&look_up(base).await))
    }

    fn at(base: &Url, home: bool) -> Self {
        Self {
            host: base.host_str().unwrap_or_default().to_owned(),
            port: base.port_or_known_default(),
            home,
        }
    }

    /// Whether the origin is in the same house as this server.
    pub fn is_home(&self) -> bool {
        self.home
    }

    fn is_origin(&self, host: &str) -> bool {
        let bare = |host: &str| host.trim_matches(['[', ']']).to_lowercase();
        bare(host) == bare(&self.host)
    }

    fn allows(&self, address: IpAddr) -> bool {
        is_public(address) || (self.home && is_in_a_house(address))
    }

    /// Whether a request may go on to `url`. A name is only looked up later,
    /// where [`Resolve`] decides about it.
    pub fn allows_url(&self, url: &Url) -> bool {
        if !matches!(url.scheme(), "http" | "https") {
            return false;
        }
        let Some(host) = url.host_str() else {
            return false;
        };
        if self.is_origin(host) {
            // Another port of a public address is as good as another address.
            // At home it can be anything.
            return !self.home || url.port_or_known_default() == self.port;
        }
        match url.host() {
            Some(Host::Ipv4(address)) => self.allows(IpAddr::V4(address)),
            Some(Host::Ipv6(address)) => self.allows(IpAddr::V6(address)),
            Some(Host::Domain(_)) => true,
            None => false,
        }
    }

    /// Follows an origin as far as it may lead.
    pub fn policy(&self) -> Policy {
        let fence = self.clone();
        Policy::custom(move |attempt| {
            if attempt.previous().len() > HOPS
                || !fence.allows_url(attempt.url())
            {
                return attempt.error("leads outside");
            }
            attempt.follow()
        })
    }
}

impl Resolve for Fence {
    fn resolve(&self, name: Name) -> Resolving {
        let fence = self.clone();
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            // One at home can have any address there, also that of this
            // machine. One outside could point its name at home at any time.
            let own = fence.home && fence.is_origin(name.as_str());
            let found = found.filter(|one| own || fence.allows(one.ip()));
            let found: Vec<SocketAddr> = found.collect();
            if found.is_empty() {
                return Err("no address that is allowed".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

async fn look_up(base: &Url) -> Vec<IpAddr> {
    match base.host() {
        Some(Host::Ipv4(address)) => vec![IpAddr::V4(address)],
        Some(Host::Ipv6(address)) => vec![IpAddr::V6(address)],
        Some(Host::Domain(name)) => {
            let port = base.port_or_known_default().unwrap_or(0);
            let found = tokio::net::lookup_host((name, port)).await;
            let found = found.map(|all| all.map(|one| one.ip()));
            found.map(Iterator::collect).unwrap_or_default()
        }
        None => Vec::new(),
    }
}

fn is_private(found: &[IpAddr]) -> bool {
    found.iter().all(|one| !is_public(*one))
}

/// For [`reqwest::ClientBuilder::dns_resolver`].
impl From<Fence> for Arc<dyn Resolve> {
    fn from(fence: Fence) -> Self {
        Arc::new(fence)
    }
}

/// Behind a router, where only people of the house get to.
fn is_in_a_house(address: IpAddr) -> bool {
    match plain(address) {
        IpAddr::V4(address) => address.is_private() || is_shared(address),
        IpAddr::V6(address) => is_unique_local(address),
    }
}

fn is_public(address: IpAddr) -> bool {
    match plain(address) {
        IpAddr::V4(address) => {
            let [a, b, c, _] = address.octets();
            !(address.is_private()
                || address.is_loopback()
                || address.is_link_local()
                || address.is_unspecified()
                || address.is_broadcast()
                || address.is_multicast()
                || address.is_documentation()
                || is_shared(address)
                || a == 0
                || a >= 240
                // For protocols and for measuring networks.
                || (a, b, c) == (192, 0, 0)
                || (a == 198 && (b & 0xfe) == 18))
        }
        IpAddr::V6(address) => {
            let first = address.segments()[0];
            !(address.is_loopback()
                || address.is_unspecified()
                || address.is_multicast()
                || is_unique_local(address)
                || (first & 0xffc0) == 0xfe80
                || address.segments()[..2] == [0x2001, 0xdb8])
        }
    }
}

/// An IPv4 address can be written as an IPv6 one, and leads to the same place.
fn plain(address: IpAddr) -> IpAddr {
    let IpAddr::V6(six) = address else {
        return address;
    };
    if let Some(four) = six.to_ipv4_mapped() {
        return IpAddr::V4(four);
    }
    let parts = six.segments();
    if parts[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [a, b] = parts[6].to_be_bytes();
        let [c, d] = parts[7].to_be_bytes();
        return IpAddr::V4(Ipv4Addr::new(a, b, c, d));
    }
    address
}

/// 100.64.0.0/10, which some networks and VPNs use like a private one.
fn is_shared(address: Ipv4Addr) -> bool {
    let [a, b, ..] = address.octets();
    a == 100 && (b & 0xc0) == 64
}

fn is_unique_local(address: Ipv6Addr) -> bool {
    (address.segments()[0] & 0xfe00) == 0xfc00
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fence(base: &str) -> Fence {
        Fence::around(&Url::parse(base).unwrap()).await
    }

    fn allowed(fence: &Fence, url: &str) -> bool {
        fence.allows_url(&Url::parse(url).unwrap())
    }

    #[tokio::test]
    async fn a_name_from_outside_does_not_lead_home_later() {
        // The name of a provider can lead to this machine from one day on.
        let base = Url::parse("http://localhost:9191/").unwrap();
        for (home, found) in [(true, true), (false, false)] {
            let fence = Fence::kept(&base, home).await;
            assert_eq!(fence.is_home(), home);
            let name = "localhost".parse().unwrap();
            assert_eq!(fence.resolve(name).await.is_ok(), found);
        }
        assert!(Fence::around(&base).await.is_home());
        let outside = Url::parse("http://93.184.216.34/").unwrap();
        assert!(!Fence::kept(&outside, true).await.is_home());
    }

    #[tokio::test]
    async fn a_provider_on_the_internet_does_not_lead_home() {
        let fence = fence("http://93.184.216.34:8080/").await;
        for url in [
            "http://93.184.216.34:8080/movie",
            "http://93.184.216.34:9000/movie",
            "https://1.1.1.1/movie",
            "https://cdn.example.org/movie",
            "http://[2606:4700:4700::1111]/movie",
        ] {
            assert!(allowed(&fence, url), "{url}");
        }
        for url in [
            "http://192.168.1.1/",
            "http://10.0.0.5/",
            "http://127.0.0.1:5432/",
            "http://169.254.169.254/latest/meta-data",
            "http://100.100.1.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[::ffff:192.168.1.1]/",
            "http://[64:ff9b::c0a8:101]/",
            "file:///etc/passwd",
            "ftp://1.1.1.1/movie",
        ] {
            assert!(!allowed(&fence, url), "{url}");
        }
        // A name is decided where it is looked up.
        let localhost: Name = "localhost".parse().unwrap();
        assert!(fence.resolve(localhost).await.is_err());
    }

    #[tokio::test]
    async fn one_at_home_can_send_us_to_a_neighbour_or_out() {
        let fence = fence("http://192.168.1.20:9191/").await;
        for url in [
            "http://192.168.1.20:9191/movie?session_id=1",
            "http://192.168.1.30:8080/movie",
            "https://1.1.1.1/movie",
        ] {
            assert!(allowed(&fence, url), "{url}");
        }
        for url in [
            // Something else on the same machine, or on this one.
            "http://192.168.1.20:5432/",
            "http://127.0.0.1:3000/",
            "http://169.254.169.254/",
        ] {
            assert!(!allowed(&fence, url), "{url}");
        }
    }

    #[tokio::test]
    async fn one_on_this_machine_reaches_only_itself_here() {
        let fence = fence("http://127.0.0.1:9191/").await;
        assert!(allowed(&fence, "http://127.0.0.1:9191/movie"));
        assert!(!allowed(&fence, "http://127.0.0.1:5432/"));
        let own: Name = "127.0.0.1".parse().unwrap();
        assert!(fence.resolve(own).await.is_ok());
    }
}
