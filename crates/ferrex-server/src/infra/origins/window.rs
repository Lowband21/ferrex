//! Lets the converter read a film that an origin has.
//!
//! FFmpeg runs without a network and never learns where a film really is. It
//! may only connect to one port of this machine, where this server reads the
//! film for it. Each film has a name there that nobody can guess, and that is
//! gone with the last one who reads it.

use super::{GetError, Holder, Origins, lock, stream::Passing};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use ferrex_core::database::repositories::origins::taken::RemoteFile;
use ferrex_sources::{
    SourceError,
    provider::{Opened, Part},
    shared::Shared,
};
use ferrex_transcode::{
    input::{Input, Remote},
    inspect::Stamp,
};
use futures_util::{FutureExt, StreamExt, TryStreamExt, stream};
use std::{
    collections::HashMap,
    fmt, io,
    path::PathBuf,
    pin::pin,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{net::TcpListener, runtime::Handle, time::timeout};
use uuid::Uuid;

/// Longest wait for a megabyte. A film that comes more slowly cannot be
/// watched, and a thread of this server waits meanwhile.
const PATIENCE: Duration = Duration::from_secs(60);
/// An origin that has just failed gets another chance each time that somebody
/// wants to watch, and has to take it at once. Nobody waits longer again.
const CHANCE: Duration = Duration::from_secs(5);

/// The port, and what is behind it.
pub(super) struct Window {
    port: u16,
    /// By their names in addresses.
    films: Mutex<HashMap<String, Shared>>,
    /// By who watches them. Another quality of a film goes on with what was
    /// read for the one before.
    watched: Mutex<HashMap<Holder, Weak<Reading>>>,
}

impl fmt::Debug for Window {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Whoever knows a name can read the film.
        f.debug_struct("Window")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Window {
    async fn open() -> io::Result<Arc<Self>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let window = Arc::new(Self {
            port: listener.local_addr()?.port(),
            films: Mutex::default(),
            watched: Mutex::default(),
        });
        let router = Router::new()
            .route("/{name}", get(read))
            .with_state(window.clone());
        tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, router).await {
                tracing::error!(%error, "the converter reaches no source");
            }
        });
        Ok(window)
    }
}

/// A film that the converter reads through the window. The stream of the
/// origin ends with the last clone of what is in it.
pub struct Film {
    /// What this server calls the file. Says nothing about the origin.
    path: PathBuf,
    reading: Arc<Reading>,
    origins: Origins,
    origin: Uuid,
    /// Whether the origin allows one more stream, or this viewer has one.
    has_room: bool,
}

impl Film {
    pub fn input(&self) -> Input {
        Input::remote(self.path.clone(), self.reading.clone())
    }

    /// Whether the origin sends it. That is the first that a converter needs
    /// as well, so nothing is read twice.
    pub async fn ready(&self) -> Result<(), SourceError> {
        let mut parts = pin!(self.reading.shared.read(0, 1));
        let first = async { parts.next().await.transpose().map(drop) };
        if !self.origins.rests(self.origin) {
            return first.await;
        }
        let first = timeout(CHANCE, first).await;
        first.unwrap_or(Err(SourceError::Unreachable))
    }

    /// Whether the origin will probably send it to a player that asks for all
    /// of it by itself. Nobody bothers an origin that has just been well.
    pub async fn expects(&self) -> Result<(), SourceError> {
        if self.origins.rests(self.origin) {
            return self.ready().await;
        }
        match self.has_room {
            true => Ok(()),
            false => Err(SourceError::Busy),
        }
    }

    /// Why the origin sent nothing the last time, if that is so.
    pub fn trouble(&self) -> Option<SourceError> {
        self.reading.shared.trouble()
    }
}

struct Reading {
    shared: Shared,
    window: Arc<Window>,
    name: String,
    runtime: Handle,
}

impl fmt::Debug for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Reading").field(&self.shared).finish()
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        lock(&self.window.films).remove(&self.name);
        lock(&self.window.watched).retain(|_, one| one.strong_count() > 0);
    }
}

impl Remote for Reading {
    fn stamp(&self) -> Stamp {
        // Few origins say since when they have it.
        Stamp {
            size: self.shared.total(),
            modified_ms: 0,
        }
    }

    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let end = offset.saturating_add(buffer.len() as u64);
        let mut parts = pin!(self.shared.read(offset, end));
        let part = async { timeout(PATIENCE, parts.next()).await };
        let part = self.runtime.block_on(part);
        match part.map_err(|_| io::ErrorKind::TimedOut)? {
            Some(Ok(bytes)) => {
                buffer[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Some(Err(error)) => Err(io::Error::other(error)),
            None => Ok(0),
        }
    }

    fn address(&self) -> (u16, &str) {
        (self.window.port, &self.name)
    }

    fn check(&self) -> io::Result<()> {
        self.shared
            .trouble()
            .map_or(Ok(()), |why| Err(io::Error::other(why)))
    }
}

impl Origins {
    /// Lets a converter read a file for `holder`. The origin sends nothing
    /// before somebody reads, and one stream at most after that.
    pub async fn film(
        &self,
        path: PathBuf,
        file: &RemoteFile,
        holder: Holder,
    ) -> Result<Film, GetError> {
        // Somebody who gets nothing has to know why before anything starts.
        let connection = self.get_for(file.origin, &holder).await?;
        let has_room = connection.slots().has_room(&holder);
        let total = self.size_of(file, holder.clone()).await?;
        let total = total.ok_or(SourceError::CannotSeek)?;
        let window = self.0.window.get_or_try_init(Window::open).await;
        let window = window.map_err(|error| GetError::Vault(error.into()))?;
        let known = lock(&window.watched).get(&holder).and_then(Weak::upgrade);
        if let Some(reading) = known
            && reading.shared.total() == total
        {
            return Ok(self.film_of(path, file, reading, has_room));
        }
        let (origins, asked) = (self.clone(), file.clone());
        let watcher = holder.clone();
        let shared = Shared::new(total, move |part| {
            let (origins, file) = (origins.clone(), asked.clone());
            let holder = holder.clone();
            async move {
                let passing = origins.pass(&file, holder, part).await;
                Ok(opened(passing.map_err(reduced)?, part))
            }
            .boxed()
        });
        let name = Uuid::new_v4().simple().to_string();
        lock(&window.films).insert(name.clone(), shared.clone());
        let reading = Arc::new(Reading {
            shared,
            window: window.clone(),
            name,
            runtime: Handle::current(),
        });
        let watched = Arc::downgrade(&reading);
        lock(&window.watched).insert(watcher, watched);
        Ok(self.film_of(path, file, reading, has_room))
    }

    fn film_of(
        &self,
        path: PathBuf,
        file: &RemoteFile,
        reading: Arc<Reading>,
        has_room: bool,
    ) -> Film {
        Film {
            path,
            reading,
            origins: self.clone(),
            origin: file.origin,
            has_room,
        }
    }
}

fn opened(passing: Passing, part: Part) -> Opened {
    // A break on the way was one of the origin, and kept its kind.
    let known = |error: io::Error| {
        let kind = error.get_ref().and_then(|one| one.downcast_ref());
        kind.cloned().unwrap_or(SourceError::Unreachable)
    };
    Opened {
        from: part.from,
        length: None,
        total: passing.total,
        seekable: passing.seekable,
        tag: passing.tag,
        body: passing.body.map_err(known).boxed(),
    }
}

/// Only what went wrong with the origin matters to whoever reads.
fn reduced(error: GetError) -> SourceError {
    match error {
        GetError::Source(error) => error,
        GetError::Unknown => SourceError::Gone,
        GetError::Off | GetError::NotAllowed => SourceError::Ended,
        GetError::NoLogin => SourceError::SignIn,
        GetError::Store(_) | GetError::Vault(_) => {
            tracing::error!(%error, "a source cannot be read");
            SourceError::Unexpected
        }
    }
}

/// Answers the converter, which always asks for a range.
async fn read(
    State(window): State<Arc<Window>>,
    Path(name): Path<String>,
    headers: HeaderMap,
) -> Response {
    let film = lock(&window.films).get(&name).cloned();
    let Some(film) = film else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let range = headers.get(header::RANGE).and_then(|one| one.to_str().ok());
    let total = film.total();
    let Some((from, end)) = range.map_or(Some((0, total)), |one| {
        let (from, to) = one.strip_prefix("bytes=")?.split_once('-')?;
        let end = match to {
            "" => total,
            to => to.parse::<u64>().ok()?.saturating_add(1).min(total),
        };
        Some((from.parse().ok()?, end))
    }) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if from >= end {
        let whole = [(header::CONTENT_RANGE, format!("bytes */{total}"))];
        return (StatusCode::RANGE_NOT_SATISFIABLE, whole).into_response();
    }
    let mut parts = film.read(from, end).boxed();
    // An error is only worth something before the answer begins.
    let first = match parts.next().await {
        Some(Ok(first)) => first,
        _ => return StatusCode::BAD_GATEWAY.into_response(),
    };
    let body = stream::once(async { Ok::<Bytes, SourceError>(first) });
    let range = format!("bytes {from}-{}/{total}", end - 1);
    let answer = [
        (header::CONTENT_RANGE, range),
        (header::CONTENT_LENGTH, (end - from).to_string()),
        (header::ACCEPT_RANGES, "bytes".into()),
    ];
    let body = Body::from_stream(body.chain(parts));
    (StatusCode::PARTIAL_CONTENT, answer, body).into_response()
}
