//! Requests on a verified route. A delivery failure can be ambiguous, so
//! only an empty GET/HEAD may be sent again after a confirmed connection loss.
use super::*;
use http_body_util::Empty;
use hyper::{Method, body::Body as _};

pub(super) struct Read {
    method: Method,
    uri: hyper::Uri,
    headers: hyper::HeaderMap,
    pub(super) retried: bool,
}

impl Read {
    pub(super) fn capture(request: &Request<Incoming>) -> Option<Self> {
        let path = request.uri().path();
        // The legacy ticket endpoint issues a credential on GET.
        if (path.starts_with("/api/v1/stream/") && path.ends_with("/ticket"))
            || !matches!(*request.method(), Method::GET | Method::HEAD)
            || !request.body().is_end_stream()
            || request.headers().contains_key(header::UPGRADE)
            || request.headers().contains_key(header::EXPECT)
        {
            return None;
        }
        Some(Self {
            method: request.method().clone(),
            uri: request.uri().clone(),
            headers: request.headers().clone(),
            retried: false,
        })
    }

    fn session_read(&self) -> bool {
        self.method == Method::GET
            && matches!(
                self.uri.path(),
                "/api/v1/setup/status"
                    | "/api/v1/users/me"
                    | "/api/v1/users/me/permissions"
                    | "/api/v1/users/me/content-access"
            )
    }

    pub(super) fn original_file(&self) -> bool {
        self.method == Method::GET
            && self
                .uri
                .path()
                .strip_prefix("/api/v1/stream/")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            && !url::form_urlencoded::parse(
                self.uri.query().unwrap_or_default().as_bytes(),
            )
            .any(|(name, _)| name == "transcode_session" || name == "asset")
    }

    pub(super) fn request(&self) -> Request<Body> {
        let mut request = Request::new(
            Empty::new()
                .map_err(|never| -> BoxError { match never {} })
                .boxed_unsync(),
        );
        *request.method_mut() = self.method.clone();
        *request.uri_mut() = self.uri.clone();
        *request.headers_mut() = self.headers.clone();
        request
    }
}

pub(super) fn boxed(body: Incoming) -> Body {
    body.map_err(|error| -> BoxError { Box::new(error) })
        .boxed_unsync()
}

impl Shared {
    /// Before a stream exists no part of the request can have reached the
    /// server. A close racing stream creation can therefore retry the open
    /// for any method, without replaying a write.
    pub(super) async fn stream(
        self: &Arc<Self>,
    ) -> anyhow::Result<(
        DirectRoute,
        hyper::client::conn::http1::SendRequest<Body>,
    )> {
        let mut route = self.connection().await?;
        let (send, recv) = match route.open_bi().await {
            Err(_) if !route.is_open() => {
                route = self.connection().await?;
                route.open_bi().await?
            }
            other => other?,
        };
        let io = Metered {
            inner: tokio::io::join(recv, send),
            state: self.clone(),
        };
        let (sender, http) =
            hyper::client::conn::http1::handshake(TokioIo::new(io)).await?;
        let cancel = self.cancel.clone();
        self.tasks.spawn(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {},
                _ = http.with_upgrades() => {},
            }
        });
        Ok((route, sender))
    }

    pub(super) async fn send(
        self: &Arc<Self>,
        request: Request<Incoming>,
        read: &mut Option<Read>,
    ) -> anyhow::Result<(DirectRoute, Response<Incoming>)> {
        let (route, mut sender) = self.stream().await?;
        let sending = sender.send_request(request.map(boxed));
        tokio::pin!(sending);
        let response = if read.as_ref().is_some_and(Read::session_read) {
            tokio::select! {
                biased;
                result = &mut sending => result,
                _ = self.guard_read(&route) => sending.await,
            }
        } else {
            sending.await
        };
        match response {
            Err(error) if !route.is_open() => {
                let Some(read) = read.as_mut() else {
                    return Err(error.into());
                };
                // A new access challenge needs a new nonce and RTT window.
                if read.headers.contains_key("x-ferrex-verification-nonce") {
                    return Err(error.into());
                }
                read.retried = true;
                let (replacement, mut sender) = self.stream().await?;
                Ok((replacement, sender.send_request(read.request()).await?))
            }
            result => Ok((route, result?)),
        }
    }
}
