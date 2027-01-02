//! Setting up a TV from a phone on the same local network.
//!
//! A TV without a server shows an invite as a QR code: a fresh endpoint key, a
//! one-time secret and the TV's local addresses. The phone scans it, dials the
//! TV directly (no relay, no address lookup, so both must share a network),
//! proves with the secret that it saw the screen, and sends its server's
//! connection link. The TV connects to that server as if the link were typed,
//! then reports progress on the same stream, including its sign-in link so the
//! phone can approve the TV without a second scan.
//!
//! The phone authenticates the TV by the key in the QR code; the TV
//! authenticates the phone by the secret. A connection link grants no account
//! access, and the phone approves sign-in only for its own server.
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, SecretKey, TransportAddr, Watcher,
    endpoint::{BindOpts, Connection, Incoming, RecvStream, SendStream},
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

/// The setup handshake, separate from Ferrex HTTP so neither end confuses them.
pub const ALPN: &[u8] = b"ferrex/tv-setup/1";
/// QR codes carry `ferrex://tv-setup/v1/<base64url JSON>`.
pub const INVITE_PREFIX: &str = "ferrex://tv-setup/v1/";
/// A shown invite stops working after this long and the TV shows a new one.
pub const INVITE_LIFETIME: Duration = Duration::from_secs(600);
/// The sign-in link the phone continues with (see the Android TvAuthorizationLink).
const AUTHORIZE_PREFIX: &str = "ferrex://tv-authorize?";

const MAX_ADDRESSES: usize = 4;
const MAX_INVITE_LINK: usize = 1024;
const MAX_REQUEST: usize = 40 * 1024;
const MAX_UPDATE: usize = 4 * 1024;
const MAX_AUTHORIZE: usize = 256;
const MAX_MESSAGE: usize = 300;
const SECRET_BYTES: usize = 16;
const ADDRESS_WAIT: Duration = Duration::from_secs(3);
const REQUEST_WAIT: Duration = Duration::from_secs(10);
const DIAL_WAIT: Duration = Duration::from_secs(10);
const CLOSE_WAIT: Duration = Duration::from_secs(5);
const CONCURRENT_ATTEMPTS: usize = 4;

const REFUSED: &str =
    "This TV is showing a different code now. Scan the code on the TV again.";
const UNUSABLE_LINK: &str = "The TV can't use this server address. Connect the TV by typing its address.";

/// Why setup could not start or continue; each message is shown as is.
#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    /// The scanned text is not a valid invite.
    #[error("This is not a Ferrex TV setup code")]
    InvalidInvite,
    /// The phone's server address is not one a TV chooser accepts.
    #[error("This server address can't be sent to a TV")]
    InvalidLink,
    /// The TV has no address a phone on its network could dial.
    #[error("This TV has no local network address. Connect it to your network")]
    NoLocalNetwork,
    /// The invite's lifetime ended or the TV stopped listening.
    #[error("This setup code expired")]
    Expired,
    /// The phone could not reach the TV directly.
    #[error(
        "Couldn't reach the TV. Put this phone on the same Wi-Fi network as the TV"
    )]
    Unreachable,
    /// The other end closed before setup finished.
    #[error("The setup was interrupted")]
    Interrupted,
}

/// What the TV shows. Contains no server or account information.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupInvite {
    /// Always 1.
    pub version: u8,
    /// The TV's fresh endpoint key, hex encoded.
    pub endpoint_key: String,
    /// One-time secret, hex encoded; proves the phone saw the screen.
    pub secret: String,
    /// The TV's local addresses, IPv4 first.
    pub addresses: Vec<SocketAddr>,
}

impl SetupInvite {
    /// The QR payload: `ferrex://tv-setup/v1/<base64url JSON>`.
    pub fn to_link(&self) -> anyhow::Result<String> {
        self.validate()?;
        Ok(format!(
            "{INVITE_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(self)?)
        ))
    }

    /// Parses and validates a scanned QR payload.
    pub fn from_link(input: &str) -> anyhow::Result<Self> {
        let input = input.trim();
        ensure!(input.len() <= MAX_INVITE_LINK, "setup code too long");
        let encoded = input
            .strip_prefix(INVITE_PREFIX)
            .context("not a Ferrex TV setup code")?;
        let invite: Self =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded)?)?;
        invite.validate()?;
        Ok(invite)
    }

    fn validate(&self) -> anyhow::Result<()> {
        ensure!(self.version == 1, "unsupported setup code version");
        EndpointId::from_str(&self.endpoint_key).context("invalid TV key")?;
        ensure!(
            self.secret.len() == SECRET_BYTES * 2
                && self
                    .secret
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid setup secret"
        );
        ensure!(
            (1..=MAX_ADDRESSES).contains(&self.addresses.len()),
            "a setup code names one to {MAX_ADDRESSES} addresses"
        );
        ensure!(
            self.addresses.iter().all(|a| a.port() != 0
                && !a.ip().is_unspecified()
                && !a.ip().is_multicast()
                && !is_broadcast(a.ip())),
            "invalid TV address"
        );
        Ok(())
    }
}

/// Whether `ip` is the IPv4 broadcast address, plain or IPv4-mapped in IPv6.
/// A phone cannot dial broadcast to reach the one TV that showed the invite.
fn is_broadcast(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_broadcast(),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().is_some_and(|v4| v4.is_broadcast()),
    }
}

/// Whether `input` looks like a TV setup invite, before full validation.
pub fn is_invite_link(input: &str) -> bool {
    input.trim().starts_with(INVITE_PREFIX)
}

/// Progress the TV reports to the phone, one JSON line each.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SetupUpdate {
    /// The TV accepted the link and is connecting to the server.
    Connecting,
    /// The TV reached the server and waits for the phone to approve sign-in.
    SignIn {
        /// The TV's `ferrex://tv-authorize` link for the phone's review.
        authorize: String,
    },
    /// The TV already had a session for this server.
    SignedIn,
    /// The TV could not use the link; the message is shown on the phone.
    Failed {
        /// Shown on the phone.
        message: String,
    },
}

impl SetupUpdate {
    fn is_final(&self) -> bool {
        !matches!(self, Self::Connecting)
    }

    fn validate(self) -> anyhow::Result<Self> {
        match self {
            Self::SignIn { authorize } => {
                ensure!(
                    authorize.len() <= MAX_AUTHORIZE
                        && authorize.starts_with(AUTHORIZE_PREFIX)
                        && !authorize.chars().any(char::is_control),
                    "invalid sign-in link"
                );
                Ok(Self::SignIn { authorize })
            }
            Self::Failed { message } => Ok(Self::Failed {
                message: message
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_MESSAGE)
                    .collect(),
            }),
            other => Ok(other),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    secret: String,
    link: String,
}

/// Only links a TV chooser accepts; never a private playback route.
fn validate_link(link: &str) -> Result<(), SetupError> {
    let usable = !link.is_empty()
        && crate::discovery::validate_chooser_input(link).is_ok()
        && !link.chars().any(char::is_control)
        && ["ferrex://connect/", "https://", "http://"]
            .iter()
            .any(|prefix| link.starts_with(prefix));
    if usable {
        Ok(())
    } else {
        Err(SetupError::InvalidLink)
    }
}

fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Local addresses a phone on the same network could dial, IPv4 first.
fn local_candidates<'a>(
    addresses: impl Iterator<Item = &'a SocketAddr>,
    loopback: bool,
) -> Vec<SocketAddr> {
    let mut found: Vec<SocketAddr> = addresses
        .copied()
        .filter(|a| {
            let ip = a.ip();
            a.port() != 0
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && (loopback || !ip.is_loopback())
                && match ip {
                    IpAddr::V4(v4) => !v4.is_link_local() && !v4.is_broadcast(),
                    // Link-local IPv6 needs a scope the phone cannot know.
                    IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) != 0xfe80,
                }
        })
        .collect();
    found.sort_by_key(|a| (a.is_ipv6(), *a));
    found.dedup();
    found.truncate(MAX_ADDRESSES);
    found
}

/// Closes the TV endpoint once the listener and every request using it are gone.
#[derive(Debug)]
struct EndpointOwner {
    endpoint: Endpoint,
    runtime: tokio::runtime::Handle,
}

impl Drop for EndpointOwner {
    fn drop(&mut self) {
        let endpoint = self.endpoint.clone();
        self.runtime.spawn(async move { endpoint.close().await });
    }
}

/// The TV half: shows one invite and hands each authenticated request over.
#[derive(Debug)]
pub struct SetupListener {
    _owner: Arc<EndpointOwner>,
    invite: SetupInvite,
    requests: Mutex<mpsc::Receiver<SetupRequest>>,
    cancel: CancellationToken,
}

impl SetupListener {
    /// Listens on every local interface. Fails when the TV has no address a
    /// phone on its network could reach.
    pub async fn start() -> Result<Self, SetupError> {
        Self::bind(false).await
    }

    async fn bind(loopback: bool) -> Result<Self, SetupError> {
        let endpoint = async {
            let builder =
                crate::direct_builder(SecretKey::generate(), false, None)?
                    .alpns(vec![ALPN.to_vec()]);
            let builder = if loopback {
                builder.bind_addr("127.0.0.1:0")?
            } else {
                builder.bind_addr("0.0.0.0:0")?.bind_addr_with_opts(
                    "[::]:0",
                    BindOpts::default().set_is_required(false),
                )?
            };
            anyhow::Ok(builder.bind().await?)
        }
        .await
        .map_err(|_| SetupError::NoLocalNetwork)?;
        let owner = Arc::new(EndpointOwner {
            endpoint: endpoint.clone(),
            runtime: tokio::runtime::Handle::current(),
        });
        // Interface addresses arrive shortly after binding.
        let mut watcher = endpoint.watch_addr();
        let addresses = tokio::time::timeout(ADDRESS_WAIT, async {
            loop {
                let found =
                    local_candidates(watcher.get().ip_addrs(), loopback);
                if !found.is_empty() || watcher.updated().await.is_err() {
                    return found;
                }
            }
        })
        .await
        .unwrap_or_default();
        if addresses.is_empty() {
            return Err(SetupError::NoLocalNetwork);
        }
        let secret: [u8; SECRET_BYTES] = rand::random();
        let invite = SetupInvite {
            version: 1,
            endpoint_key: endpoint.id().to_string(),
            secret: secret.iter().map(|b| format!("{b:02x}")).collect(),
            addresses,
        };
        invite.validate().map_err(|_| SetupError::NoLocalNetwork)?;
        let cancel = CancellationToken::new();
        let (sender, requests) = mpsc::channel(1);
        tokio::spawn(accept(
            owner.clone(),
            invite.secret.clone(),
            sender,
            cancel.clone(),
        ));
        Ok(Self {
            _owner: owner,
            invite,
            requests: Mutex::new(requests),
            cancel,
        })
    }

    /// What the TV shows as a QR code.
    pub fn invite(&self) -> &SetupInvite {
        &self.invite
    }

    /// The next phone that presented this invite's secret. Fails with
    /// [`SetupError::Expired`] once the invite's lifetime ends or after
    /// [`Self::stop`].
    pub async fn next_request(&self) -> Result<SetupRequest, SetupError> {
        self.requests
            .lock()
            .await
            .recv()
            .await
            .ok_or(SetupError::Expired)
    }

    /// Stops accepting phones. Requests already handed over keep working.
    pub fn stop(&self) {
        self.cancel.cancel();
    }
}

impl Drop for SetupListener {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn accept(
    owner: Arc<EndpointOwner>,
    secret: String,
    sender: mpsc::Sender<SetupRequest>,
    cancel: CancellationToken,
) {
    let attempts = Arc::new(Semaphore::new(CONCURRENT_ATTEMPTS));
    let expired = tokio::time::sleep(INVITE_LIFETIME);
    tokio::pin!(expired);
    loop {
        let incoming = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            _ = &mut expired => break,
            incoming = owner.endpoint.accept() => match incoming { Some(i) => i, None => break },
        };
        let Ok(permit) = attempts.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let (owner, secret, sender, cancel) = (
            owner.clone(),
            secret.clone(),
            sender.clone(),
            cancel.clone(),
        );
        tokio::spawn(async move {
            let _permit = permit;
            let received = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                received = tokio::time::timeout(REQUEST_WAIT, receive(incoming, &secret, owner)) => received,
            };
            if let Ok(Ok(Some(request))) = received {
                let _ = sender.send(request).await;
            }
        });
    }
}

/// Reads one request. A wrong secret or unusable link is answered and closed
/// here; only a request the TV can act on is returned.
async fn receive(
    incoming: Incoming,
    secret: &str,
    owner: Arc<EndpointOwner>,
) -> anyhow::Result<Option<SetupRequest>> {
    let connection = incoming.accept()?.await?;
    let (send, mut recv) = connection.accept_bi().await?;
    let Request {
        version,
        secret: presented,
        link,
    } = serde_json::from_slice(&recv.read_to_end(MAX_REQUEST).await?)?;
    let request = SetupRequest {
        link,
        connection,
        send: Mutex::new(Some(send)),
        _owner: owner,
    };
    if version != 1 || !same_secret(&presented, secret) {
        request
            .report(SetupUpdate::Failed {
                message: REFUSED.into(),
            })
            .await?;
        return Ok(None);
    }
    if validate_link(&request.link).is_err() {
        request
            .report(SetupUpdate::Failed {
                message: UNUSABLE_LINK.into(),
            })
            .await?;
        return Ok(None);
    }
    Ok(Some(request))
}

/// A phone's request on the TV. Report progress with [`Self::report`]; a final
/// update ends it. Dropping it without one tells the phone it was interrupted.
#[derive(Debug)]
pub struct SetupRequest {
    link: String,
    connection: Connection,
    send: Mutex<Option<SendStream>>,
    _owner: Arc<EndpointOwner>,
}

impl SetupRequest {
    /// The server link the phone sent, already checked like chooser input.
    pub fn link(&self) -> &str {
        &self.link
    }

    /// Sends one update to the phone; any update but `Connecting` ends the request.
    pub async fn report(&self, update: SetupUpdate) -> anyhow::Result<()> {
        let update = update.validate()?;
        let mut send = self.send.lock().await;
        let stream = send.as_mut().context("setup already finished")?;
        let mut line = serde_json::to_vec(&update)?;
        line.push(b'\n');
        stream.write_all(&line).await?;
        if update.is_final() {
            stream.finish()?;
            send.take();
            // The phone closes once it has read the last update.
            let _ = tokio::time::timeout(CLOSE_WAIT, self.connection.closed())
                .await;
            self.connection.close(0u32.into(), b"done");
        }
        Ok(())
    }
}

/// The phone half: one request to one TV, then its progress updates.
#[derive(Debug)]
pub struct SetupSession {
    endpoint: Endpoint,
    connection: Connection,
    updates: Mutex<Lines>,
    runtime: tokio::runtime::Handle,
}

impl SetupSession {
    /// Dials the TV named by `invite` and sends `link`.
    pub async fn send(invite: &str, link: &str) -> Result<Self, SetupError> {
        let invite = SetupInvite::from_link(invite)
            .map_err(|_| SetupError::InvalidInvite)?;
        validate_link(link)?;
        let endpoint = crate::client_endpoint(None)
            .await
            .map_err(|_| SetupError::Unreachable)?;
        let tv = EndpointAddr::from_parts(
            EndpointId::from_str(&invite.endpoint_key)
                .map_err(|_| SetupError::InvalidInvite)?,
            invite.addresses.iter().copied().map(TransportAddr::Ip),
        );
        let connection =
            match tokio::time::timeout(DIAL_WAIT, endpoint.connect(tv, ALPN))
                .await
            {
                Ok(Ok(connection)) => connection,
                _ => {
                    endpoint.close().await;
                    return Err(SetupError::Unreachable);
                }
            };
        let sent = async {
            let (mut send, recv) = connection.open_bi().await?;
            send.write_all(&serde_json::to_vec(&Request {
                version: 1,
                secret: invite.secret.clone(),
                link: link.to_owned(),
            })?)
            .await?;
            send.finish()?;
            anyhow::Ok(recv)
        }
        .await;
        let Ok(recv) = sent else {
            connection.close(1u32.into(), b"send failed");
            endpoint.close().await;
            return Err(SetupError::Interrupted);
        };
        Ok(Self {
            endpoint,
            connection,
            updates: Mutex::new(Lines {
                recv,
                buffer: Vec::new(),
            }),
            runtime: tokio::runtime::Handle::current(),
        })
    }

    /// The TV's next update, or `None` after its final one.
    pub async fn next_update(&self) -> Result<Option<SetupUpdate>, SetupError> {
        let line = self
            .updates
            .lock()
            .await
            .next()
            .await
            .map_err(|_| SetupError::Interrupted)?;
        let Some(line) = line else {
            self.finish();
            return Ok(None);
        };
        let update = serde_json::from_slice::<SetupUpdate>(&line)
            .ok()
            .and_then(|u| u.validate().ok())
            .ok_or(SetupError::Interrupted)?;
        Ok(Some(update))
    }

    /// Ends the session. Safe to call more than once, from any thread.
    pub fn finish(&self) {
        self.connection.close(0u32.into(), b"done");
        let endpoint = self.endpoint.clone();
        self.runtime.spawn(async move { endpoint.close().await });
    }
}

#[derive(Debug)]
struct Lines {
    recv: RecvStream,
    buffer: Vec<u8>,
}

impl Lines {
    async fn next(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        loop {
            if let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                let line = self.buffer.drain(..=end).take(end).collect();
                return Ok(Some(line));
            }
            ensure!(self.buffer.len() <= MAX_UPDATE, "setup update too large");
            let mut chunk = [0u8; 1024];
            match self.recv.read(&mut chunk).await? {
                Some(read) => self.buffer.extend_from_slice(&chunk[..read]),
                None => {
                    ensure!(self.buffer.is_empty(), "truncated setup update");
                    return Ok(None);
                }
            }
        }
    }
}

/// Runs a setup future on the shared connection runtime, for foreign
/// executors that do not supply Tokio. `None` when that runtime is unavailable.
pub async fn on_runtime<T: Send + 'static>(
    future: impl Future<Output = T> + Send + 'static,
) -> Option<T> {
    crate::native::runtime().ok()?.spawn(future).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "ferrex://connect/v1/eyJ2ZXJzaW9uIjoxfQ";
    const AUTHORIZE: &str = "ferrex://tv-authorize?version=1&server_id=11111111-2222-4333-8444-555555555555&code=ABCD2345";

    #[test]
    fn invites_round_trip_and_reject_what_a_tv_never_shows() {
        let invite = SetupInvite {
            version: 1,
            endpoint_key: SecretKey::generate().public().to_string(),
            secret: "0123456789abcdef0123456789abcdef".into(),
            addresses: vec!["192.168.1.20:41234".parse().unwrap()],
        };
        let link = invite.to_link().unwrap();
        assert!(is_invite_link(&link));
        assert_eq!(SetupInvite::from_link(&link).unwrap(), invite);
        assert!(link.len() < 300, "QR payload grew to {}", link.len());

        let encode = |json: serde_json::Value| {
            format!(
                "{INVITE_PREFIX}{}",
                URL_SAFE_NO_PAD.encode(json.to_string())
            )
        };
        let base = serde_json::to_value(&invite).unwrap();
        let with = |key: &str, value: serde_json::Value| {
            let mut changed = base.clone();
            changed[key] = value;
            encode(changed)
        };
        for rejected in [
            with("version", 2.into()),
            with("secret", "short".into()),
            with("secret", "0123456789ABCDEF0123456789ABCDEF".into()),
            with("addresses", serde_json::json!([])),
            with("addresses", serde_json::json!(["0.0.0.0:1"])),
            with("addresses", serde_json::json!(vec!["10.0.0.1:1"; 5])),
            with("server", "https://example.test".into()),
            link.replace("tv-setup/v1", "tv-setup/v2"),
        ] {
            assert!(SetupInvite::from_link(&rejected).is_err(), "{rejected}");
        }
    }

    #[test]
    fn invites_name_only_addresses_a_phone_on_the_network_could_dial() {
        let addresses: Vec<SocketAddr> = [
            "[2001:db8::5]:9",
            "[fe80::1]:9",
            "127.0.0.1:9",
            "169.254.3.4:9",
            "192.168.1.20:9",
            "10.0.0.7:9",
            "[fd00::7]:9",
            "192.168.1.20:9",
        ]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
        let found = local_candidates(addresses.iter(), false);
        let expected: Vec<SocketAddr> = [
            "10.0.0.7:9",
            "192.168.1.20:9",
            "[2001:db8::5]:9",
            "[fd00::7]:9",
        ]
        .iter()
        .map(|a| a.parse().unwrap())
        .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn only_links_a_tv_chooser_accepts_are_sent() {
        assert!(validate_link(LINK).is_ok());
        assert!(validate_link("https://media.example.test").is_ok());
        for rejected in [
            "",
            "ftp://media.example.test",
            "http://127.0.0.1:4100/__ferrex_connect/abc/",
            "https://media.example.test\nX: y",
        ] {
            assert!(validate_link(rejected).is_err(), "{rejected:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_hands_its_server_to_the_tv_and_continues_with_sign_in() {
        let tv = SetupListener::bind(true).await.unwrap();
        let invite = tv.invite().to_link().unwrap();
        let phone = tokio::spawn(async move {
            let session = SetupSession::send(&invite, LINK).await.unwrap();
            let mut updates = Vec::new();
            while let Some(update) = session.next_update().await.unwrap() {
                updates.push(update);
            }
            updates
        });
        let request =
            tokio::time::timeout(Duration::from_secs(10), tv.next_request())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(request.link(), LINK);
        request.report(SetupUpdate::Connecting).await.unwrap();
        request
            .report(SetupUpdate::SignIn {
                authorize: AUTHORIZE.into(),
            })
            .await
            .unwrap();
        assert!(request.report(SetupUpdate::SignedIn).await.is_err());
        assert_eq!(
            phone.await.unwrap(),
            vec![
                SetupUpdate::Connecting,
                SetupUpdate::SignIn {
                    authorize: AUTHORIZE.into()
                }
            ]
        );
        tv.stop();
        assert!(matches!(tv.next_request().await, Err(SetupError::Expired)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_without_the_shown_secret_never_reaches_the_tv() {
        let tv = SetupListener::bind(true).await.unwrap();
        let mut stale = tv.invite().clone();
        stale.secret = "f".repeat(SECRET_BYTES * 2);
        let session = SetupSession::send(&stale.to_link().unwrap(), LINK)
            .await
            .unwrap();
        assert_eq!(
            session.next_update().await.unwrap(),
            Some(SetupUpdate::Failed {
                message: REFUSED.into()
            })
        );
        assert_eq!(session.next_update().await.unwrap(), None);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), tv.next_request())
                .await
                .is_err(),
            "a refused phone must not reach the TV"
        );
    }
}
