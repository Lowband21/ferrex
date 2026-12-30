//! Optional poster and backdrop fallback. Only a provider-returned path
//! under the fixed TMDB image service is accepted. Never follow a redirect,
//! send the API key here, or interpret a client-supplied URL.
use super::*;
use ferrex_core::{
    api::types::artwork::ARTWORK_MAX_UPLOAD_BYTES,
    database::repositories::catalog::ProviderPicture,
    domain::scan::actors::provider::evidence::Title,
};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

static DOWNLOADS: Semaphore = Semaphore::const_new(2);
const BASE: &str = "https://image.tmdb.org/t/p";

#[derive(Clone)]
pub(super) struct Pictures {
    client: Client,
    scan: Option<i64>,
    repo: PostgresCatalogRepository,
    base: std::sync::Arc<str>,
}

#[derive(Clone, Default)]
pub(super) struct Pair {
    cover: Option<String>,
    backdrop: Option<String>,
}

impl Pair {
    pub(super) fn apply(&self, description: &mut VideoDescription) {
        description.cover.clone_from(&self.cover);
        description.backdrop.clone_from(&self.backdrop);
    }
}

impl Pictures {
    pub(super) fn new(repo: &PostgresCatalogRepository) -> Option<Self> {
        Some(Self {
            repo: repo.clone(),
            client: client().ok()?,
            base: BASE.into(),
            scan: None,
        })
    }
    #[cfg(test)]
    pub(super) fn test(repo: PostgresCatalogRepository, url: &str) -> Self {
        assert!(url.starts_with("http://127.0.0.1:"));
        Self {
            repo,
            client: client().unwrap(),
            base: url.into(),
            scan: None,
        }
    }

    pub(super) fn scanning(mut self, revision: i64) -> Self {
        self.scan = Some(revision);
        self
    }

    pub(super) async fn lookup(
        &self,
        library: LibraryId,
        movie: bool,
        title: &Title,
    ) -> Pair {
        let fetch = async |slot, path: Option<&str>| {
            let path = path?;
            tokio::time::timeout(
                Duration::from_secs(4),
                self.image(library, movie, title.tmdb_id, slot, path),
            )
            .await
            .ok()
            .flatten()
        };
        let (cover, backdrop) = tokio::join!(
            fetch(ArtSlot::Cover, title.poster_path.as_deref()),
            fetch(ArtSlot::Backdrop, title.backdrop_path.as_deref())
        );
        Pair { cover, backdrop }
    }

    async fn image(
        &self,
        library: LibraryId,
        movie: bool,
        id: u64,
        slot: ArtSlot,
        path: &str,
    ) -> Option<String> {
        let (stem, suffix) = path.strip_prefix('/')?.rsplit_once('.')?;
        if stem.is_empty()
            || stem.len() > 96
            || !stem
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !matches!(suffix, "jpg" | "jpeg" | "png" | "webp")
        {
            return None;
        }
        let size = match slot {
            ArtSlot::Cover => "w500",
            ArtSlot::Backdrop => "w780",
            ArtSlot::Thumbnail => return None,
        };
        let url = format!("{}/{size}{path}", self.base);
        let key = format!("{:x}", Sha256::digest(url.as_bytes()));
        let art = ProviderPicture {
            library,
            movie,
            id,
            slot,
            key,
        };
        if let Some(found) =
            self.repo.cached_provider_picture(&art).await.ok()?
        {
            return Some(found);
        }
        let _permit = DOWNLOADS.acquire().await.ok()?;
        if !self
            .repo
            .provider_request_allowed(library, self.scan, true)
            .await
            .ok()?
        {
            return None;
        }
        let mut answer = self.client.get(url).send().await.ok()?;
        if answer.status() != reqwest::StatusCode::OK
            || answer
                .content_length()
                .is_some_and(|n| n > ARTWORK_MAX_UPLOAD_BYTES as u64)
        {
            return None;
        }
        let mut bytes = vec![];
        while let Some(part) = answer.chunk().await.ok()? {
            if bytes.len().saturating_add(part.len()) > ARTWORK_MAX_UPLOAD_BYTES
            {
                return None;
            }
            bytes.extend_from_slice(&part);
        }
        self.repo.stage_provider_picture(&art, bytes).await.ok()
    }
}
