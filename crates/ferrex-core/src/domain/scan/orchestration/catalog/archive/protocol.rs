//! A single, fixed CAA thumbnail endpoint. Never follow a Location through
//! the HTTP stack, carry credentials between hosts or accept a supplied URL.
use reqwest::{Client, StatusCode, header};
use std::time::Duration;
use uuid::Uuid;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const CONTACT: &str = concat!(
    "Ferrex/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/Lowband21/ferrex )"
);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Missing,
    Invalid,
    Unavailable(i32),
    Superseded,
}

pub(super) enum Reply {
    Redirect(String),
    Jpeg(Vec<u8>),
}

#[async_trait::async_trait]
pub(super) trait Transport: Send + Sync + std::fmt::Debug {
    async fn fetch(&self, url: &str) -> Result<Reply, Failure>;
}

pub(super) fn client() -> Option<Client> {
    Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .referer(false)
        .user_agent(CONTACT)
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(7))
        .build()
        .ok()
}

fn retry_after(headers: &header::HeaderMap) -> i32 {
    let wait = headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|text| {
            text.parse::<i64>().ok().or_else(|| {
                let when = chrono::DateTime::parse_from_rfc2822(text).ok()?;
                Some(when.timestamp() - chrono::Utc::now().timestamp())
            })
        });
    wait.unwrap_or(900).clamp(900, 86400) as i32
}

#[async_trait::async_trait]
impl Transport for Client {
    async fn fetch(&self, url: &str) -> Result<Reply, Failure> {
        let offline = |_| Failure::Unavailable(900);
        let mut response = self
            .get(url)
            .header(header::ACCEPT, "image/jpeg")
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(offline)?;
        let headers = response.headers();
        match response.status() {
            StatusCode::NOT_FOUND => return Err(Failure::Missing),
            StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT => {
                let mut values = headers.get_all(header::LOCATION).iter();
                let to = values
                    .next()
                    .and_then(|v| v.to_str().ok())
                    .ok_or(Failure::Invalid)?;
                if values.next().is_some() || to.len() > 512 {
                    return Err(Failure::Invalid);
                }
                return Ok(Reply::Redirect(to.to_owned()));
            }
            StatusCode::OK => {}
            _ => return Err(Failure::Unavailable(retry_after(headers))),
        }
        if !valid_headers(headers, response.content_length()) {
            return Err(Failure::Invalid);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(offline)? {
            if chunk.len() > MAX_BYTES - bytes.len() {
                return Err(Failure::Invalid);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Reply::Jpeg(bytes))
    }
}

fn valid_headers(headers: &header::HeaderMap, length: Option<u64>) -> bool {
    let mut types = headers.get_all(header::CONTENT_TYPE).iter();
    let mime = types
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next());
    mime.is_some_and(|t| t.trim().eq_ignore_ascii_case("image/jpeg"))
        && types.next().is_none()
        && !headers.contains_key(header::CONTENT_ENCODING)
        && length.is_none_or(|n| n > 0 && n <= MAX_BYTES as u64)
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit())
}

fn storage_node(host: &str) -> bool {
    // Internet Archive's numbered download servers, never an arbitrary
    // subdomain (the Archive also hosts user-controlled material).
    let Some(node) = host
        .strip_suffix(".us.archive.org")
        .or_else(|| host.strip_suffix(".ca.archive.org"))
    else {
        return false;
    };
    node.strip_prefix("ia")
        .or_else(|| node.strip_prefix("dn"))
        .is_some_and(|n| (4..=8).contains(&n.len()) && digits(n))
}

/// Match the entire raw Location before parsing. No userinfo, ports,
/// escaping, query strings, fragments, dot segments or cross-release hops.
pub(super) fn redirect(url: &str, release: Uuid) -> Option<&str> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let path = match host {
        "archive.org" => path.strip_prefix("download/")?,
        "s3.us.archive.org" => path,
        _ if storage_node(host) => {
            let (volume, path) = path.split_once("/items/")?;
            if volume.len() > 3 || !digits(volume) {
                return None;
            }
            path
        }
        _ => return None,
    };
    let file = path.strip_prefix(&format!("mbid-{release}/mbid-{release}-"))?;
    // CAA advertises the -500.jpg endpoint. Internet Archive can
    // redirect that derivative to its stored _thumb500.jpg name.
    // Both paths must still resolve to the same numeric image ID.
    let image_id = file
        .strip_suffix("_thumb500.jpg")
        .or_else(|| file.strip_suffix("-500.jpg"))?;
    (image_id.len() <= 20 && digits(image_id)).then_some(image_id)
}

pub(super) async fn normalize(
    bytes: Vec<u8>,
) -> Result<(Vec<u8>, u32, u32), Failure> {
    if bytes.len() > MAX_BYTES
        || !bytes.starts_with(&[0xff, 0xd8, 0xff])
        || !bytes.ends_with(&[0xff, 0xd9])
    {
        return Err(Failure::Invalid);
    }
    tokio::task::spawn_blocking(move || {
        let (width, height) = image::ImageReader::with_format(
            std::io::Cursor::new(&bytes),
            image::ImageFormat::Jpeg,
        )
        .into_dimensions()
        .map_err(|_| Failure::Invalid)?;
        if width > 500 || height > 500 {
            return Err(Failure::Invalid);
        }
        crate::infra::media::artwork::normalize_artwork(&bytes)
            .map_err(|_| Failure::Invalid)
    })
    .await
    .map_err(|_| Failure::Invalid)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_ambiguous_headers_and_respect_backoff() {
        let mut headers = header::HeaderMap::new();
        assert!(!valid_headers(&headers, None));
        headers.insert(header::CONTENT_TYPE, "image/jpeg".parse().unwrap());
        assert!(valid_headers(&headers, None));
        assert!(!valid_headers(&headers, Some(MAX_BYTES as u64 + 1)));
        headers.append(header::CONTENT_TYPE, "text/html".parse().unwrap());
        assert!(!valid_headers(&headers, None));
        headers.insert(header::CONTENT_TYPE, "image/jpeg".parse().unwrap());
        headers.insert(header::CONTENT_ENCODING, "gzip".parse().unwrap());
        assert!(!valid_headers(&headers, Some(12)));
        headers.insert(header::RETRY_AFTER, "1800".parse().unwrap());
        assert_eq!(retry_after(&headers), 1800);
    }
}
