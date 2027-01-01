//! Reaching programs whose address somebody typed in.
//!
//! Such an address can lead anywhere, also to things that were never meant to
//! be read through this server. So it follows no redirects, limits how long
//! it waits and how much it reads, and tells in its own words what is wrong
//! instead of repeating what an unexpected answer says.

use axum::http::{
    HeaderMap, StatusCode,
    header::{LOCATION, RETRY_AFTER},
};
use reqwest::{Client, RequestBuilder, redirect::Policy};
use rustls::{
    CertificateError, ClientConfig, Error as TlsError, InvalidMessage,
    RootCertStore,
};
use serde::de::DeserializeOwned;
use std::{
    error::Error,
    fmt, io,
    sync::{Arc, LazyLock},
    time::Duration,
};
use url::Url;

/// How long it may take to be let in.
pub const CONNECT: Duration = Duration::from_secs(8);
/// How long everything together may take.
pub const PATIENCE: Duration = Duration::from_secs(20);
/// No answer that says how something went is longer.
pub const SHORT: usize = 256 << 10;

/// Why something did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What is wrong and what to do, for the person who set it up. It names
    /// no secret, no address and no person, so that it may be written down.
    pub why: String,
    /// What the other side says about it, for whoever is trying it out.
    pub more: Option<String>,
    /// Whether it may work later without anybody doing something.
    pub passes: bool,
    /// How long the other side wants to be left alone.
    pub pause: Option<Duration>,
}

impl Failure {
    /// Something that somebody has to correct.
    pub fn lasting(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            more: None,
            passes: false,
            pause: None,
        }
    }

    /// Something that may be over in a while.
    pub fn passing(why: impl Into<String>) -> Self {
        Self {
            passes: true,
            ..Self::lasting(why)
        }
    }

    /// Something that should answer, but only fails. Its name begins the
    /// sentence.
    pub fn of(name: &str, status: StatusCode) -> Self {
        let status = status.as_u16();
        // That is mostly what a proxy in front of it says.
        let is_off = matches!(status, 502..=504);
        Self::passing(if is_off {
            format!(
                "{name} is not running, or is still starting (error \
                 {status}). Check that, and try it again in a while"
            )
        } else {
            format!(
                "{name} has a problem of its own (error {status}). Try it \
                 again in a while. If that does not help, restart it or look \
                 into its log"
            )
        })
    }

    /// Adds what the other side says.
    pub fn with(self, more: &str) -> Self {
        let more = one_line(more);
        Self { more, ..self }
    }

    /// Everything about it, for whoever is trying it out.
    pub fn told(&self) -> String {
        match &self.more {
            Some(more) => format!("{}. It says: {more}", self.why),
            None => self.why.clone(),
        }
    }

    /// From an error on the way there.
    pub fn on_the_way(error: &(dyn Error + 'static)) -> Self {
        let mut next = Some(error);
        while let Some(one) = next {
            if let Some(why) = one.downcast_ref::<TlsError>() {
                return Self::of_tls(why);
            }
            if let Some(why) = one.downcast_ref::<io::Error>() {
                if let Some(known) = Self::of_network(why) {
                    return known;
                }
                // What it carries is not what it calls its source, and some
                // libraries put one of these into another.
                next = why.get_ref().map(|inner| inner as &dyn Error);
                continue;
            }
            if let Some(why) = one.downcast_ref::<hyper::Error>()
                && why.is_parse()
            {
                return Self::lasting(
                    "What answers there does not speak HTTP. Check the port",
                );
            }
            next = one.source();
        }
        Self::passing(
            "The connection broke off. Try it again. If that does not help, \
             check the address and the port",
        )
    }

    fn of_network(error: &io::Error) -> Option<Self> {
        use io::ErrorKind::{
            ConnectionRefused, HostUnreachable, NetworkUnreachable,
            NotConnected, TimedOut,
        };
        Some(match error.kind() {
            ConnectionRefused => Self::passing(
                "Nothing answers at this port. Check the port, and that the \
                 program is running",
            ),
            HostUnreachable | NetworkUnreachable | NotConnected => {
                Self::passing(
                    "This server has no way to that machine. Check the \
                     address, and that the machine is on",
                )
            }
            TimedOut => Self::silent(),
            _ => return None,
        })
    }

    fn of_tls(error: &TlsError) -> Self {
        use CertificateError::{
            Expired, ExpiredContext, NotValidForName, NotValidForNameContext,
            UnknownIssuer,
        };
        Self::lasting(match error {
            TlsError::InvalidCertificate(why) => match why {
                Expired | ExpiredContext { .. } => {
                    "Its certificate has expired. Renew it, or use http:// \
                     inside your home"
                }
                NotValidForName | NotValidForNameContext { .. } => {
                    "Its certificate is for another name. Use the name that \
                     is in it"
                }
                UnknownIssuer => {
                    "Its certificate is from an authority that this machine \
                     does not know. Add the authority to the machine, or use \
                     http:// inside your home"
                }
                _ => {
                    "Its certificate cannot be trusted. Get it another one, \
                     or use http:// inside your home"
                }
            },
            TlsError::InvalidMessage(InvalidMessage::InvalidContentType) => {
                "It speaks no TLS at this port. Use http:// or another port"
            }
            _ => {
                "It accepts no secure connection of the kind Ferrex offers. \
                 Update it, or use http:// inside your home"
            }
        })
    }

    pub fn silent() -> Self {
        Self::passing(
            "It does not answer. Check the address, and that no firewall is \
             in between",
        )
    }

    /// Names that a browser knows are often unknown in a container.
    pub fn unknown_name() -> Self {
        Self::passing(
            "This server finds no machine with this name. Check it, or enter \
             the IP address of the machine, such as 192.168.1.5",
        )
    }
}

/// An answer as it came. What to make of it is up to who asked.
pub struct Answer {
    pub status: StatusCode,
    /// Where it sends us instead.
    pub elsewhere: Option<Url>,
    pub pause: Option<Duration>,
    pub body: Vec<u8>,
}

impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Answer")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Answer {
    /// The answer as what it should be. Something else says something else.
    pub fn read<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }

    /// Why an answer that nobody expects is of no use.
    pub fn unexpected(&self) -> Failure {
        let status = self.status;
        let failure = unexpected(status);
        let origin = self.elsewhere.as_ref().map(|url| {
            let origin = url.origin().ascii_serialization();
            format!("go to {origin}{}", url.path())
        });
        let failure = Failure {
            pause: self.pause,
            ..failure
        };
        match origin.filter(|_| status.is_redirection()) {
            Some(origin) => failure.with(&origin),
            None => failure,
        }
    }
}

/// Why an answer that nobody expects is of no use, and what to do.
fn unexpected(status: StatusCode) -> Failure {
    match status.as_u16() {
        300..=399 => Failure::lasting(
            "It sends us on to another address. Enter that one instead",
        ),
        status @ (401 | 403) => Failure::lasting(format!(
            "It does not let Ferrex in (error {status}). Check the password \
             or the key"
        )),
        404 => Failure::lasting(
            "There is nothing at this address (error 404). Check all of it",
        ),
        status @ (408 | 425 | 429) => Failure::passing(format!(
            "It wants to be left alone for a while (error {status}). Try it \
             again later"
        )),
        500..=599 => Failure::of("What should answer there", status),
        status => Failure::lasting(format!(
            "It refuses what Ferrex sends (error {status}). Check that the \
             address is the right one for this"
        )),
    }
}

/// What the other side says about something, as one short line. Nothing, if
/// it says nothing.
pub fn one_line(text: &str) -> Option<String> {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let words: String = words.chars().take(300).collect();
    let words = words.trim_end_matches('.');
    (!words.is_empty()).then(|| words.to_owned())
}

/// Sends a request and reads only how the answer begins.
pub async fn peek(
    request: RequestBuilder,
) -> Result<(StatusCode, Option<u8>), Failure> {
    let failed = |error: reqwest::Error| explain(&error);
    let mut answer = request.send().await.map_err(failed)?;
    while let Some(piece) = answer.chunk().await.map_err(failed)? {
        let mut bytes = piece.iter().copied();
        if let Some(first) = bytes.find(|byte| !byte.is_ascii_whitespace()) {
            return Ok((answer.status(), Some(first)));
        }
    }
    Ok((answer.status(), None))
}

/// Sends a request and reads at most so many bytes of the answer.
pub async fn send(
    request: RequestBuilder,
    most: usize,
) -> Result<Answer, Failure> {
    let failed = |error: reqwest::Error| explain(&error);
    let mut answer = request.send().await.map_err(failed)?;
    let base = answer.url().clone();
    let elsewhere = answer.headers().get(LOCATION);
    let elsewhere = elsewhere.and_then(|to| base.join(to.to_str().ok()?).ok());
    let (status, pause) = (answer.status(), pause(answer.headers()));
    let mut body = Vec::new();
    while let Some(piece) = answer.chunk().await.map_err(failed)? {
        if body.len() + piece.len() > most {
            return Err(Failure::lasting(
                "Its answer is far longer than it should be. Check that the \
                 address is the right one",
            ));
        }
        body.extend_from_slice(&piece);
    }
    Ok(Answer {
        status,
        elsewhere,
        pause,
        body,
    })
}

fn explain(error: &reqwest::Error) -> Failure {
    if error.is_timeout() {
        return Failure::silent();
    }
    // The connector only says so in words of its own.
    let mut next = error.source();
    while let Some(one) = next {
        if one.to_string().starts_with("dns error") {
            return Failure::unknown_name();
        }
        next = one.source();
    }
    if error.is_builder() {
        return Failure::lasting(
            "This is no address that Ferrex can use. It needs one such as \
             http://nas:8080",
        );
    }
    Failure::on_the_way(error)
}

fn pause(headers: &HeaderMap) -> Option<Duration> {
    let seconds = headers.get(RETRY_AFTER)?.to_str().ok()?;
    let seconds: f64 = seconds.trim().parse().ok()?;
    // Nobody gets to silence the server for longer than that. "nan" is a
    // number as well, and no time at all.
    Duration::try_from_secs_f64(seconds.clamp(0.0, 3_600.0)).ok()
}

/// Every request to other programs goes through this one.
pub fn client() -> &'static Client {
    static CLIENT: LazyLock<Client> = LazyLock::new(|| {
        Client::builder()
            .use_preconfigured_tls(ClientConfig::clone(&tls()))
            .redirect(Policy::none())
            .connect_timeout(CONNECT)
            .timeout(PATIENCE)
            // Messages are rare. What was open for an hour is often dead.
            .pool_max_idle_per_host(0)
            .user_agent(concat!("Ferrex/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("nothing about this client depends on the machine")
    });
    &CLIENT
}

/// Trusts the usual authorities and those that the machine knows. Many homes
/// have one of their own.
pub fn tls() -> Arc<ClientConfig> {
    static TLS: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
        let known = webpki_roots::TLS_SERVER_ROOTS.iter().cloned();
        let mut roots = RootCertStore {
            roots: known.collect(),
        };
        let machine = rustls_native_certs::load_native_certs();
        roots.add_parsable_certificates(machine.certs);
        let config = ClientConfig::builder().with_root_certificates(roots);
        Arc::new(config.with_no_client_auth())
    });
    Arc::clone(&TLS)
}

/// An address on the web, as somebody typed it. Without `http://` in front it
/// gets one.
pub fn web_address(text: &str) -> Result<Url, String> {
    let text = text.trim();
    let whole = if text.contains("://") {
        text.to_owned()
    } else {
        format!("http://{text}")
    };
    let wrong = || "It needs an address such as http://nas:8080".to_owned();
    let url = Url::parse(&whole).map_err(|_| wrong())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(wrong());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Enter the name and the password in their own fields, \
                    not in the address"
            .into());
    }
    Ok(url)
}

/// Whether two addresses belong to the same program, so that a password for
/// one may be sent to the other.
pub fn same_place(one: &Url, other: &Url) -> bool {
    one.origin() == other.origin()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    /// Answers every connection with these bytes. Returns its port.
    async fn answering(bytes: &'static [u8]) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 4_096]).await;
                let _ = stream.write_all(bytes).await;
            }
        });
        port
    }

    async fn ask(address: &str) -> Result<Answer, Failure> {
        send(client().get(address), 1_000).await
    }

    #[tokio::test]
    async fn every_way_to_fail_is_told_apart() {
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let why = async |address: String| ask(&address).await.unwrap_err().why;
        let refused = why(format!("http://127.0.0.1:{port}/")).await;
        assert!(refused.contains("Check the port"), "{refused}");
        // Too long for a name, so that nobody is asked for it.
        let name = "a".repeat(64);
        let nobody = why(format!("http://{name}.invalid/")).await;
        assert!(nobody.contains("no machine with this name"), "{nobody}");
        let port = answering(b"SSH-2.0-OpenSSH_9.6\r\n").await;
        let other = why(format!("http://127.0.0.1:{port}/")).await;
        assert!(other.contains("does not speak HTTP"), "{other}");
        assert!(!other.contains("SSH"), "nobody may look around with this");
        let port = answering(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        let plain = why(format!("https://127.0.0.1:{port}/")).await;
        assert!(plain.contains("speaks no TLS"), "{plain}");
        let port =
            answering(b"HTTP/1.1 200 OK\r\ncontent-length: 5000\r\n\r\n");
        let long = why(format!("http://127.0.0.1:{}/", port.await)).await;
        assert!(long.starts_with("The connection broke off. Try"), "{long}");
    }

    #[tokio::test]
    async fn a_redirect_is_told_and_not_followed() {
        let port = answering(
            b"HTTP/1.1 307 Temporary Redirect\r\n\
              location: https://192.0.2.1/secret?key=1\r\n\
              content-length: 6\r\n\r\nsecret",
        );
        let address = format!("http://127.0.0.1:{}/a", port.await);
        let answer = ask(&address).await.unwrap();
        let failure = answer.unexpected();
        assert!(!failure.passes);
        let told = failure.told();
        assert!(told.ends_with("go to https://192.0.2.1/secret"), "{told}");
        assert!(!failure.why.contains("192"), "this goes into the log");
    }

    #[test]
    fn whatever_fails_is_named_and_says_what_to_do() {
        let told = |status: u16| {
            let status = StatusCode::from_u16(status).unwrap();
            unexpected(status).why
        };
        let broken = told(500);
        let begins = "What should answer there has a problem of its own";
        assert!(broken.starts_with(begins), "{broken}");
        assert!(broken.ends_with("restart it or look into its log"));
        for off in [502, 503, 504] {
            let off = told(off);
            assert!(off.contains("is not running, or is still"), "{off}");
        }
        for status in [302, 401, 403, 404, 418, 429, 500, 503] {
            let told = told(status);
            assert!(told.contains(". "), "nothing to do about it: {told}");
        }
    }

    #[test]
    fn no_pause_is_endless_or_ends_the_server() {
        let asked = |text| {
            let text = HeaderValue::from_static(text);
            pause(&HeaderMap::from_iter([(RETRY_AFTER, text)]))
        };
        for (text, seconds) in [("120", 120), ("-5", 0), ("inf", 3_600)] {
            assert_eq!(asked(text), Some(Duration::from_secs(seconds)));
        }
        for text in ["nan", "", "Fri, 25 Dec 2026 12:00:00 GMT"] {
            assert_eq!(asked(text), None, "{text}");
        }
    }

    #[test]
    fn an_address_is_taken_as_people_type_it() {
        let read = |text: &str| web_address(text).map(|url| url.to_string());
        assert_eq!(read(" nas:8080 ").unwrap(), "http://nas:8080/");
        assert_eq!(read("https://a.b/c").unwrap(), "https://a.b/c");
        for wrong in ["", "file:///etc/passwd", "ftp://nas", "http://"] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
        assert!(read("http://anna:pw@nas").unwrap_err().contains("fields"));
        let url = |text| web_address(text).unwrap();
        assert!(same_place(&url("http://nas/a"), &url("http://nas:80/b")));
        assert!(!same_place(&url("http://nas"), &url("https://nas")));
    }
}
