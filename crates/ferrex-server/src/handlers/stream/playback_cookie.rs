//! Opt-in native playback cookie contract. The credential is media- and login-
//! bound by the auth service. Cookie scope alone never grants server authority.
use axum::http::{HeaderMap, header};
use serde::Deserialize;

pub const COOKIE_NAME: &str = "ferrex_playback_v1";

#[derive(Deserialize)]
pub enum TicketTransport {
    #[serde(rename = "cookie_v1")]
    CookieV1,
}
#[derive(Default, Deserialize)]
pub struct TicketOptions {
    pub transport: Option<TicketTransport>,
}

/// Reject ambiguous cookie authorities, and do not fall back from an explicit
/// invalid bearer/query credential. Never accept general account tokens in cookies.
pub(super) fn stream_credential<'a>(
    headers: &'a HeaderMap,
    query: Option<&'a str>,
) -> Result<Option<(&'a str, bool)>, ()> {
    if let Some(value) = headers.get(header::AUTHORIZATION) {
        let token = value
            .to_str()
            .map_err(|_| ())?
            .strip_prefix("Bearer ")
            .filter(|v| !v.is_empty())
            .ok_or(())?;
        return Ok(Some((token, false)));
    }
    if let Some(token) = query {
        return Ok(Some((token, false)));
    }
    let mut result = None;
    for value in headers.get_all(header::COOKIE) {
        for pair in value.to_str().map_err(|_| ())?.split(';') {
            let Some((name, value)) = pair.trim().split_once('=') else {
                continue;
            };
            if name == COOKIE_NAME {
                // Foundation may use RFC 2965 quoted cookie values. Only a
                // balanced wrapper is removed; the auth service verifies the
                // complete opaque value and its fixed-format media binding.
                let value = if let Some(quoted) = value.strip_prefix('"') {
                    quoted.strip_suffix('"').ok_or(())?
                } else {
                    value
                };
                if result.is_some()
                    || !value.starts_with("fp1.")
                    || value
                        .bytes()
                        .any(|b| b.is_ascii_whitespace() || b == b'"')
                {
                    return Err(());
                }
                result = Some((value, true));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_or_general_cookie_is_not_authority() {
        for cookie in [
            "ferrex_playback_v1=account",
            "ferrex_playback_v1=fp1.a; ferrex_playback_v1=fp1.b",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, cookie.parse().unwrap());
            assert!(stream_credential(&headers, None).is_err());
        }
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            "ferrex_playback_v1=\"fp1.a\"".parse().unwrap(),
        );
        assert_eq!(
            stream_credential(&headers, None),
            Ok(Some(("fp1.a", true)))
        );
        headers.insert(header::AUTHORIZATION, "Basic invalid".parse().unwrap());
        assert!(stream_credential(&headers, None).is_err());
    }
}

/// A native response cannot keep delivering bytes indefinitely after its short
/// authority expires. Revalidate revocation and content access at most every five
/// seconds while streaming; dropping the body drops the reader and pending work.
/// Each successful check also reads the grant's current expiry, so a response
/// that is still open when the owner renews the grant in place keeps going,
/// and one whose grant is not renewed still stops at that expiry.
pub(super) fn guard_body(
    body: axum::body::Body,
    state: crate::infra::app_state::AppState,
    token: String,
    media: uuid::Uuid,
    expires_at: chrono::DateTime<chrono::Utc>,
) -> axum::body::Body {
    bounded_body(
        body,
        expires_at,
        std::time::Duration::from_secs(5),
        move || {
            let state = state.clone();
            let token = token.clone();
            async move {
                let session = state
                    .auth_service()
                    .validate_session_token(&token)
                    .await
                    .ok()?;
                if session.playback_media_id != Some(media) {
                    return None;
                }
                let corpus = state
                    .unit_of_work()
                    .content_access
                    .resolve_corpus(session.user_id)
                    .await
                    .ok()?;
                state
                    .unit_of_work()
                    .content_access
                    .ensure_file_access(&corpus, media)
                    .await
                    .ok()?
                    .then_some(session.expires_at)
            }
        },
    )
}

/// `authorized` answers the grant's current expiry, or `None` once it is no
/// longer valid. The deadline always follows the latest answer; a check that
/// stalls cannot postpone it.
pub(crate) fn bounded_body<F, Fut>(
    body: axum::body::Body,
    expires_at: chrono::DateTime<chrono::Utc>,
    recheck: std::time::Duration,
    mut authorized: F,
) -> axum::body::Body
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<chrono::DateTime<chrono::Utc>>>
        + Send,
{
    use futures_util::StreamExt;
    use tokio::time::Instant;
    let deadline_at = |expires_at: chrono::DateTime<chrono::Utc>| {
        let now = Instant::now();
        let remaining = (expires_at - chrono::Utc::now())
            .to_std()
            .unwrap_or_default();
        now + remaining
    };
    let mut deadline = deadline_at(expires_at);
    // Count idle time before the first poll against the same grant.
    let mut check = tokio::time::interval_at(Instant::now() + recheck, recheck);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let stream = async_stream::stream! {
        let mut chunks = body.into_data_stream();
        // A ready chunk can win before the timer driver wakes an expired
        // sleep. Check the deadline both before polling and before delivery.
        while Instant::now() < deadline {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => break,
                _ = check.tick() => {
                    // A stalled database must not postpone expiry or keep sending.
                    match tokio::time::timeout_at(deadline, authorized()).await {
                        Ok(Some(current)) if Instant::now() < deadline => {
                            deadline = deadline_at(current);
                        }
                        _ => {
                            yield Err(std::io::Error::other("playback authority unavailable"));
                            return;
                        }
                    }
                }
                chunk = chunks.next() => match chunk {
                    Some(chunk) if Instant::now() < deadline => {
                        yield chunk.map_err(std::io::Error::other);
                    }
                    Some(_) => break,
                    None => return,
                }
            }
        }
        yield Err(std::io::Error::other("playback authority expired"));
    };
    axum::body::Body::from_stream(stream)
}

#[cfg(test)]
mod body_tests {
    use super::*;
    use axum::body::{Body, Bytes};
    use futures_util::StreamExt;

    fn pending_body() -> Body {
        Body::from_stream(futures_util::stream::pending::<
            Result<Bytes, std::io::Error>,
        >())
    }

    fn after(ms: i64) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now() + chrono::Duration::milliseconds(ms)
    }

    #[tokio::test]
    async fn expired_body_cannot_emit_buffered_media() {
        let body = bounded_body(
            Body::from("secret media"),
            chrono::Utc::now() - chrono::Duration::seconds(1),
            std::time::Duration::from_secs(5),
            || async { Some(chrono::Utc::now() + chrono::Duration::hours(1)) },
        );
        assert!(body.into_data_stream().next().await.unwrap().is_err());
    }

    #[tokio::test]
    async fn idle_body_observes_updated_expiry_before_the_first_read() {
        let body = bounded_body(
            Body::from("secret media"),
            after(60_000),
            std::time::Duration::from_millis(10),
            || async { Some(after(-1)) },
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let mut chunks = body.into_data_stream();
        assert!(matches!(chunks.next().await, Some(Err(_))));
        assert!(chunks.next().await.is_none());
    }

    #[tokio::test]
    async fn revocation_and_stalled_checks_stop_pending_media() {
        for stall in [false, true] {
            let body = bounded_body(
                pending_body(),
                after(30),
                std::time::Duration::from_millis(1),
                move || async move {
                    if stall {
                        std::future::pending::<()>().await;
                    }
                    None
                },
            );
            let first = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                body.into_data_stream().next(),
            )
            .await
            .unwrap();
            assert!(first.unwrap().is_err());
        }
    }

    #[tokio::test]
    async fn renewal_in_place_keeps_an_open_response_past_its_first_expiry() {
        // Renewed on every check: the response outlives its first 300 ms.
        let body = bounded_body(
            pending_body(),
            after(300),
            std::time::Duration::from_millis(20),
            || async { Some(after(300)) },
        );
        let mut stream = body.into_data_stream();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(1200),
                stream.next()
            )
            .await
            .is_err(),
            "a renewed grant must not cut the open response"
        );

        // Valid but never renewed: it still stops at the original expiry.
        let fixed = after(300);
        let started = tokio::time::Instant::now();
        let body = bounded_body(
            pending_body(),
            fixed,
            std::time::Duration::from_millis(20),
            move || async move { Some(fixed) },
        );
        let first = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            body.into_data_stream().next(),
        )
        .await
        .unwrap();
        assert!(first.unwrap().is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }
}
