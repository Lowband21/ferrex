//! Optional subtitles of one already opened part. Only a verified lease
//! starts a request, and only an unchanged grant may consume the result.
use super::*;
use ferrex_core::api::types::catalog::LEASE_HEADER;
use futures_util::{StreamExt, stream};

#[derive(serde::Deserialize)]
struct Offer {
    id: String,
    format: String,
    title: Option<String>,
    language: Option<String>,
    #[serde(default, rename = "default")]
    preferred: bool,
    #[serde(default)]
    forced: bool,
    #[serde(default)]
    hearing_impaired: bool,
    #[serde(default)]
    commentary: bool,
}

/// Shared with the encrypted copy so the label does not change offline.
pub type CatalogTextFile = offline::CatalogSavedSubtitle;

impl Offer {
    fn valid(&self) -> bool {
        self.id.len() == 64
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && matches!(self.format.as_str(), "srt" | "ass" | "ssa" | "vtt")
            && self.title.as_deref().is_none_or(|s| {
                s.len() <= 180 && !s.chars().any(char::is_control)
            })
            && self.language.as_deref().is_none_or(|s| {
                s.len() <= 32
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    }
}

impl CatalogConnection {
    async fn text(
        &self,
        plan: &OpenedCatalogItem,
        part: &str,
        offer: Option<&Offer>,
    ) -> Option<Vec<u8>> {
        let grant = self.grant().ok()?;
        let resource = plan.resource(&grant, part, now().unix_ms).ok()?;
        let route = format!("{}/subtitles", resource.path);
        let (path, limit, content, seconds) = match offer {
            Some(file) if file.valid() => (
                format!("{}/{}", route, file.id),
                4 * 1024 * 1024,
                "text/plain; charset=utf-8",
                8,
            ),
            Some(_) => return None,
            None => (route, 64 * 1024, "application/json", 4),
        };
        let mut response = self
            .client
            .catalog_get(&self.lineage, &path)
            .await
            .ok()?
            .header(VERSION_HEADER, VERSION)
            .header(LEASE_HEADER, resource.lease_value)
            .header("Accept-Encoding", "identity")
            .timeout(std::time::Duration::from_secs(seconds))
            .send()
            .await
            .ok()?;
        let h = response.headers();
        if response.status() != reqwest::StatusCode::OK
            || !compatible(h)
            || h.get("Content-Type")? != content
            || h.get_all("Content-Type").iter().count() != 1
            || h.get_all("Content-Encoding")
                .iter()
                .any(|v| v != "identity")
            || response
                .content_length()
                .is_some_and(|bytes| bytes > limit as u64)
        {
            return None;
        }
        let mut data = Vec::new();
        while let Some(piece) = response.chunk().await.ok()? {
            if data.len() + piece.len() > limit {
                return None;
            }
            data.extend_from_slice(&piece);
        }
        (self.grant().ok()? == grant
            && now().unix_ms < resource.expires_ms
            && !data.is_empty())
        .then_some(data)
    }

    /// Asynchronous and bounded separately from the active stream. A missing
    /// or malformed companion does not make the video unavailable.
    pub async fn subtitle_files(
        &self,
        plan: &OpenedCatalogItem,
        part: &str,
    ) -> Vec<CatalogTextFile> {
        let Some(list) = self.text(plan, part, None).await else {
            return vec![];
        };
        let Ok(files) = serde_json::from_slice::<Vec<Offer>>(&list) else {
            return vec![];
        };
        if files.len() > 24 {
            return vec![];
        }
        let mut result = Vec::new();
        let mut left = 24 * 1024 * 1024;
        let mut seen = std::collections::HashSet::new();
        let mut loading = stream::iter(
            files
                .into_iter()
                .filter(|item| item.valid() && seen.insert(item.id.clone())),
        )
        .map(|item| async move {
            let data = self.text(plan, part, Some(&item)).await?;
            Some(CatalogTextFile {
                id: item.id,
                format: item.format,
                language: item.language,
                title: item.title,
                preferred: item.preferred,
                forced: item.forced,
                commentary: item.commentary,
                sdh: item.hearing_impaired,
                contents: String::from_utf8(data).ok()?,
            })
        })
        .buffered(2);
        while let Some(choice) = loading.next().await {
            let Some(track) = choice else {
                continue;
            };
            if track.contents.len() > left {
                break;
            }
            left -= track.contents.len();
            result.push(track);
        }
        result
    }
}
