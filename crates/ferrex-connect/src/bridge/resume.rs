//! Continue an interrupted original-file response without exposing a second
//! HTTP response to the player. The stream is pulled by the local consumer.
//! A dropped player read drops any in-flight range request as well.
use super::{
    request::{self, Read},
    *,
};
use futures_util::stream::try_unfold;
use http_body_util::StreamBody;
use hyper::{HeaderMap, body::Frame, header::HeaderValue};
use tokio::time::Instant;

/// The exact representation and the half-open span still owed to the player.
#[derive(Debug, PartialEq, Eq)]
struct Remainder {
    next: u64,
    end: u64,
    total: u64,
    tag: HeaderValue,
    content_type: Option<HeaderValue>,
}

fn single(
    headers: &HeaderMap,
    name: header::HeaderName,
) -> Option<&HeaderValue> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

impl Remainder {
    fn from_response(response: &Response<Incoming>) -> Option<Self> {
        let headers = response.headers();
        if headers.contains_key(header::CONTENT_ENCODING)
            || headers.contains_key(header::TRANSFER_ENCODING)
            || single(headers, header::ACCEPT_RANGES)? != "bytes"
        {
            return None;
        }
        // Only the strong generation tags issued for original files.
        let tag = single(headers, header::ETAG)?;
        let value = tag.to_str().ok()?.strip_prefix('"')?.strip_suffix('"')?;
        if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let length = single(headers, header::CONTENT_LENGTH)?
            .to_str()
            .ok()?
            .parse::<u64>()
            .ok()?;
        let (next, end, total) = match response.status() {
            StatusCode::OK if !headers.contains_key(header::CONTENT_RANGE) => {
                (0, length, length)
            }
            StatusCode::PARTIAL_CONTENT => {
                let range = single(headers, header::CONTENT_RANGE)?
                    .to_str()
                    .ok()?
                    .strip_prefix("bytes ")?;
                let (span, size) = range.split_once('/')?;
                let (first, last) = span.split_once('-')?;
                (
                    first.parse::<u64>().ok()?,
                    last.parse::<u64>().ok()?.checked_add(1)?,
                    size.parse::<u64>().ok()?,
                )
            }
            _ => return None,
        };
        if next >= end || end > total || end - next != length {
            return None;
        }
        let mut types = headers.get_all(header::CONTENT_TYPE).iter();
        let content_type = types.next().cloned();
        if types.next().is_some() {
            return None;
        }
        Some(Self {
            next,
            end,
            total,
            tag: tag.clone(),
            content_type,
        })
    }
}

struct Playback {
    state: Arc<Shared>,
    route: DirectRoute,
    body: Incoming,
    read: Read,
    recovered: Option<(Instant, u64)>,
    remaining: Remainder,
}

impl Playback {
    async fn next(&mut self) -> anyhow::Result<Option<Frame<Bytes>>> {
        while self.remaining.next < self.remaining.end {
            match self.body.frame().await {
                Some(Ok(frame)) => {
                    let bytes = frame.data_ref().ok_or_else(|| {
                        anyhow::anyhow!("unexpected playback trailer")
                    })?;
                    ensure!(
                        bytes.len() as u64
                            <= self.remaining.end - self.remaining.next,
                        "playback length exceeded"
                    );
                    self.remaining.next += bytes.len() as u64;
                    return Ok(Some(frame));
                }
                // Never turn an application failure (e.g. a revoked cookie)
                // into a retry while the route is still alive.
                Some(Err(error)) if self.route.is_open() => {
                    return Err(error.into());
                }
                None if self.route.is_open() => {
                    anyhow::bail!("incomplete playback response")
                }
                _ => self.resume().await?,
            }
        }
        Ok(None)
    }

    async fn resume(&mut self) -> anyhow::Result<()> {
        // A single film can span several independent network changes.
        // One recovery per interruption, including a retry before headers.
        // Both elapsed time and actual progress are required to rearm it.
        if let Some((at, offset)) = self.recovered {
            ensure!(
                at.elapsed() >= Duration::from_secs(30)
                    && self.remaining.next.saturating_sub(offset) >= 256 * 1024,
                "playback interrupted again before recovery"
            );
        }
        let mut request = self.read.request();
        request.headers_mut().insert(
            header::RANGE,
            format!("bytes={}-{}", self.remaining.next, self.remaining.end - 1)
                .parse()?,
        );
        request
            .headers_mut()
            .insert(header::IF_RANGE, self.remaining.tag.clone());
        let (route, mut sender) = self.state.stream().await?;
        let response = sender.send_request(request).await?;
        // A full response, a new validator, shifted bounds, denial, or any
        // change in representation must terminate the original response.
        ensure!(
            response.status() == StatusCode::PARTIAL_CONTENT
                && Remainder::from_response(&response).as_ref()
                    == Some(&self.remaining),
            "playback range could not be confirmed"
        );
        self.route = route;
        self.body = response.into_body();
        self.recovered = Some((Instant::now(), self.remaining.next));
        Ok(())
    }
}

pub(super) fn response(
    state: Arc<Shared>,
    route: DirectRoute,
    response: Response<Incoming>,
    read: Option<Read>,
) -> Response<Body> {
    let Some(read) = read.filter(Read::original_file) else {
        return response.map(request::boxed);
    };
    let Some(remaining) = Remainder::from_response(&response) else {
        return response.map(request::boxed);
    };
    response.map(|body| {
        let playback = Playback {
            state,
            route,
            body,
            recovered: read.retried.then(|| (Instant::now(), remaining.next)),
            read,
            remaining,
        };
        let frames = try_unfold(playback, |mut playback| async move {
            let next = playback.next().await?;
            anyhow::Ok(next.map(|frame| (frame, playback)))
        });
        StreamBody::new(frames)
            .map_err(|error| -> BoxError { error.into() })
            .boxed_unsync()
    })
}
