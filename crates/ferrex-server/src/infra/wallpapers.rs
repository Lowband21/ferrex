//! Paints what is behind the pages on phones and televisions.
//!
//! The desktop app paints its wallpaper by itself. The other apps get a
//! finished picture in the colors of the account.

use anyhow::{Context, Result};
use axum::body::Bytes;
use ferrex_design::{
    look::Look,
    wallpaper::{HIGH, PAINTED, Paintings, Wallpaper},
};
use image::{
    ExtendedColorType, ImageEncoder, ImageFormat,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
};
use tokio::{sync::Mutex as Turn, task::spawn_blocking};
use uuid::Uuid;

/// So many pictures stay in memory. Each has one or two MiB.
const KEPT: usize = 8;

/// Somebody in front has it, and all others wait until they give it back.
type Place = Arc<Turn<()>>;

/// Paints one picture after the other, and keeps the latest ones.
#[derive(Debug, Clone, Default)]
pub struct Painter {
    /// Each one with its name, the latest one at the end.
    kept: Arc<Mutex<VecDeque<(String, Bytes)>>>,
    /// Every account has one place in the line. Its other requests stand
    /// behind that place, so nobody can fill the line with theirs.
    places: Arc<Mutex<HashMap<Uuid, Place>>>,
    turn: Place,
}

impl Painter {
    /// The picture that goes with the look of an account, as a PNG file.
    pub async fn picture(&self, account: Uuid, look: Look) -> Result<Bytes> {
        let paint = move || paint(&look);
        self.kept_or_new(account, look.picture(), paint).await
    }

    /// Whoever goes away before it is their turn leaves the line.
    async fn kept_or_new(
        &self,
        account: Uuid,
        name: String,
        paint: impl FnOnce() -> Result<Bytes> + Send + 'static,
    ) -> Result<Bytes> {
        if let Some(picture) = self.kept(&name) {
            return Ok(picture);
        }
        let place = self.place(account);
        let _place = place.lock().await;
        let turn = Arc::clone(&self.turn).lock_owned().await;
        // Another app of the account may have waited for the same one.
        if let Some(picture) = self.kept(&name) {
            return Ok(picture);
        }
        let painter = self.clone();
        // It goes on when nobody waits any more, and is there the next time.
        spawn_blocking(move || {
            let _turn = turn;
            let picture = paint()?;
            painter.keep(name, picture.clone());
            Ok(picture)
        })
        .await?
    }

    fn place(&self, account: Uuid) -> Place {
        let mut places =
            self.places.lock().unwrap_or_else(PoisonError::into_inner);
        places.retain(|_, place| Arc::strong_count(place) > 1);
        Arc::clone(places.entry(account).or_default())
    }

    fn kept(&self, name: &str) -> Option<Bytes> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let at = kept.iter().position(|(other, _)| other == name)?;
        let latest = kept.remove(at)?;
        let picture = latest.1.clone();
        kept.push_back(latest);
        Some(picture)
    }

    fn keep(&self, name: String, picture: Bytes) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() == KEPT {
            kept.pop_front();
        }
        kept.push_back((name, picture));
    }
}

fn paint(look: &Look) -> Result<Bytes> {
    let read = |file: &[u8]| -> Result<Vec<u8>> {
        let format = ImageFormat::Jpeg;
        let painting = image::load_from_memory_with_format(file, format)?;
        Ok(painting.into_luma8().into_raw())
    };
    let [first, second, third] = PAINTED.map(read);
    let paintings = Paintings::new([first?, second?, third?])
        .context("a painting has another size")?;
    let wallpaper = Wallpaper::new(look.wallpaper, &paintings, HIGH);
    let points = wallpaper.painted(&look.palette(), look.share());
    let mut file = Vec::new();
    // With this grain, a filter takes longer and saves nothing.
    PngEncoder::new_with_quality(
        &mut file,
        CompressionType::Default,
        FilterType::NoFilter,
    )
    .write_image(
        &points,
        wallpaper.wide() as u32,
        wallpaper.high() as u32,
        ExtendedColorType::Rgb8,
    )?;
    Ok(file.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_picture_is_painted_only_once() {
        let painter = Painter::default();
        let look = Look {
            wallpaper: 3,
            ..Look::default()
        };
        let account = Uuid::new_v4();
        let picture = |account| painter.picture(account, look);
        let both = tokio::join!(picture(account), picture(account));
        let (first, again) = (both.0.unwrap(), both.1.unwrap());
        assert!(!first.is_empty());
        // It is the same memory, also for somebody else.
        assert_eq!(first.as_ptr(), again.as_ptr());
        let other = picture(Uuid::new_v4()).await.unwrap();
        assert_eq!(first.as_ptr(), other.as_ptr());
    }

    #[tokio::test]
    async fn nobody_holds_up_the_others() {
        let painter = Painter::default();
        let painted = Arc::new(Mutex::new(Vec::new()));
        let ask = |account: Uuid, name: &str| {
            let (painter, painted) = (painter.clone(), Arc::clone(&painted));
            let (name, noted) = (name.to_owned(), name.to_owned());
            let paint = move || {
                painted.lock().unwrap().push(noted);
                Ok(Bytes::new())
            };
            tokio::spawn(async move {
                painter.kept_or_new(account, name, paint).await.unwrap()
            })
        };
        let everybody_waits = async || {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
        };
        let [one, other] = [Uuid::new_v4(), Uuid::new_v4()];
        ask(one, "finished").await.unwrap();
        let busy = Arc::clone(&painter.turn).lock_owned().await;
        // This needs no painter any more.
        ask(other, "finished").await.unwrap();
        let mut many: Vec<_> =
            ["a", "b", "c", "gone"].map(|name| ask(one, name)).into();
        everybody_waits().await;
        let theirs = ask(other, "theirs");
        everybody_waits().await;
        many.pop().unwrap().abort();
        drop(busy);
        for asked in many.into_iter().chain([theirs]) {
            asked.await.unwrap();
        }
        let painted = painted.lock().unwrap().clone();
        assert_eq!(painted, ["finished", "a", "theirs", "b", "c"]);
    }
}
