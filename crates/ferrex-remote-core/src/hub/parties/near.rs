//! Which screens are close enough to be heard together. It is a guess from
//! what the server knows, and only ever lets a screen keep better time.
use super::*;
use std::net::IpAddr;

impl Room {
    /// Whether another screen that plays along is close to this one.
    pub(super) fn near(&self, key: DeviceKey) -> bool {
        let plays = |s: &&Screen| {
            s.link.is_some()
                && s.health != PartyHealth::Browsing
                && !self.excluded(s.key)
        };
        let mut playing = self.screens.iter().filter(plays);
        let Some(own) = playing.clone().find(|s| s.key == key) else {
            return false;
        };
        playing.any(|other| {
            other.key != key
                // Somebody sits in front of their own screens, or hears
                // them in the next room.
                && (other.key.account_id == key.account_id
                    || own
                        .address
                        .zip(other.address)
                        .is_some_and(|(a, b)| same_network(a, b)))
        })
    }
}

/// Whether two addresses, as the server sees them, are on one local network.
fn same_network(a: IpAddr, b: IpAddr) -> bool {
    match (a.to_canonical(), b.to_canonical()) {
        // Two devices at home have two addresses. One for both is that of a
        // proxy or a router, and says nothing of who is behind it.
        (IpAddr::V4(a), IpAddr::V4(b)) if a.is_private() && b.is_private() => {
            a != b && a.octets()[..3] == b.octets()[..3]
        }
        // From elsewhere a home has one address. 100.64.0.0/10 belongs to
        // providers and to private overlays such as Tailscale.
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let [first, second, ..] = a.octets();
            let shared = first == 100 && (64..128).contains(&second);
            a == b
                && !shared
                && !a.is_private()
                && !a.is_loopback()
                && !a.is_link_local()
                && !a.is_unspecified()
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            a != b
                && !a.is_loopback()
                && a.segments()[0] & 0xffc0 != 0xfe80
                && a.segments()[..4] == b.segments()[..4]
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_one_home_count_as_one_network() {
        let same = |a: &str, b: &str| {
            let [a, b] = [a, b].map(|ip| ip.parse().unwrap());
            assert_eq!(same_network(a, b), same_network(b, a));
            same_network(a, b)
        };
        assert!(same("192.168.1.20", "192.168.1.31"));
        assert!(same("10.0.20.4", "::ffff:10.0.20.9"));
        assert!(same("203.0.113.7", "203.0.113.7"));
        assert!(same("2001:db8:1:2::5", "2001:db8:1:2:a::9"));

        // Another network of the house, or somebody who dials in.
        assert!(!same("192.168.1.20", "192.168.2.31"));
        // Everybody behind one proxy, router or container gateway.
        assert!(!same("172.17.0.1", "172.17.0.1"));
        assert!(!same("127.0.0.1", "127.0.0.1"));
        assert!(!same("::1", "::1"));
        // Tailscale gives a device one address, wherever it is.
        assert!(!same("100.101.1.2", "100.101.1.3"));
        assert!(!same("100.101.1.2", "100.101.1.2"));
        assert!(!same("203.0.113.7", "203.0.113.8"));
        assert!(!same("192.168.1.20", "203.0.113.7"));
        assert!(!same("2001:db8:1:2::5", "2001:db8:1:3::5"));
        assert!(!same("fe80::1", "fe80::2"));
    }
}
