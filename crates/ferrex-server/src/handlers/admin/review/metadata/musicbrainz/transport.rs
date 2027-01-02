use super::*;
use ferrex_core::database::repositories::catalog::music_lookup::Work;
use music_review::{Diagnostic, Stage, Status};
use reqwest::{StatusCode, Url};
use std::time::SystemTime;
use tokio::time::{Instant, sleep_until};

pub(super) const CONTACT: &str = "https://github.com/Lowband21/ferrex";
const BYTES: usize = 2 * 1024 * 1024;
pub(super) const RETRY: i32 = 60;
const TLS_WAIT: i32 = 15 * 60;

// The public release in the MusicBrainz API examples. Only this identifier
// and the built-in Ferrex contact may be used for a connectivity check.
const REFERENCE: Uuid =
    Uuid::from_u128(0x5921_1ea4_ffd2_4ad9_9a4e_941d_3148_024a);

pub(crate) fn music_client() -> reqwest::Result<Client> {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .referer(false)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .build()
}

#[derive(Debug, PartialEq)]
pub(super) enum Failure {
    Cancelled,
    Paused(Status, Option<u16>, i32),
    // Transport and provider failures are kept distinct from the stage
    // (search, full release, reference) that issued this request.
    Failed(Status, Option<u16>, Option<i32>),
}

impl Failure {
    pub(super) fn diagnostic(&self, stage: Stage) -> Option<Diagnostic> {
        let (status, http_status, delay, cooldown_cause) = match *self {
            Self::Cancelled => return None,
            Self::Failed(status, code, delay) => (status, code, delay, None),
            Self::Paused(cause, code, wait) => {
                (Status::Cooldown, code, Some(wait), Some(cause))
            }
        };
        Some(Diagnostic {
            stage,
            status,
            http_status,
            cooldown_cause,
            retry_at: delay.map(|seconds| {
                chrono::Utc::now()
                    + chrono::Duration::seconds(i64::from(seconds))
            }),
        })
    }
}

pub(super) type Reply<T> = std::result::Result<T, Failure>;

pub(super) fn release_url(id: Uuid) -> Url {
    Url::parse(&format!("https://musicbrainz.org/ws/2/release/{id}?inc=artist-credits+labels+recordings+release-groups&fmt=json"))
        .expect("fixed MusicBrainz endpoint and canonical UUID")
}

fn requested_delay(value: &str) -> Option<i32> {
    let seconds = value.trim().parse::<u64>().ok().or_else(|| {
        let when = httpdate::parse_http_date(value.trim()).ok()?;
        Some(
            when.duration_since(SystemTime::now())
                .ok()?
                .as_secs()
                .saturating_add(1),
        )
    })?;
    Some(seconds.min(i32::MAX as u64) as i32)
}

pub(super) fn retry_after(value: Option<&str>) -> i32 {
    value.and_then(requested_delay).unwrap_or(RETRY).max(RETRY)
}

fn classify(
    mut cause: &(dyn std::error::Error + 'static),
    fallback: Status,
) -> Status {
    // hyper wraps resolver errors in ConnectError and TLS errors in
    // io::Error. Never stringify the top-level reqwest error (contains URL).
    loop {
        if cause.is::<rustls::Error>() {
            return Status::Tls;
        }
        let text = cause.to_string().to_ascii_lowercase();
        if [
            "dns error",
            "dns lookup",
            "failed to lookup address",
            "name or service not known",
            "name resolution",
            "nodename nor servname",
        ]
        .iter()
        .any(|fragment| text.contains(fragment))
        {
            return Status::Dns;
        }
        if [
            "certificate",
            "tls handshake",
            "tls alert",
            "invalid peer",
            "unknownissuer",
        ]
        .iter()
        .any(|fragment| text.contains(fragment))
        {
            return Status::Tls;
        }
        let Some(next) = cause.source() else {
            return fallback;
        };
        cause = next;
    }
}

fn transport(error: reqwest::Error) -> Failure {
    use std::error::Error;
    let default = if error.is_connect() {
        Status::Connect
    } else {
        Status::Transport
    };
    let status = if error.is_timeout() {
        Status::Timeout
    } else {
        error
            .source()
            .map_or(default, |cause| classify(cause, default))
    };
    connection_failure(status)
}

// Both a rejected certificate and an interrupted handshake can reach
// this path. Leave the tags unchanged and retry through the same verified
// HTTPS client after the provider-wide pause. The album's own backoff
// can push that retry further out.
pub(super) fn connection_failure(status: Status) -> Failure {
    let after = if status == Status::Tls {
        TLS_WAIT
    } else {
        RETRY
    };
    Failure::Failed(status, None, Some(after))
}

fn http(status: StatusCode, after: Option<&str>) -> Failure {
    let retry = status.is_server_error()
        || matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT
        );
    Failure::Failed(
        Status::Http,
        Some(status.as_u16()),
        retry.then(|| retry_after(after)),
    )
}

// Only recognise bounded, documented categories. Never return text, help
// URLs, echoed queries or identifiers from an upstream error.
fn refusal(code: StatusCode, bytes: &[u8]) -> Status {
    let body = serde_json::from_slice::<Value>(bytes).unwrap_or_default();
    let error = body["error"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if code == StatusCode::TOO_MANY_REQUESTS
        || error.contains("rate limit")
        || error.contains("rate-limit")
        || error.contains("too many requests")
        || error.contains("requests too quickly")
    {
        if error.contains("ip address") {
            Status::IpLimited
        } else if error.contains("user-agent") || error.contains("user agent") {
            Status::AgentLimited
        } else {
            Status::RateLimited
        }
    } else if error.contains("search server is currently busy") {
        Status::SearchBusy
    } else if error.contains("web server is currently busy") {
        Status::ProviderBusy
    } else {
        Status::Http
    }
}

async fn refusal_status(response: &mut reqwest::Response) -> Status {
    let mut bytes = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        if chunk.len() > 4096 - bytes.len() {
            bytes.clear();
            break;
        }
        bytes.extend_from_slice(&chunk);
    }
    refusal(response.status(), &bytes)
}

const BUSY_WAIT: i32 = 10;

pub(super) fn busy(status: Status, code: Option<u16>) -> bool {
    code == Some(503)
        && matches!(status, Status::SearchBusy | Status::ProviderBusy)
}

fn provider_error(
    status: StatusCode,
    reason: Status,
    after: Option<&str>,
) -> Failure {
    let mut failure = http(status, after);
    if let Failure::Failed(kind, code, delay) = &mut failure {
        *kind = reason;
        // A temporary global overload can advertise a short wait. Only
        // that explicit category uses the shorter floor. Respect the full
        // requested duration and keep the conservative fallback on malformed
        // headers, 429 and unclassified responses.
        if busy(reason, *code) {
            *delay = Some(match after {
                None => BUSY_WAIT,
                Some(value) => {
                    requested_delay(value).unwrap_or(RETRY).max(BUSY_WAIT)
                }
            });
        }
    }
    failure
}

async fn receive(request: RequestBuilder) -> Reply<Value> {
    let mut response = request
        .header("Accept", "application/json")
        .header("Accept-Encoding", "identity")
        .send()
        .await
        .map_err(transport)?;
    let status = response.status();
    if status != StatusCode::OK {
        let reason = if matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            refusal_status(&mut response).await
        } else {
            Status::Http
        };
        let after = response
            .headers()
            .get("retry-after")
            .map(|v| v.to_str().unwrap_or(""));
        return Err(provider_error(status, reason, after));
    }
    if response.content_length().is_some_and(|n| n > BYTES as u64) {
        return Err(Failure::Failed(Status::TooLarge, Some(200), None));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if chunk.len() > BYTES - body.len() {
            return Err(Failure::Failed(Status::TooLarge, Some(200), None));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map_err(|_| Failure::Failed(Status::Parse, Some(200), None))
}

#[derive(Debug, Default)]
pub(super) struct Pace {
    next: Option<Instant>,
    cooldown: Option<(Instant, Status, Option<u16>)>,
    refusals: u32,
}

static PACE: std::sync::LazyLock<Mutex<Pace>> =
    std::sync::LazyLock::new(Mutex::default);

impl Pace {
    fn remaining(&self) -> Option<i32> {
        let remaining =
            self.cooldown?.0.checked_duration_since(Instant::now())?;
        Some(remaining.as_secs_f64().ceil() as i32)
    }

    fn observe(&mut self, result: &mut Reply<Value>) {
        if let Err(Failure::Failed(status, code, delay)) = result {
            let seconds = match (*status, *code) {
                (Status::Http, Some(401 | 403)) => 900,
                (Status::Tls, _) => TLS_WAIT,
                (_, Some(_)) if delay.is_some() => {
                    // Back off across albums as well as on each album. A
                    // larger provider Retry-After always takes precedence.
                    let interval = if busy(*status, *code)
                        && delay.is_some_and(|n| n < RETRY)
                    {
                        BUSY_WAIT
                    } else {
                        RETRY
                    };
                    let wait = delay
                        .unwrap_or(0)
                        .max((interval << self.refusals).min(600));
                    self.refusals = (self.refusals + 1).min(6);
                    *delay = Some(wait);
                    wait
                }
                (
                    Status::Dns
                    | Status::Timeout
                    | Status::Connect
                    | Status::Transport,
                    _,
                ) => 10,
                _ => 0,
            };
            if seconds > 0 {
                self.cooldown = Some((
                    Instant::now() + Duration::from_secs(seconds as u64),
                    *status,
                    *code,
                ));
            }
        } else {
            self.refusals = 0;
            self.cooldown = None;
        }
    }
}

pub(super) async fn cooling_down() -> bool {
    PACE.lock().await.remaining().is_some()
}

pub(super) async fn permit(
    guard: Option<(&PostgresCatalogRepository, &Work)>,
) -> Reply<tokio::sync::MutexGuard<'static, Pace>> {
    let mut pace = PACE.lock().await;
    if let Some(seconds) = pace.remaining()
        && let Some((_, cause, code)) = pace.cooldown
    {
        return Err(Failure::Paused(cause, code, seconds));
    }
    if let Some(next) = pace.next {
        sleep_until(next).await;
    }
    if let Some((repo, work)) = guard
        && !repo.music_lookup_allowed(work).await.unwrap_or(false)
    {
        return Err(Failure::Cancelled);
    }
    pace.next = Some(Instant::now() + Duration::from_millis(1100));
    Ok(pace)
}

fn agent_version(version: &str) -> &str {
    let mut parts = version.split('.');
    if version.len() <= 32
        && (0..3).all(|_| {
            parts.next().is_some_and(|s| {
                !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
            })
        })
        && parts.next().is_none()
    {
        version
    } else {
        env!("CARGO_PKG_VERSION")
    }
}

async fn send(
    pace: &mut Pace,
    client: &Client,
    contact: &str,
    url: Url,
) -> Reply<Value> {
    let release = crate::infra::http_app::release_version();
    let agent = format!("Ferrex/{} ( {contact} )", agent_version(&release));
    let mut answer = receive(client.get(url).header("User-Agent", agent)).await;
    pace.observe(&mut answer);
    answer
}

pub(super) async fn fetch(
    client: &Client,
    contact: &str,
    url: Url,
    guard: Option<(&PostgresCatalogRepository, &Work)>,
) -> Reply<Value> {
    let mut pace = permit(guard).await?;
    send(&mut pace, client, contact, url).await
}

pub(crate) async fn reference(
    repo: &PostgresCatalogRepository,
    corpus: &AuthorizedCorpus,
    library: Uuid,
) -> Result<Diagnostic> {
    repo.music_reference_allowed(corpus, library).await?;
    let mut pace = match permit(None).await {
        Ok(permit) => permit,
        Err(error) => {
            return error.diagnostic(Stage::Reference).ok_or_else(|| {
                MediaError::Internal("Music lookup cancelled".into())
            });
        }
    };
    let Ok(client) = music_client() else {
        return Ok(Diagnostic::new(Stage::Reference, Status::Transport));
    };
    repo.music_reference_allowed(corpus, library).await?;
    pace.next = Some(Instant::now() + Duration::from_millis(1100));
    let result =
        send(&mut pace, &client, CONTACT, release_url(REFERENCE)).await;
    let mut report = match result {
        Ok(value) => {
            let status = if uuid(&value["id"]) == Some(REFERENCE)
                && super::compare::valid_release(&value)
            {
                Status::Verified
            } else {
                Status::Parse
            };
            Diagnostic {
                http_status: Some(200),
                ..Diagnostic::new(Stage::Reference, status)
            }
        }
        Err(error) => error.diagnostic(Stage::Reference).ok_or_else(|| {
            MediaError::Internal("Music lookup cancelled".into())
        })?,
    };
    report.retry_at = pace.remaining().map(|seconds| {
        chrono::Utc::now() + chrono::Duration::seconds(i64::from(seconds))
    });
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn musicbrainz_reference_is_an_immutable_public_lookup() {
        let url = release_url(REFERENCE);
        assert_eq!(url.host_str(), Some("musicbrainz.org"));
        assert_eq!(url.scheme(), "https");
        assert_eq!(
            url.path(),
            "/ws/2/release/59211ea4-ffd2-4ad9-9a4e-941d3148024a"
        );
        assert_eq!(url.query_pairs().count(), 2);
        assert!(url.username().is_empty() && url.password().is_none());
        assert!(serde_json::from_value::<music_review::Reference>(
            serde_json::json!({"library": Uuid::new_v4(), "query": "untrusted"})
        ).is_err());
    }

    #[test]
    fn musicbrainz_distinguishes_explicit_limits_from_unclassified_outages() {
        assert_eq!(agent_version("0.390.8"), "0.390.8");
        assert_eq!(agent_version("0.390.8 private"), env!("CARGO_PKG_VERSION"));
        for (error, status) in [
            (
                "The MusicBrainz web server is currently busy.",
                Status::ProviderBusy,
            ),
            (
                "The MusicBrainz search server is currently busy.",
                Status::SearchBusy,
            ),
            ("Rate limit exceeded for IP address", Status::IpLimited),
            ("User-Agent rate limit exceeded", Status::AgentLimited),
            ("Service unavailable", Status::Http),
            (
                "Web server is currently busy. Rate limit exceeded for IP address.",
                Status::IpLimited,
            ),
        ] {
            let body =
                serde_json::json!({"error":error,"help":"private"}).to_string();
            assert_eq!(
                refusal(StatusCode::SERVICE_UNAVAILABLE, body.as_bytes()),
                status
            );
        }
        assert_eq!(
            refusal(StatusCode::TOO_MANY_REQUESTS, b""),
            Status::RateLimited
        );
    }

    #[test]
    fn musicbrainz_repeated_refusals_back_off_across_albums_and_clear_on_success()
     {
        let mut pace = Pace::default();
        for expected in [60, 120, 240, 480, 600, 600] {
            let mut result =
                Err(Failure::Failed(Status::ProviderBusy, Some(503), Some(60)));
            pace.observe(&mut result);
            assert!(pace.remaining().unwrap() >= expected - 1);
            assert!(
                matches!(result, Err(Failure::Failed(_, _, Some(delay))) if delay == expected)
            );
        }
        let report = Failure::Paused(Status::ProviderBusy, Some(503), 240)
            .diagnostic(Stage::Reference)
            .unwrap();
        assert_eq!(report.status, Status::Cooldown);
        assert_eq!(report.cooldown_cause, Some(Status::ProviderBusy));
        pace.observe(&mut Ok(Value::Null));
        assert_eq!(pace.remaining(), None);
        assert_eq!(pace.refusals, 0);
    }

    #[test]
    fn musicbrainz_busy_service_backs_off_without_overriding_a_provider_delay()
    {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let mut pace = Pace::default();
        for seconds in [10, 20, 40, 80, 160, 320, 600, 600] {
            let mut result = Err(provider_error(
                unavailable,
                Status::ProviderBusy,
                Some("2"),
            ));
            pace.observe(&mut result);
            assert_eq!(
                result,
                Err(Failure::Failed(
                    Status::ProviderBusy,
                    Some(503),
                    Some(seconds)
                ))
            );
        }
        pace.observe(&mut Ok(Value::Null));
        assert_eq!(pace.remaining(), None);
        for (code, reason, after, wait) in [
            (unavailable, Status::SearchBusy, None, 10),
            (unavailable, Status::SearchBusy, Some(""), 60),
            (unavailable, Status::SearchBusy, Some("45"), 45),
            (unavailable, Status::ProviderBusy, Some("2"), 10),
            (unavailable, Status::ProviderBusy, Some("not-a-date"), 60),
            (unavailable, Status::ProviderBusy, Some(" 120 "), 120),
            (unavailable, Status::ProviderBusy, Some("0"), 10),
            (unavailable, Status::IpLimited, Some("2"), 60),
            (
                StatusCode::TOO_MANY_REQUESTS,
                Status::RateLimited,
                Some("2"),
                60,
            ),
            (unavailable, Status::ProviderBusy, Some("14400"), 14400),
            (unavailable, Status::IpLimited, None, 60),
            (unavailable, Status::AgentLimited, None, 60),
            (unavailable, Status::RateLimited, None, 60),
            (unavailable, Status::Http, None, 60),
            (
                StatusCode::TOO_MANY_REQUESTS,
                Status::ProviderBusy,
                None,
                60,
            ),
        ] {
            let mut result = Err(provider_error(code, reason, after));
            pace.observe(&mut result);
            assert_eq!(
                result,
                Err(Failure::Failed(reason, Some(code.as_u16()), Some(wait)))
            );
            pace.observe(&mut Ok(Value::Null));
        }
    }

    #[test]
    fn musicbrainz_provider_cooldown_is_shared_and_redacted() {
        let mut pace = Pace::default();
        for code in [429, 503, 408] {
            let failure =
                http(StatusCode::from_u16(code).unwrap(), Some("900"));
            let report = failure.diagnostic(Stage::Search).unwrap();
            assert_eq!(report.http_status, Some(code));
            assert!(report.retry_at.is_some());
            pace.observe(&mut Err(failure));
            assert!(pace.remaining().unwrap() >= 899);
        }
        let missing = http(StatusCode::NOT_FOUND, None);
        assert_eq!(missing.diagnostic(Stage::Release).unwrap().retry_at, None);
        let mut pace = Pace::default();
        pace.observe(&mut Err(missing));
        assert!(pace.remaining().is_none());
        for (cause, status) in [
            ("dns error while sending private@example.test", Status::Dns),
            (
                "invalid peer certificate for private@example.test",
                Status::Tls,
            ),
            ("connection refused private@example.test", Status::Connect),
        ] {
            let kind = classify(&std::io::Error::other(cause), Status::Connect);
            assert_eq!(kind, status);
            let failure = connection_failure(kind);
            let report = failure.diagnostic(Stage::Reference);
            if status == Status::Tls {
                pace.observe(&mut Err(failure));
                assert!(pace.remaining().unwrap() >= 899);
                assert!(report.as_ref().unwrap().retry_at.is_some());
                pace.observe(&mut Ok(Value::Null));
                assert_eq!(pace.remaining(), None);
            }
            assert!(
                !serde_json::to_string(&report).unwrap().contains("private")
            );
        }
    }
}
