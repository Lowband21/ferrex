//! Single-resource HTTP facade for embedded players. The player's fetcher
//! never sees the service bearer, catalog lease, filename or remote URL.
//! Only the owner can select the upstream and each bounded read rechecks it.

use bytes::Bytes;
use futures_util::stream;
use http_body_util::{BodyExt, Empty, StreamBody, combinators::UnsyncBoxBody};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Frame, Incoming},
    header,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{
    convert::Infallible, fmt, future::Future, io, sync::Arc, time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type Body = UnsyncBoxBody<Bytes, io::Error>;
const WINDOW: u64 = 512 * 1024;
const PATH: &str = "/__ferrex_connect/resource";

/// A renderer-local capability. Dropping the last owner closes the listener
/// and active responses, including responses currently waiting on the network.
pub struct LocalResource {
    url: url::Url,
    authorization: String,
    cancel: CancellationToken,
}

impl fmt::Debug for LocalResource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalResource").finish_non_exhaustive()
    }
}

impl Drop for LocalResource {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl LocalResource {
    /// Bind one random loopback port for this item. The callback accepts
    /// inclusive byte offsets and returns only the reviewed representation.
    pub async fn start<F, Fut>(
        length: u64,
        media_type: &str,
        fetch: F,
    ) -> io::Result<Self>
    where
        F: Fn(u64, u64) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = io::Result<Vec<u8>>> + Send + 'static,
    {
        if length == 0
            || length > i64::MAX as u64
            || !(media_type.starts_with("video/")
                || media_type.starts_with("audio/"))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mime = header::HeaderValue::from_str(media_type)
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let listener =
            TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let url = url::Url::parse(&format!("http://{addr}{PATH}"))
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let authorization = format!("Bearer {}", Uuid::new_v4());
        let item = Arc::new(Resource {
            host: addr.to_string(),
            authorization: authorization.clone(),
            length,
            mime,
            fetch,
        });
        let cancel = CancellationToken::new();
        let stopped = cancel.clone();
        tokio::spawn(async move {
            let budget = Arc::new(Semaphore::new(8));
            loop {
                let socket = tokio::select! {
                    biased;
                    _=stopped.cancelled()=>break,
                    result=listener.accept()=>match result {Ok((s,_))=>s,Err(_)=>break}
                };
                let Ok(permit) = budget.clone().try_acquire_owned() else {
                    continue;
                };
                let item = item.clone();
                let stopped = stopped.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let service = service_fn(move |request| {
                        let answer = item.reply(request);
                        async move { Ok::<_, Infallible>(answer) }
                    });
                    let mut builder =
                        hyper::server::conn::http1::Builder::new();
                    builder
                        .keep_alive(false)
                        .max_buf_size(16384)
                        .timer(hyper_util::rt::TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(5));
                    tokio::select! {
                        biased;
                        _=stopped.cancelled()=>{},
                        _=builder.serve_connection(TokioIo::new(socket),service)=>{}
                    }
                });
            }
        });
        Ok(Self {
            url,
            authorization,
            cancel,
        })
    }

    /// Loopback URL with no credentials or item identity.
    pub fn url(&self) -> &url::Url {
        &self.url
    }
    /// An ephemeral header for this port only.
    pub fn authorization(&self) -> &str {
        &self.authorization
    }
}

struct Resource<F> {
    host: String,
    authorization: String,
    length: u64,
    mime: header::HeaderValue,
    fetch: F,
}

fn range(value: &str, length: u64) -> Option<(u64, u64)> {
    let (lo, hi) = value.strip_prefix("bytes=")?.split_once('-')?;
    let decimal = |s: &str| {
        s.bytes()
            .all(|n| n.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    if lo.is_empty() {
        let tail = decimal(hi)?;
        return (tail > 0).then(|| (length.saturating_sub(tail), length - 1));
    }
    let start = decimal(lo)?;
    let end = if hi.is_empty() {
        length - 1
    } else {
        decimal(hi)?.min(length - 1)
    };
    (start <= end).then_some((start, end))
}

fn empty() -> Body {
    Empty::new().map_err(|never| match never {}).boxed_unsync()
}

impl<F, Fut> Resource<F>
where
    F: Fn(u64, u64) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = io::Result<Vec<u8>>> + Send + 'static,
{
    fn reply(self: &Arc<Self>, req: Request<Incoming>) -> Response<Body> {
        let h = req.headers();
        if req.uri().scheme().is_some()
            || req.uri().authority().is_some()
            || h.contains_key(header::ORIGIN)
            || h.get_all(header::HOST).iter().count() != 1
            || req.uri().path_and_query().map(|p| p.as_str()) != Some(PATH)
            || !matches!(*req.method(), Method::GET | Method::HEAD)
            || h.get(header::HOST).and_then(|v| v.to_str().ok())
                != Some(self.host.as_str())
            || h.get_all(header::AUTHORIZATION).iter().count() != 1
            || h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
                != Some(self.authorization.as_str())
        {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(empty())
                .unwrap();
        }
        let mut response = Response::builder()
            .header(header::CACHE_CONTROL, "private, no-store")
            .header(header::CONTENT_TYPE, self.mime.clone())
            .header(header::ACCEPT_RANGES, "bytes");
        let (start, end) = if let Some(v) = h.get(header::RANGE) {
            let selection = v
                .to_str()
                .ok()
                .and_then(|s| range(s, self.length))
                .filter(|_| h.get_all(header::RANGE).iter().count() == 1);
            let Some((start, end)) = selection else {
                return response
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes */{}", self.length),
                    )
                    .body(empty())
                    .unwrap();
            };
            response = response.status(StatusCode::PARTIAL_CONTENT).header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{}", self.length),
            );
            (start, end)
        } else {
            (0, self.length - 1)
        };
        response = response.header(header::CONTENT_LENGTH, end - start + 1);
        if req.method() == Method::HEAD {
            return response.body(empty()).unwrap();
        }
        let source = stream::try_unfold(
            (self.clone(), start),
            move |(item, lo)| async move {
                if lo > end {
                    return Ok::<_, io::Error>(None);
                }
                let hi = lo.saturating_add(WINDOW - 1).min(end);
                let bytes = (item.fetch)(lo, hi).await?;
                if bytes.len() as u64 != hi - lo + 1 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                Ok(Some((Frame::data(Bytes::from(bytes)), (item, hi + 1))))
            },
        );
        response
            .body(StreamBody::new(source).boxed_unsync())
            .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn only_the_current_capability_reads_bounded_bytes() {
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = reads.clone();
        let source =
            LocalResource::start(WINDOW + 20, "video/mp4", move |lo, hi| {
                observed.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert!(hi >= lo && hi - lo < WINDOW);
                    Ok((lo..=hi).map(|offset| (offset % 251) as u8).collect())
                }
            })
            .await
            .unwrap();
        let http = client();
        let request = || {
            http.get(source.url().clone())
                .header(header::AUTHORIZATION, source.authorization())
        };
        let head = http
            .head(source.url().clone())
            .header(header::AUTHORIZATION, source.authorization())
            .send()
            .await
            .unwrap();
        assert_eq!(head.status().as_u16(), 200);
        assert_eq!(
            head.headers()[header::CONTENT_LENGTH],
            (WINDOW + 20).to_string()
        );
        assert_eq!(
            http.get(source.url().clone())
                .send()
                .await
                .unwrap()
                .status()
                .as_u16(),
            404
        );
        assert_eq!(
            request()
                .header(header::AUTHORIZATION, "extra")
                .send()
                .await
                .unwrap()
                .status()
                .as_u16(),
            404
        );
        assert_eq!(
            request()
                .query(&[("other", "part")])
                .send()
                .await
                .unwrap()
                .status()
                .as_u16(),
            404
        );
        for bad in ["bytes=12-4", "bytes=0-4,5-6", "bytes=999999-", "bytes=-0"]
        {
            assert_eq!(
                request()
                    .header(header::RANGE, bad)
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .as_u16(),
                416
            );
        }
        assert_eq!(reads.load(Ordering::SeqCst), 0);
        let tail = request()
            .header(header::RANGE, "bytes=-6")
            .send()
            .await
            .unwrap();
        assert_eq!(tail.status().as_u16(), 206);
        assert_eq!(
            tail.headers()[header::CONTENT_RANGE],
            format!("bytes {}-{}/{}", WINDOW + 14, WINDOW + 19, WINDOW + 20)
        );
        assert_eq!(tail.bytes().await.unwrap().len(), 6);
        let bytes = request()
            .header(header::RANGE, "bytes=9-")
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(bytes.len(), WINDOW as usize + 11);
        assert!(bytes.iter().zip(9..).all(|(&v, n)| v == (n % 251) as u8));
        assert_eq!(reads.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn dropping_the_owner_terminates_an_already_open_range() {
        let held = Arc::new(tokio::sync::Notify::new());
        let pending = held.clone();
        let source =
            LocalResource::start(WINDOW + 1, "audio/flac", move |lo, hi| {
                let signal = pending.clone();
                async move {
                    if lo != 0 {
                        signal.notify_one();
                        std::future::pending::<()>().await;
                    }
                    Ok(vec![42; (hi - lo + 1) as usize])
                }
            })
            .await
            .unwrap();
        let response = client()
            .get(source.url().clone())
            .header(header::AUTHORIZATION, source.authorization())
            .send()
            .await
            .unwrap();
        let draining = tokio::spawn(response.bytes());
        tokio::time::timeout(Duration::from_secs(3), held.notified())
            .await
            .unwrap();
        drop(source);
        let ended = tokio::time::timeout(Duration::from_secs(2), draining)
            .await
            .unwrap()
            .unwrap();
        assert!(ended.is_err());
    }
}
