//! Pictures of titles that somebody can choose.
//!
//! Consoles never ask TMDB themselves, so that it does not learn who looks at
//! what. The server gets each picture once and keeps it for a while.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use axum::body::Bytes;
use ferrex_console::review::ART;
use tokio::{fs, io::AsyncWriteExt};
use tracing::{debug, warn};
use uuid::Uuid;

const TMDB: &str = "https://image.tmdb.org/t/p";
/// The widths that consoles need, for posters, for many of them at once and
/// for wide pictures.
pub const POSTER: &str = "w342";
pub const SMALL: &str = "w185";
pub const WIDE: &str = "w780";
/// A picture of this width never comes near it.
const LARGEST: usize = 4 << 20;
/// Whoever chooses a title does so within days.
const KEPT: Duration = Duration::from_secs(30 * 86_400);

/// Where a picture that TMDB knows by this path is on this server.
pub fn address(size: &str, path: &str) -> Option<String> {
    let name = path.trim_start_matches('/');
    is_picture(name)
        .then(|| ART.replace("{size}", size).replace("{name}", name))
}

/// Only names like `8Y43POKjjKDGI9MH89NW0NAzzp8.jpg`.
fn is_picture(name: &str) -> bool {
    let Some((name, kind)) = name.split_once('.') else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|one| one.is_ascii_alphanumeric())
        && matches!(kind, "jpg" | "png")
}

/// The type of a picture by its name.
pub fn kind(name: &str) -> &'static str {
    if name.ends_with(".png") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

/// A picture, from the `cache` or from TMDB. Without one, there is none.
pub async fn picture(cache: &Path, size: &str, name: &str) -> Option<Bytes> {
    if !matches!(size, POSTER | SMALL | WIDE) || !is_picture(name) {
        return None;
    }
    let folder = cache.join(size);
    let path = folder.join(name);
    if let Ok(known) = fs::read(&path).await {
        return Some(known.into());
    }
    let picture = match fetch(&format!("{TMDB}/{size}/{name}")).await {
        Ok(picture) => picture,
        Err(error) => {
            debug!(name, %error, "a picture was not fetched");
            return None;
        }
    };
    if let Err(error) = keep(&folder, path, &picture).await {
        warn!(name, %error, "a picture was not kept");
    }
    forget_old(&folder).await;
    Some(picture)
}

async fn fetch(address: &str) -> anyhow::Result<Bytes> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let answer = client.get(address).send().await?;
    let mut answer = answer.error_for_status()?;
    let mut picture = Vec::new();
    while let Some(part) = answer.chunk().await? {
        picture.extend_from_slice(&part);
        anyhow::ensure!(picture.len() <= LARGEST, "it is too large");
    }
    Ok(picture.into())
}

/// Nobody can read half of it.
pub async fn keep(
    folder: &Path,
    path: PathBuf,
    picture: &[u8],
) -> std::io::Result<()> {
    fs::create_dir_all(folder).await?;
    let new = folder.join(format!("{}.new", Uuid::now_v7()));
    let mut file = fs::File::create(&new).await?;
    file.write_all(picture).await?;
    file.flush().await?;
    fs::rename(new, path).await
}

pub async fn forget_old(folder: &Path) {
    let Ok(mut all) = fs::read_dir(folder).await else {
        return;
    };
    let now = SystemTime::now();
    while let Ok(Some(one)) = all.next_entry().await {
        let Ok(about) = one.metadata().await else {
            continue;
        };
        let age = about.modified().ok();
        let age = age.and_then(|at| now.duration_since(at).ok());
        if age.is_some_and(|age| age > KEPT) {
            let _ = fs::remove_file(one.path()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_pictures_have_an_address() {
        let name = "8Y43POKjjKDGI9MH89NW0NAzzp8.jpg";
        assert_eq!(
            address(POSTER, &format!("/{name}")).as_deref(),
            Some(
                "/api/v1/admin/review/art/w342/\
                 8Y43POKjjKDGI9MH89NW0NAzzp8.jpg"
            )
        );
        for odd in [
            "",
            "/..",
            "/a/b.jpg",
            "/../a.jpg",
            "/a.jpg.png",
            "/a.svg",
            "/%2e%2e.jpg",
        ] {
            assert_eq!(address(POSTER, odd), None, "{odd}");
        }

        let cache = tempfile::tempdir().unwrap();
        let folder = cache.path().join("w342");
        keep(&folder, folder.join(name), b"picture").await.unwrap();
        let known = picture(cache.path(), POSTER, name).await;
        assert_eq!(known.as_deref(), Some(b"picture".as_slice()));
        assert_eq!(picture(cache.path(), "original", name).await, None);
        assert_eq!(picture(cache.path(), POSTER, "../a.jpg").await, None);
    }
}
