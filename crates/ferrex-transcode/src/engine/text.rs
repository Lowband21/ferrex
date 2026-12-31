//! Subtitles that travel as text, cut into the same pieces as the picture.

use super::{command::HEAD_START_MS, grid::Grid, track::Film};
use crate::subtitles::Words;
use bytes::Bytes;
use ferrex_model::playback::{facts::Label, plan::SubtitleChoice};
use std::{io, sync::Arc};
use tokio::{sync::OnceCell, task::spawn_blocking};

/// One subtitle track of a stream.
#[derive(Debug)]
pub(super) struct Text {
    pub label: Label,
    choice: SubtitleChoice,
    film: Arc<Film>,
    words: OnceCell<Arc<Words>>,
}

impl Text {
    /// `None` for a track that the film no longer has.
    pub fn new(film: &Arc<Film>, choice: &SubtitleChoice) -> Option<Self> {
        let label = match choice {
            SubtitleChoice::Off => None,
            SubtitleChoice::Track(index) => {
                let mut tracks = film.facts.subtitles.iter();
                let track = tracks.find(|one| one.index == *index);
                track.map(|one| &one.label)
            }
            SubtitleChoice::File(name) => {
                let file = film.files.iter().find(|one| one.name == *name);
                file.map(|one| &one.label)
            }
        };
        Some(Self {
            label: label?.clone(),
            choice: choice.clone(),
            film: Arc::clone(film),
            words: OnceCell::new(),
        })
    }

    /// What is said during piece `n`. A film goes on without its subtitles
    /// where they cannot be read.
    pub async fn piece(&self, grid: &Grid, n: usize) -> Bytes {
        let end = match n + 1 {
            next if next < grid.len() => grid.start_ms(next),
            _ => u64::MAX,
        };
        let span = grid.start_ms(n)..end;
        let read = async {
            let words = self.words.get_or_try_init(|| self.open()).await?;
            let words = Arc::clone(words);
            let read = move || words.piece(span, HEAD_START_MS);
            spawn_blocking(read).await.map_err(io::Error::other)?
        };
        let text = read.await.unwrap_or_else(|error| {
            tracing::warn!(film = %self.film.input.path().display(),
                track = ?self.choice, %error, "subtitles were not read");
            "WEBVTT\n".to_owned()
        });
        text.into()
    }

    async fn open(&self) -> io::Result<Arc<Words>> {
        let film = Arc::clone(&self.film);
        let choice = self.choice.clone();
        let open =
            move || Words::open(&film.input, &film.facts, &film.files, &choice);
        let words = spawn_blocking(open).await.map_err(io::Error::other)?;
        words.map(Arc::new)
    }
}
