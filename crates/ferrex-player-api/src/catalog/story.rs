//! Pin the login and content grant that opened this file. Only the UI's
//! loopback capability crosses the boundary into the renderer.
use super::CatalogConnection;
use crate::{
    ApiClient,
    api_client::decode_api_response,
    content_access::ContentAccessReceipt,
    history::{Delivery, HistoryError, HistoryFailure},
};
use ferrex_core::{
    api::{
        routes::{utils::replace_param, v1::story as route},
        types::story::*,
    },
    player_prelude::ApiResponse,
};
use reqwest::{Method, StatusCode, header::HeaderMap};
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;
use uuid::Uuid;

mod edits;
mod navigation;

type Result<T> = std::result::Result<T, HistoryError>;

#[derive(Clone)]
pub struct StoryConnection {
    transport: CatalogConnection,
    grant: ContentAccessReceipt,
}

impl std::fmt::Debug for StoryConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoryConnection").finish_non_exhaustive()
    }
}

impl ApiClient {
    pub fn story_connection(&self, account: Uuid) -> Result<StoryConnection> {
        let transport = self.catalog_connection(account)?;
        let grant = self.native_content_access(&transport.lineage, account)?;
        Ok(StoryConnection { transport, grant })
    }
}

fn invalid() -> HistoryError {
    HistoryError::read(HistoryFailure::Protocol)
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value)
        .map_err(|_| HistoryError::local(HistoryFailure::InvalidRequest))
}

fn valid_reel(reel: &StoryReel) -> bool {
    !reel.id.is_nil()
        && (1..=MAX_REEL_BYTES).contains(&reel.bytes)
        && (1..=MAX_REEL_MS).contains(&reel.duration_ms)
        && (1..=MAX_REEL_CLIPS).contains(&reel.clips)
        && reel.valid_moments()
}

fn valid_headers(
    headers: &HeaderMap,
    first: u64,
    last: u64,
    size: u64,
) -> bool {
    let single = |name: &str| {
        let mut values = headers.get_all(name).iter();
        let value = values.next()?.to_str().ok()?;
        values.next().is_none().then_some(value)
    };
    let interval = format!("bytes {first}-{last}/{size}");
    single("Content-Type") == Some("video/mp4")
        && single("Content-Range") == Some(interval.as_str())
        && single("Content-Length").and_then(|s| s.parse::<u64>().ok())
            == Some(last - first + 1)
        && (!headers.contains_key("Content-Encoding")
            || single("Content-Encoding") == Some("identity"))
}

impl StoryConnection {
    pub fn current(&self) -> bool {
        self.transport
            .client
            .same_native_grant(&self.transport.lineage, &self.grant)
    }

    fn check(&self, delivery: Delivery) -> Result<()> {
        self.current().then_some(()).ok_or_else(|| {
            HistoryError::new(HistoryFailure::IdentityChanged, delivery)
        })
    }

    async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<T> {
        self.check(Delivery::NotDispatched)?;
        let editing = path.starts_with(route::EDITS);
        let delivery = if !method.is_safe() {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        // Compilation can take up to two minutes. Isolate optional story
        // timeouts from the normal player's connection state and never
        // automatically replay consent, coverage or a preview.
        let mut request = self
            .transport
            .client
            .catalog_request(&self.transport.lineage, method, path)
            .await?
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(if path == route::ALIGN {
                4200
            } else if path == route::TOGETHER {
                5
            } else if editing {
                600
            } else if path == route::EXCHANGE {
                20
            } else if path == route::PREVIEW {
                150
            } else {
                15
            }));
        if let Some(bytes) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(bytes);
        }
        let unavailable =
            || HistoryError::new(HistoryFailure::Unavailable, delivery);
        let protocol = || HistoryError::new(HistoryFailure::Protocol, delivery);
        let mut response = request.send().await.map_err(|_| unavailable())?;
        self.check(delivery)?;
        if response.status() != StatusCode::OK {
            return Err(HistoryError::http(
                response.status().as_u16(),
                delivery == Delivery::Uncertain,
                &[],
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) =
            response.chunk().await.map_err(|_| unavailable())?
        {
            let limit = if editing {
                edit::MAX_DOCUMENT + 16 * 1024
            } else if path == route::PLACES {
                48 * 1024
            } else {
                16 * 1024
            };
            if bytes.len() + chunk.len() > limit {
                return Err(protocol());
            }
            bytes.extend_from_slice(&chunk);
        }
        self.check(delivery)?;
        let response: ApiResponse<T> =
            serde_json::from_slice(&bytes).map_err(|_| protocol())?;
        decode_api_response(response).map_err(|_| protocol())
    }

    pub async fn source(&self, file_id: Uuid) -> Result<StorySource> {
        let path =
            replace_param(route::SOURCE, "{file_id}", file_id.to_string());
        let source: StorySource = self.json(Method::GET, &path, None).await?;
        if source.file_id != file_id
            || (source.enabled && source.revision.is_empty())
        {
            return Err(invalid());
        }
        Ok(source)
    }

    /// Account-level consent is available before opening the first film.
    pub async fn enabled(&self) -> Result<bool> {
        let current: StorySettings =
            self.json(Method::GET, route::SETTINGS, None).await?;
        Ok(current.enabled)
    }

    pub async fn set_enabled(&self, enabled: bool) -> Result<()> {
        let body = encode(&StorySettings { enabled })?;
        let saved: StorySettings =
            self.json(Method::PUT, route::SETTINGS, Some(body)).await?;
        (saved.enabled == enabled).then_some(()).ok_or_else(invalid)
    }

    pub async fn coverage(&self, request: &StoryCoverage) -> Result<()> {
        let saved: StorySource = self
            .json(Method::POST, route::COVERAGE, Some(encode(request)?))
            .await?;
        if !saved.enabled
            || saved.file_id != request.file_id
            || saved.revision != request.revision
        {
            return Err(HistoryError::read(HistoryFailure::IdentityChanged));
        }
        Ok(())
    }

    pub async fn context(
        &self,
        request: &StoryPreview,
    ) -> Result<StoryContext> {
        let context: StoryContext = self
            .json(Method::POST, route::CONTEXT, Some(encode(request)?))
            .await?;
        if !context.valid_for(request) {
            return Err(invalid());
        }
        Ok(context)
    }

    pub async fn threads(&self, request: &StoryPreview) -> Result<Vec<String>> {
        let choices: StoryThreads = self
            .json(Method::POST, route::THREADS, Some(encode(request)?))
            .await?;
        if !choices.valid() {
            return Err(invalid());
        }
        Ok(choices.phrases)
    }

    pub async fn preview(&self, request: &StoryPreview) -> Result<StoryResult> {
        let result: StoryResult = self
            .json(Method::POST, route::PREVIEW, Some(encode(request)?))
            .await?;
        if let Some(reel) = &result.reel
            && (result.reason.is_some()
                || !valid_reel(reel)
                || reel.next_offset.is_some_and(|n| {
                    request.mode != StoryMode::Thread
                        || n <= request.offset
                        || n > 16_000
                }))
        {
            return Err(invalid());
        }
        Ok(result)
    }

    pub async fn together(
        &self,
        request: &together::Together,
    ) -> Result<together::Shared> {
        use together::{Phase, Together};
        let shared: together::Shared = self
            .json(Method::POST, route::TOGETHER, Some(encode(request)?))
            .await?;
        let valid = match request {
            Together::Join { .. } => shared.phase != Phase::Ended,
            Together::Leave { id } => {
                shared.id == *id && shared.phase == Phase::Ended
            }
            Together::Poll { id } | Together::Ready { id } => shared.id == *id,
        };
        if !valid
            || shared.id.is_nil()
            || shared.clock_id.is_nil()
            || shared.reel.is_some()
                != matches!(shared.phase, Phase::Loading | Phase::Playing)
            || shared.start_us.is_some() != (shared.phase == Phase::Playing)
            || shared.reel.as_ref().is_some_and(|reel| {
                !valid_reel(reel)
                    || reel.id != shared.id
                    || reel.next_offset.is_some()
                    || !reel.moments.is_empty()
            })
        {
            return Err(invalid());
        }
        Ok(shared)
    }

    /// One inclusive interval. Periodically authorize a one-byte read even
    /// when native playback is paused or the entire file has buffered.
    pub async fn range(
        &self,
        reel: &StoryReel,
        first: u64,
        last: u64,
    ) -> Result<Vec<u8>> {
        if !valid_reel(reel)
            || first > last
            || last >= reel.bytes
            || last - first >= MAX_RANGE_BYTES
        {
            return Err(HistoryError::local(HistoryFailure::InvalidRequest));
        }
        let path = replace_param(route::REEL, "{id}", reel.id.to_string());
        self.check(Delivery::NotDispatched)?;
        let mut response = self
            .transport
            .client
            .catalog_get(&self.transport.lineage, &path)
            .await?
            .header("Accept", "video/mp4")
            .header("Accept-Encoding", "identity")
            .header("Range", format!("bytes={first}-{last}"))
            .timeout(Duration::from_secs(if first == last { 5 } else { 15 }))
            .send()
            .await
            .map_err(|_| HistoryError::read(HistoryFailure::Unavailable))?;
        if response.status() != StatusCode::PARTIAL_CONTENT {
            return Err(HistoryError::http(
                response.status().as_u16(),
                false,
                &[],
            ));
        }
        if !valid_headers(response.headers(), first, last, reel.bytes) {
            return Err(invalid());
        }
        let count = (last - first + 1) as usize;
        let mut bytes = Vec::with_capacity(count);
        while let Some(chunk) = response.chunk().await.map_err(|_| invalid())? {
            if bytes.len() + chunk.len() > count {
                return Err(invalid());
            }
            bytes.extend_from_slice(&chunk);
        }
        self.check(Delivery::ReadOnly)?;
        (bytes.len() == count).then_some(bytes).ok_or_else(invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_unencoded_mp4_slices_reach_the_renderer() {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "video/mp4".parse().unwrap());
        headers.insert("content-range", "bytes 21-30/80".parse().unwrap());
        headers.insert("content-length", "10".parse().unwrap());
        assert!(valid_headers(&headers, 21, 30, 80));
        assert!(!valid_headers(&headers, 21, 30, 81));
        assert!(!valid_headers(&headers, 20, 29, 80));
        for (name, value) in [
            ("content-type", "text/html"),
            ("content-length", "11"),
            ("content-range", "bytes 0-30/80"),
            ("content-encoding", "gzip"),
        ] {
            let mut bad = headers.clone();
            bad.insert(name, value.parse().unwrap());
            assert!(!valid_headers(&bad, 21, 30, 80));
        }
        headers.append("content-range", "bytes 21-30/80".parse().unwrap());
        assert!(!valid_headers(&headers, 21, 30, 80));
    }
}
