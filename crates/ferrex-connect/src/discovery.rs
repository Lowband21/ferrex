//! Bounded, signed address discovery. A directory can change routes, never pins.
use std::{
    future::Future,
    net::SocketAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{EndpointId, SecretKey, Signature};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::{ConnectionDescriptor, IdentityMismatch, NoDirectPath};

/// Maximum directory request or response, including JSON framing.
pub const MAX_RECORD_BYTES: usize = 16 * 1024;
/// The longest time a signed address update may remain valid.
pub const MAX_RECORD_LIFETIME: u64 = 600;
/// Connection codes are discovery only and expire after ten minutes.
pub const CODE_LIFETIME: u64 = 600;
const DOMAIN: &[u8] = b"ferrex-address-record-v1\0";
const JOIN_PATH: &str = "/ferrex-connect/join/";

/// Canonical field order and encoding are part of the v1 signing protocol.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddressRecord {
    pub version: u32,
    pub server_id: Uuid,
    pub endpoint_key: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    /// Sorted, distinct, canonical public socket addresses. No DNS indirection.
    pub addresses: Vec<String>,
}

/// Ed25519 signature by the already-pinned transport key.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedAddressRecord {
    pub record: AddressRecord,
    pub signature: String,
}

impl SignedAddressRecord {
    pub fn sign(
        key: &SecretKey,
        mut record: AddressRecord,
    ) -> anyhow::Result<Self> {
        record.endpoint_key = key.public().to_string();
        record.addresses.sort();
        record.addresses.dedup();
        let signature = URL_SAFE_NO_PAD
            .encode(key.sign(&signing_bytes(&record)?).to_bytes());
        let signed = Self { record, signature };
        signed.verify_structure()?;
        Ok(signed)
    }

    /// Validate a stored high-water record even when its addresses have expired.
    pub fn verify_structure(&self) -> anyhow::Result<()> {
        let r = &self.record;
        ensure!(
            r.version == 1 && !r.server_id.is_nil() && r.sequence > 0,
            "invalid address record identity or version"
        );
        let key: EndpointId =
            r.endpoint_key.parse().context("invalid record key")?;
        ensure!(r.endpoint_key == key.to_string(), "noncanonical record key");
        ensure!(
            r.issued_at > 0
                && r.expires_at > r.issued_at
                && r.expires_at - r.issued_at <= MAX_RECORD_LIFETIME,
            "invalid address record lifetime"
        );
        ensure!(
            !r.addresses.is_empty() && r.addresses.len() <= 8,
            "invalid address candidate count"
        );
        ensure!(
            r.addresses.windows(2).all(|w| w[0] < w[1]),
            "noncanonical address candidates"
        );
        for address in &r.addresses {
            ensure!(address.len() <= 64, "oversized address candidate");
            let socket: SocketAddr = address.parse().context(
                "directory candidates must be literal socket addresses",
            )?;
            ensure!(
                is_public_candidate(socket) && socket.to_string() == *address,
                "directory candidate is not a canonical public address"
            );
        }
        ensure!(
            self.signature.len() == 86,
            "invalid address signature length"
        );
        let bytes: [u8; 64] = URL_SAFE_NO_PAD
            .decode(&self.signature)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid signature"))?;
        key.verify(&signing_bytes(r)?, &Signature::from_bytes(&bytes))
            .context("invalid address signature")?;
        Ok(())
    }

    pub fn verify_at(&self, now: u64) -> anyhow::Result<()> {
        self.verify_structure()?;
        ensure!(
            self.record.issued_at <= now.saturating_add(30)
                && self.record.expires_at > now,
            "address record is expired or from the future"
        );
        Ok(())
    }

    pub fn verify_for(
        &self,
        pinned: &ConnectionDescriptor,
        previous: Option<&Self>,
        now: u64,
    ) -> anyhow::Result<()> {
        self.verify_at(now)?;
        ensure!(
            self.record.server_id == pinned.server_id
                && self.record.endpoint_key
                    == pinned.endpoint_key.to_ascii_lowercase(),
            "address record does not match the saved server"
        );
        if let Some(previous) = previous {
            ensure!(
                self.record.sequence > previous.record.sequence
                    || self == previous,
                "address record replay refused"
            );
        }
        Ok(())
    }

    /// Use only after verifying the record and its expected identity.
    pub fn descriptor(&self, directory_url: String) -> ConnectionDescriptor {
        ConnectionDescriptor {
            version: 1,
            server_id: self.record.server_id,
            endpoint_key: self.record.endpoint_key.clone(),
            addresses: self.record.addresses.clone(),
            directory_url: Some(directory_url),
            relay_url: None,
        }
    }
}

fn signing_bytes(record: &AddressRecord) -> anyhow::Result<Vec<u8>> {
    let mut bytes = DOMAIN.to_vec();
    bytes.extend(serde_json::to_vec(record)?);
    ensure!(bytes.len() <= MAX_RECORD_BYTES, "address record too large");
    Ok(bytes)
}

/// Conservative public-unicast policy for untrusted directory candidates.
/// Explicit owner descriptors can still name LAN addresses and DNS names.
pub fn is_public_candidate(address: SocketAddr) -> bool {
    if address.port() == 0 {
        return false;
    }
    match address {
        SocketAddr::V4(v4) => {
            let [a, b, c, _] = v4.ip().octets();
            !(matches!(a, 0 | 10 | 127 | 224..=255)
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192
                    && ((b == 0 && (c == 0 || c == 2))
                        || (b == 88 && c == 99)
                        || b == 168))
                || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                || (a == 203 && b == 0 && c == 113))
        }
        SocketAddr::V6(v6) => {
            let s = v6.ip().segments();
            v6.scope_id() == 0
                && v6.flowinfo() == 0
                && s[0] & 0xe000 == 0x2000
                && !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8))
                && s[0] != 0x2002
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
}

pub fn unix_now() -> anyhow::Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

/// Validate and normalize an operator-supplied HTTPS directory base.
pub fn directory_base(input: &str) -> anyhow::Result<url::Url> {
    ensure!(input.len() <= 2048, "directory URL too long");
    let mut base = url::Url::parse(input).context("invalid directory URL")?;
    ensure!(
        base.scheme() == "https"
            && base.host_str().is_some()
            && base.username().is_empty()
            && base.password().is_none()
            && base.query().is_none()
            && base.fragment().is_none(),
        "directory must be HTTPS without credentials, query or fragment"
    );
    let path = format!("{}/", base.path().trim_end_matches('/'));
    base.set_path(&path);
    Ok(base)
}

/// Receipt contains public discovery information only.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicationReceipt {
    pub code: String,
    pub expires_at: u64,
}
impl PublicationReceipt {
    pub fn join_link(
        &self,
        directory: &str,
        now: u64,
    ) -> anyhow::Result<String> {
        ensure!(
            valid_code(&self.code)
                && self.expires_at > now
                && self.expires_at <= now.saturating_add(CODE_LIFETIME + 30),
            "connection code is invalid or expired"
        );
        Ok(directory_base(directory)?
            .join(&format!("{}{code}", &JOIN_PATH[1..], code = self.code))?
            .to_string())
    }
}

pub fn valid_code(code: &str) -> bool {
    code.len() == 10
        && code
            .bytes()
            .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b))
}

/// A join link explicitly names the trusted directory for first-time pairing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinLink {
    pub directory: String,
    pub code: String,
}

/// Reserved join paths are explicit discovery inputs, never legacy HTTP origins.
pub fn is_directory_connection_link(input: &str) -> bool {
    input
        .trim()
        .split(['?', '#'])
        .next()
        .is_some_and(|value| value.contains(JOIN_PATH))
}

/// Private routes belong to a running player and cannot be saved or shared.
pub fn validate_chooser_input(input: &str) -> anyhow::Result<()> {
    ensure!(
        !input.contains("/__ferrex_connect/"),
        "This is a temporary playback address. Ask the server owner for a connection link"
    );
    ensure!(input.len() <= 32 * 1024, "Connection link is too long");
    Ok(())
}

/// Resolve public sharing information without opening a media route or signing in.
pub async fn resolve_connection_link(
    input: &str,
) -> anyhow::Result<ConnectionDescriptor> {
    if input.trim().starts_with("ferrex://connect/") {
        return ConnectionDescriptor::from_link(input);
    }
    let link = JoinLink::parse(input)?;
    DirectoryClient::new(&link.directory)?
        .join(&link.code)
        .await
}
impl JoinLink {
    pub fn parse(input: &str) -> anyhow::Result<Self> {
        ensure!(input.len() <= 2200, "connection link too long");
        let mut url = directory_base(input.trim())?;
        let path = url.path().trim_end_matches('/');
        let (prefix, code) = path
            .rsplit_once(JOIN_PATH)
            .context("not a directory connection link")?;
        ensure!(valid_code(code), "invalid connection code");
        let code = code.to_owned();
        let prefix = prefix.to_owned();
        url.set_path(&prefix);
        Ok(Self {
            directory: url.to_string().trim_end_matches('/').to_owned(),
            code,
        })
    }
}

/// HTTPS only, no redirects/proxies/account credentials, bounded time and body.
#[derive(Clone, Debug)]
pub struct DirectoryClient {
    http: reqwest::Client,
    base: url::Url,
}
fn http_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
}
impl DirectoryClient {
    pub fn new(base: &str) -> anyhow::Result<Self> {
        Ok(Self {
            base: directory_base(base)?,
            http: http_builder().build()?,
        })
    }
    pub async fn lookup(
        &self,
        endpoint_key: &str,
    ) -> anyhow::Result<SignedAddressRecord> {
        let key: EndpointId = endpoint_key.parse()?;
        self.get(&format!("v1/servers/{key}")).await
    }
    pub async fn join(
        &self,
        code: &str,
    ) -> anyhow::Result<ConnectionDescriptor> {
        ensure!(valid_code(code), "invalid connection code");
        let record: SignedAddressRecord =
            self.get(&format!("v1/join/{code}")).await?;
        record.verify_at(unix_now()?)?;
        let descriptor = record
            .descriptor(self.base.to_string().trim_end_matches('/').to_owned());
        descriptor.validate()?;
        Ok(descriptor)
    }
    pub async fn publish(
        &self,
        record: &SignedAddressRecord,
    ) -> anyhow::Result<PublicationReceipt> {
        record.verify_at(unix_now()?)?;
        let body = serde_json::to_vec(record)?;
        ensure!(body.len() <= MAX_RECORD_BYTES, "publication too large");
        let response = self
            .http
            .post(self.base.join("v1/records")?)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        let receipt: PublicationReceipt = bounded_json(response).await?;
        receipt.join_link(self.base.as_str(), unix_now()?)?;
        Ok(receipt)
    }
    async fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        bounded_json(
            self.http
                .get(self.base.join(path)?)
                .send()
                .await
                .map_err(reqwest::Error::without_url)?,
        )
        .await
    }
}
async fn bounded_json<T: DeserializeOwned>(
    mut response: reqwest::Response,
) -> anyhow::Result<T> {
    ensure!(
        response.status().is_success(),
        "directory lookup or publication refused"
    );
    ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= MAX_RECORD_BYTES as u64),
        "directory response too large"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        ensure!(
            bytes.len() + chunk.len() <= MAX_RECORD_BYTES,
            "directory response too large"
        );
        bytes.extend(chunk);
    }
    Ok(serde_json::from_slice(&bytes).context("invalid directory response")?)
}

/// Race two routes to the same pinned peer. The first success wins. An
/// identity refusal is final, and a failed helper cannot cancel a live dial.
pub(crate) async fn race_routes<T>(
    first: impl Future<Output = anyhow::Result<T>>,
    second: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    use futures_util::future::Either;
    tokio::pin!(first, second);
    let (result, remaining) = tokio::select! {
        biased;
        result = &mut first => (result, Either::Left(second)),
        result = &mut second => (result, Either::Right(first)),
    };
    let Err(error) = result else { return result };
    if error.is::<IdentityMismatch>() {
        return Err(error);
    }
    match remaining.await {
        Err(other)
            if error.is::<NoDirectPath>()
                && !other.is::<IdentityMismatch>() =>
        {
            Err(error)
        }
        other => other,
    }
}

/// Used by the bridge under its overall twelve-second cancellation deadline.
/// Closures keep test-owned routing out of the production network adapters.
pub(crate) async fn connect_with_discovery<T, D, DF, L, LF>(
    saved: &ConnectionDescriptor,
    previous: &mut Option<SignedAddressRecord>,
    mut dial: D,
    lookup: L,
) -> anyhow::Result<T>
where
    D: FnMut(ConnectionDescriptor) -> DF,
    DF: Future<Output = anyhow::Result<T>>,
    L: FnOnce() -> LF,
    LF: Future<Output = anyhow::Result<SignedAddressRecord>>,
{
    if saved.directory_url.is_none() {
        return dial(saved.clone()).await;
    }
    let mut route = saved.clone();
    if let Some(record) = previous
        .as_ref()
        .filter(|r| r.verify_at(unix_now().unwrap_or(0)).is_ok())
    {
        route.addresses = record.record.addresses.clone();
    }
    // Give a healthy saved route a head start without serializing an entire
    // QUIC timeout ahead of discovery. A quick failure bypasses the delay.
    let mut original = std::pin::pin!(dial(route.clone()));
    let failed = tokio::select! {
        biased;
        result = &mut original => match result {
            Err(error) if !error.is::<IdentityMismatch>() => Some(error),
            other => return other,
        },
        _ = tokio::time::sleep(Duration::from_millis(500)) => None,
    };
    let refresh = async {
        let record = tokio::time::timeout(Duration::from_secs(2), lookup())
            .await
            .context("directory lookup timed out")??;
        record.verify_for(saved, previous.as_ref(), unix_now()?)?;
        let changed = record.record.addresses.iter().any(|address| {
            !route.addresses.contains(address)
                && !saved.addresses.contains(address)
        });
        route.addresses = record.record.addresses.clone();
        *previous = Some(record);
        ensure!(changed, "directory returned the same route");
        dial(route).await
    };
    // A pending assisted dial still gets its full direct-path budget, even
    // when the directory is unavailable or only confirms the saved address.
    race_routes(
        async {
            match failed {
                Some(error) => Err(error),
                None => original.await,
            }
        },
        refresh,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signed(
        key: &SecretKey,
        server: Uuid,
        sequence: u64,
        now: u64,
    ) -> SignedAddressRecord {
        SignedAddressRecord::sign(
            key,
            AddressRecord {
                version: 1,
                server_id: server,
                endpoint_key: String::new(),
                sequence,
                issued_at: now,
                expires_at: now + 300,
                addresses: vec!["8.8.8.8:33111".into()],
            },
        )
        .unwrap()
    }

    #[test]
    fn signatures_expiry_pins_replay_and_public_candidates_are_enforced() {
        let key = SecretKey::generate();
        let now = 1000;
        let server = Uuid::new_v4();
        let first = signed(&key, server, 1, now);
        let pin = first.descriptor("https://directory.example".into());
        first.verify_for(&pin, None, now).unwrap();
        first.verify_for(&pin, Some(&first), now).unwrap();
        let second = signed(&key, server, 2, now);
        second.verify_for(&pin, Some(&first), now).unwrap();
        assert!(first.verify_for(&pin, Some(&second), now).is_err());
        let mut forged = second.clone();
        forged.record.addresses[0] = "1.1.1.1:33111".into();
        assert!(forged.verify_for(&pin, None, now).is_err());
        assert!(first.verify_for(&pin, None, now + 300).is_err());
        assert!(first.verify_at(now - 31).is_err());
        assert!(
            signed(&SecretKey::generate(), server, 3, now)
                .verify_for(&pin, None, now)
                .is_err()
        );
        assert!(
            signed(&key, Uuid::new_v4(), 3, now)
                .verify_for(&pin, None, now)
                .is_err()
        );
        let mut equivocation = first.record.clone();
        equivocation.addresses = vec!["1.1.1.1:33111".into()];
        assert!(
            SignedAddressRecord::sign(&key, equivocation)
                .unwrap()
                .verify_for(&pin, Some(&first), now)
                .is_err()
        );
        for address in [
            "0.0.0.1:1",
            "10.1.2.3:1",
            "100.64.0.1:1",
            "127.0.0.1:1",
            "169.254.1.1:1",
            "172.16.0.1:1",
            "192.0.0.8:1",
            "192.0.2.1:1",
            "192.88.99.1:1",
            "192.168.1.1:1",
            "198.18.0.1:1",
            "198.51.100.1:1",
            "203.0.113.1:1",
            "224.0.0.1:1",
            "255.255.255.255:1",
            "[::1]:1",
            "[::ffff:8.8.8.8]:1",
            "[64:ff9b::808:808]:1",
            "[2001::1]:1",
            "[2001:db8::1]:1",
            "[2002:808:808::1]:1",
            "[3fff::1]:1",
            "[fc00::1]:1",
            "[fe80::1]:1",
            "[ff02::1]:1",
            "8.8.8.8:0",
        ] {
            assert!(
                !is_public_candidate(address.parse().unwrap()),
                "{address}"
            );
        }
        assert!(is_public_candidate("8.8.8.8:33111".parse().unwrap()));
        assert!(is_public_candidate(
            "[2606:4700:4700::1111]:33111".parse().unwrap()
        ));
        let mut dns = first.record.clone();
        dns.addresses = vec!["media.example:33111".into()];
        assert!(SignedAddressRecord::sign(&key, dns).is_err());
    }

    #[test]
    fn join_links_keep_the_explicit_https_directory_and_expiry() {
        let receipt = PublicationReceipt {
            code: "01ABCDEFYZ".into(),
            expires_at: 1200,
        };
        let link = receipt
            .join_link("https://directory.example/base", 1000)
            .unwrap();
        assert_eq!(
            link,
            "https://directory.example/base/ferrex-connect/join/01ABCDEFYZ"
        );
        assert_eq!(
            JoinLink::parse(&link).unwrap(),
            JoinLink {
                directory: "https://directory.example/base".into(),
                code: receipt.code.clone()
            }
        );
        assert!(
            receipt
                .join_link("https://directory.example", 1200)
                .is_err()
        );
        for input in [
            "http://directory.example",
            "https://user:password@directory.example",
            "https://directory.example/?redirect=evil",
            "https://directory.example/#fragment",
        ] {
            assert!(directory_base(input).is_err());
        }
        assert!(JoinLink::parse("https://legacy.example/api/v1").is_err());
    }

    #[tokio::test]
    async fn saved_route_survives_helper_failure_and_invalid_updates_never_dial()
     {
        let key = SecretKey::generate();
        let now = unix_now().unwrap();
        let record = signed(&key, Uuid::new_v4(), 2, now);
        let saved = record.descriptor("https://directory.invalid".into());
        let mut previous = None;
        let result = connect_with_discovery(
            &saved,
            &mut previous,
            |_| async { Ok(42) },
            || async { panic!("healthy route must not ask directory") },
        )
        .await
        .unwrap();
        assert_eq!(result, 42);
        let mut wrong = record.clone();
        wrong.record.server_id = Uuid::new_v4();
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        assert!(
            connect_with_discovery::<(), _, _, _, _>(
                &saved,
                &mut previous,
                |_| async {
                    attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    anyhow::bail!("offline")
                },
                || async { Ok(wrong) }
            )
            .await
            .is_err()
        );
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(previous.is_none());
    }

    #[tokio::test]
    async fn returning_to_lan_keeps_local_hints_beside_a_cached_public_record()
    {
        let key = SecretKey::generate();
        let record = signed(&key, Uuid::new_v4(), 2, unix_now().unwrap());
        let mut saved = record.descriptor("https://directory.invalid".into());
        saved.addresses = vec!["192.168.1.10:33111".into()];
        let original = &saved;
        let mut previous = Some(record);
        connect_with_discovery(
            original,
            &mut previous,
            |route| async move {
                crate::descriptor::connect(
                    original,
                    &route,
                    |candidate| async move {
                        let hints: Vec<_> =
                            candidate.ip_addrs().copied().collect();
                        assert!(
                            hints.contains(
                                &"192.168.1.10:33111".parse().unwrap()
                            )
                        );
                        assert!(
                            hints.contains(&"8.8.8.8:33111".parse().unwrap())
                        );
                        Ok(())
                    },
                )
                .await
            },
            || async {
                panic!("LAN recovery should not require the directory")
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_directory_confirmation_keeps_the_pending_dial_and_its_path_budget()
     {
        let key = SecretKey::generate();
        let record = signed(&key, Uuid::new_v4(), 2, unix_now().unwrap());
        let saved = record.descriptor("https://directory.invalid".into());
        let mut previous = None;
        let looked_up = tokio::sync::Notify::new();
        let mut attempts = 0;
        let connect = connect_with_discovery(
            &saved,
            &mut previous,
            |_| {
                attempts += 1;
                async {
                    looked_up.notified().await;
                    Ok(42)
                }
            },
            || async {
                looked_up.notify_one();
                Ok(record.clone())
            },
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), connect)
                .await
                .unwrap()
                .unwrap(),
            42
        );
        assert_eq!(attempts, 1);
        assert_eq!(previous.unwrap(), record);
    }

    #[tokio::test]
    async fn identity_refusal_cancels_discovery_and_is_never_retried() {
        let key = SecretKey::generate();
        let record = signed(&key, Uuid::new_v4(), 1, unix_now().unwrap());
        let saved = record.descriptor("https://directory.invalid".into());
        let error = connect_with_discovery::<(), _, _, _, _>(
            &saved,
            &mut None,
            |_| async { Err(IdentityMismatch.into()) },
            || async { panic!("identity refusal must stop here") },
        )
        .await
        .unwrap_err();
        assert!(error.is::<IdentityMismatch>());
        let error = race_routes::<()>(std::future::pending(), async {
            Err(IdentityMismatch.into())
        })
        .await
        .unwrap_err();
        assert!(error.is::<IdentityMismatch>());
    }

    #[tokio::test]
    async fn failed_helpers_do_not_mask_a_direct_path_or_identity_refusal() {
        let error =
            race_routes::<()>(async { Err(NoDirectPath.into()) }, async {
                anyhow::bail!("directory offline")
            })
            .await
            .unwrap_err();
        assert!(error.is::<NoDirectPath>());

        let error =
            race_routes::<()>(async { Err(NoDirectPath.into()) }, async {
                Err(IdentityMismatch.into())
            })
            .await
            .unwrap_err();
        assert!(error.is::<IdentityMismatch>());
    }

    #[tokio::test]
    async fn changed_signed_address_reconnects_real_quic_without_a_relay() {
        let key = SecretKey::generate();
        let now = unix_now().unwrap();
        let record = signed(&key, Uuid::new_v4(), 1, now);
        let server = crate::direct_endpoint(
            key,
            "127.0.0.1:0".parse().unwrap(),
            false,
            None,
        )
        .await
        .unwrap();
        let actual = *server.addr().ip_addrs().next().unwrap();
        let stale = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut saved = record.descriptor("https://directory.invalid".into());
        saved.addresses = vec![stale.local_addr().unwrap().to_string()];
        let peer = server.clone();
        let accepted =
            tokio::spawn(
                async move { peer.accept().await.unwrap().await.unwrap() },
            );
        let client = crate::client_endpoint(None).await.unwrap();
        let mut previous = None;
        let original = &saved;
        let connect = connect_with_discovery(
            &saved,
            &mut previous,
            |mut route| {
                let client = client.clone();
                async move {
                    // Test-owned translation of the signed public candidate to our
                    // isolated peer. Production has no candidate-translation hook.
                    if route.addresses[0] == "8.8.8.8:33111" {
                        route.addresses[0] = actual.to_string();
                    }
                    crate::descriptor::connect(original, &route, |target| {
                        let client = client.clone();
                        async move { Ok(client.connect(target, crate::ALPN).await?) }
                    }).await
                }
            },
            || async { Ok(record.clone()) },
        );
        let start = std::time::Instant::now();
        let connection = tokio::time::timeout(Duration::from_secs(3), connect)
            .await
            .expect("stale direct hint held up the replacement")
            .unwrap();
        println!("stale address to connected peer in {:?}", start.elapsed());
        let inbound = accepted.await.unwrap();
        assert_eq!(connection.remote_id(), server.id());
        assert!(connection.paths().iter().all(|path| !path.is_relay()));
        assert_eq!(previous.unwrap(), record);
        connection.close(0u32.into(), b"done");
        drop(inbound);
        client.close().await;
        server.close().await;
    }

    #[tokio::test]
    async fn https_client_bounds_responses_refuses_redirects_and_round_trips_discovery()
     {
        use axum::{
            Json, Router,
            response::{IntoResponse, Redirect},
            routing::{get, post},
        };
        use std::sync::{
            Arc,
            atomic::{AtomicU8, Ordering},
        };
        let key = SecretKey::generate();
        let now = unix_now().unwrap();
        let record = signed(&key, Uuid::new_v4(), 1, now);
        let mode = Arc::new(AtomicU8::new(0));
        let observed = mode.clone();
        let reply = record.clone();
        let app = Router::new().route("/base/v1/servers/{key}", get(move || {
            let record = reply.clone(); let mode = observed.load(Ordering::SeqCst);
            async move { match mode {
                1 => Redirect::temporary("https://unrelated.invalid/credential-trap").into_response(),
                2 => " ".repeat(MAX_RECORD_BYTES + 1).into_response(),
                3 => { tokio::time::sleep(Duration::from_secs(4)).await; Json(record).into_response() },
                _ => Json(record).into_response(),
            } }
        })).route("/base/v1/join/01ABCDEFYZ", get({ let record = record.clone(); move || { let record = record.clone(); async move { Json(record) } } }))
            .route("/base/v1/records", post(move |Json(received): Json<SignedAddressRecord>| async move {
                received.verify_at(unix_now().unwrap()).unwrap();
                Json(PublicationReceipt { code: "01ABCDEFYZ".into(), expires_at: unix_now().unwrap() + CODE_LIFETIME })
            }));
        let cert =
            rcgen::generate_simple_self_signed(vec!["directory.test".into()])
                .unwrap();
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem(
            cert.cert.pem().into_bytes(),
            cert.signing_key.serialize_pem().into_bytes(),
        )
        .await
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum_server::from_tcp_rustls(listener, tls)
                .unwrap()
                .serve(app.into_make_service())
                .await
                .unwrap()
        });
        let base = directory_base(&format!(
            "https://directory.test:{}/base",
            address.port()
        ))
        .unwrap();
        let client = DirectoryClient {
            base,
            http: http_builder()
                .add_root_certificate(
                    reqwest::Certificate::from_der(cert.cert.der()).unwrap(),
                )
                .resolve("directory.test", address)
                .build()
                .unwrap(),
        };
        assert_eq!(
            client.lookup(&key.public().to_string()).await.unwrap(),
            record
        );
        assert_eq!(
            client.join("01ABCDEFYZ").await.unwrap().server_id,
            record.record.server_id
        );
        client.publish(&record).await.unwrap();
        mode.store(1, Ordering::SeqCst);
        assert!(client.lookup(&key.public().to_string()).await.is_err());
        mode.store(2, Ordering::SeqCst);
        assert!(client.lookup(&key.public().to_string()).await.is_err());
        mode.store(3, Ordering::SeqCst);
        assert!(client.lookup(&key.public().to_string()).await.is_err());
        server.abort();
        let _ = server.await;
    }
}
