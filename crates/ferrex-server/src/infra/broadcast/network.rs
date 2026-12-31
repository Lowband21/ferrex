//! Every fetch, including playlist children and redirects, is confined to
//! origins the operator chose. FFmpeg receives bytes, never an upstream URL.
use super::{Problem, Result};
use url::Url;
use uuid::Uuid;
/// A secret-bearing endpoint. No Display, serialization or URL in diagnostics.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint(pub(crate) Url);

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Endpoint(<private>)")
    }
}

impl Endpoint {
    pub fn parse(s: &str) -> Option<Self> {
        Self::http(Url::parse(s).ok()?)
    }
    pub fn http(url: Url) -> Option<Self> {
        (matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none())
        .then_some(Self(url))
    }
    pub(crate) fn join(&self, path: &str) -> Option<Self> {
        Self::http(self.0.join(path).ok()?)
    }
}

/// Stable ID derived from an operator-chosen key, never from a credential.
pub fn source_id(key: &str) -> Uuid {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("ferrex:provider:{key}").as_bytes(),
    )
}

pub fn valid_key(key: &str) -> bool {
    (1..=80).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

use flate2::read::MultiGzDecoder;
use reqwest::{Client, Response, header, redirect::Policy};
use std::{collections::HashSet, fmt, io::Read, path::PathBuf, time::Duration};
use tokio::io::AsyncReadExt;
use url::Origin;

const MAX_REDIRECTS: usize = 5;
pub(super) const GUIDE_LIMIT: usize = 96 * 1024 * 1024;
pub(super) const DIRECTORY_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub(super) enum Document {
    File(PathBuf),
    Http(Endpoint),
}
impl fmt::Debug for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<server source>")
    }
}

impl Document {
    pub(super) fn from_location(s: &str) -> Result<Self> {
        if let Some(url) = Endpoint::parse(s) {
            return Ok(Self::Http(url));
        }
        let path = PathBuf::from(s);
        if path.is_absolute() {
            Ok(Self::File(path))
        } else {
            Err(Problem::Address)
        }
    }
    // Only the operator may select a local document. A child named by that
    // file still needs an explicitly allowed HTTP(S) origin.
    pub(super) fn join(&self, value: &str) -> Option<Endpoint> {
        match self {
            Self::File(_) => Endpoint::parse(value),
            Self::Http(base) => base.join(value),
        }
    }
    pub(super) fn base(&self) -> Option<&Endpoint> {
        match self {
            Self::Http(url) => Some(url),
            Self::File(_) => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct Network {
    client: Client,
    origins: HashSet<Origin>,
}

impl fmt::Debug for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Network")
            .field("allowed", &self.origins.len())
            .finish_non_exhaustive()
    }
}

impl Network {
    pub(super) fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(8))
            .read_timeout(Duration::from_secs(20))
            .pool_idle_timeout(Duration::from_secs(30))
            .user_agent("Ferrex/1 Live-TV")
            .build()
            .map_err(|_| Problem::Access)?;
        Ok(Self {
            client,
            origins: HashSet::new(),
        })
    }

    pub(super) fn allow(&mut self, endpoint: &Endpoint) {
        self.origins.insert(endpoint.0.origin());
    }

    pub(super) fn check(&self, url: Endpoint) -> Result<Endpoint> {
        self.origins
            .contains(&url.0.origin())
            .then_some(url)
            .ok_or(Problem::Origin)
    }

    pub(super) async fn open(
        &self,
        endpoint: &Endpoint,
    ) -> Result<(Endpoint, Response)> {
        self.fetch(endpoint, None).await
    }

    /// Apply an HLS byte range on every permitted hop. Reject a server
    /// that sends the entire backing object or a different byte range.
    pub(super) async fn fetch(
        &self,
        endpoint: &Endpoint,
        range: Option<(u64, u64)>,
    ) -> Result<(Endpoint, Response)> {
        let mut url = endpoint.clone();
        for _ in 0..=MAX_REDIRECTS {
            self.check(url.clone())?;
            let mut request = self.client.get(url.0.clone());
            if let Some((lo, hi)) = range {
                request = request
                    .header(header::RANGE, format!("bytes={lo}-{hi}"))
                    .header(header::ACCEPT_ENCODING, "identity");
            }
            let response = request.send().await.map_err(|_| Problem::Access)?;
            let status = response.status();
            if status.is_success() {
                if let Some((lo, hi)) = range {
                    let prefix = format!("bytes {lo}-{hi}/");
                    if status != reqwest::StatusCode::PARTIAL_CONTENT
                        || !response
                            .headers()
                            .get(header::CONTENT_RANGE)
                            .and_then(|h| h.to_str().ok())
                            .is_some_and(|s| s.starts_with(&prefix))
                    {
                        return Err(Problem::Format);
                    }
                }
                return Ok((url, response));
            }
            if status.is_redirection() {
                let next = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| url.join(value))
                    .ok_or(Problem::Address)?;
                url = next;
            } else if matches!(status.as_u16(), 401 | 403) {
                return Err(Problem::Login);
            } else if matches!(status.as_u16(), 409 | 429 | 503) {
                return Err(Problem::Busy);
            } else {
                return Err(Problem::Access);
            }
        }
        Err(Problem::Access)
    }

    pub(super) async fn read(
        &self,
        document: &Document,
        limit: usize,
    ) -> Result<(Option<Endpoint>, String)> {
        let (url, data) =
            tokio::time::timeout(Duration::from_secs(90), async {
                match document {
                    Document::File(path) => {
                        let file = tokio::fs::File::open(path)
                            .await
                            .map_err(|_| Problem::Access)?;
                        let mut data = Vec::new();
                        file.take(limit as u64 + 1)
                            .read_to_end(&mut data)
                            .await
                            .map_err(|_| Problem::Access)?;
                        Ok::<_, Problem>((None, data))
                    }
                    Document::Http(url) => {
                        let (base, response) = self.open(url).await?;
                        Ok((Some(base), bytes(response, limit).await?))
                    }
                }
            })
            .await
            .map_err(|_| Problem::Access)??;
        let body = tokio::task::spawn_blocking(move || decode(data, limit))
            .await
            .map_err(|_| Problem::Format)??;
        Ok((url, body))
    }
}

pub(super) async fn bytes(
    mut response: Response,
    limit: usize,
) -> Result<Vec<u8>> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(Problem::Large);
    }
    let mut data = Vec::new();
    while let Some(chunk) =
        response.chunk().await.map_err(|_| Problem::Access)?
    {
        if data.len() + chunk.len() > limit {
            return Err(Problem::Large);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

// Prefer an explicit byte order mark or declaration. Do not guess a
// character set for a malformed network address.
fn encoding(bytes: &[u8]) -> Result<(&'static encoding_rs::Encoding, usize)> {
    use encoding_rs::{Encoding, UTF_8};
    if let Some((encoding, skip)) = Encoding::for_bom(bytes) {
        return Ok((encoding, skip));
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    let label = if head.starts_with("<?xml") {
        head.split_once("?>")
            .and_then(|(attrs, _)| attrs.split_once("encoding"))
            .and_then(|(_, value)| value.trim_start().strip_prefix('='))
            .and_then(|v| {
                let value = v.trim_start();
                let quote = value
                    .chars()
                    .next()
                    .filter(|q| matches!(*q, '\'' | '"'))?;
                value[1..].split_once(quote).map(|(s, _)| s)
            })
    } else if head.starts_with("#EXTM3U") {
        head.lines()
            .nth(1)
            .and_then(|line| line.strip_prefix("#EXTENC:"))
    } else {
        None
    };
    if let Some(name) = label {
        return Encoding::for_label_no_replacement(name.trim().as_bytes())
            .map(|codec| (codec, 0))
            .ok_or(Problem::Format);
    }
    Ok((UTF_8, 0))
}

pub(super) fn decode(mut data: Vec<u8>, limit: usize) -> Result<String> {
    if data.len() > limit {
        return Err(Problem::Large);
    }
    if data.starts_with(&[0x1f, 0x8b]) {
        let mut inflated = Vec::new();
        MultiGzDecoder::new(&data[..])
            .take(limit as u64 + 1)
            .read_to_end(&mut inflated)
            .map_err(|_| Problem::Format)?;
        if inflated.len() > limit {
            return Err(Problem::Large);
        }
        data = inflated;
    }
    let (codec, skip) = encoding(&data)?;
    if codec == encoding_rs::UTF_8 && skip == 0 {
        return String::from_utf8(data).map_err(|_| Problem::Format);
    }
    let decoded = codec
        .decode_without_bom_handling_and_without_replacement(&data[skip..])
        .ok_or(Problem::Format)?;
    if decoded.len() > limit {
        return Err(Problem::Large);
    }
    Ok(decoded.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn follows_declared_guide_and_playlist_encodings_and_refuses_malformed_text()
     {
        let xml=b"<?xml version=\"1.0\" encoding='ISO-8859-1'?><tv><channel id='one'><display-name>Caf\xe9</display-name></channel></tv>";
        let guide = decode(xml.to_vec(), 4096).unwrap();
        assert!(guide.contains("Café"));
        assert!(super::super::guide::Listings::parse(&guide).is_ok());
        let playlist = b"#EXTM3U\n#EXTENC:windows-1252\n#EXTINF:-1,Jam\x96TV";
        assert!(decode(playlist.to_vec(), 1024).unwrap().contains("Jam–TV"));
        assert_eq!(
            decode(playlist.to_vec(), playlist.len()),
            Err(Problem::Large)
        );
        assert_eq!(
            decode(b"#EXTM3U\na\x80".to_vec(), 1024),
            Err(Problem::Format)
        );
    }

    #[test]
    fn gzip_limits_apply_after_expansion() {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        );
        encoder.write_all(&vec![65; 4096]).unwrap();
        let data = encoder.finish().unwrap();
        assert_eq!(decode(data.clone(), 512), Err(Problem::Large));
        assert_eq!(decode(data, 4096).unwrap().len(), 4096);
    }
}
