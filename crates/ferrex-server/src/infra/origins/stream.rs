//! Passes a file that an origin has on to a player.
//!
//! A player asks this server and nobody else. It never learns where a file
//! really is. When the connection to the origin breaks, this server goes on
//! where it broke, and the player does not notice.

use super::{Connection, GetError, Holder, Origins};
use axum::body::Bytes;
use ferrex_core::database::repositories::origins::taken::{self, RemoteFile};
use ferrex_sources::{
    SourceError,
    provider::{Item, ItemKind, Opened, Part},
    slots::Slot,
};
use futures_util::{StreamExt, stream::BoxStream};
use std::{fmt, io, sync::Arc, time::Duration};
use tokio::{
    sync::mpsc,
    time::{sleep, timeout},
};
use tracing::{debug, info, warn};

/// Parts of a body that wait for a slow player, and how large one is at most.
/// What is in memory still plays after the origin has ended the stream.
const AHEAD: usize = 64;
const PIECE: usize = 64 * 1024;
/// How often to go on after a break without a single byte in between.
const TRIES: u32 = 3;
/// An origin can take a moment to notice that a stream has ended.
const BUSY_TRIES: u32 = 4;
/// Somebody who does not read for so long need not know why it ended.
const HEARS: Duration = Duration::from_secs(60);

/// A part of a remote file on its way to a player.
pub struct Passing {
    /// Size of the whole file, if the origin says so.
    pub total: Option<u64>,
    /// Whether the origin can start in the middle.
    pub seekable: bool,
    /// What the origin calls this version of the file, if it says.
    pub tag: Option<String>,
    /// The bytes. The stream of the origin is free once this is dropped.
    pub body: BoxStream<'static, io::Result<Bytes>>,
}

impl fmt::Debug for Passing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Passing")
            .field("total", &self.total)
            .field("seekable", &self.seekable)
            .finish_non_exhaustive()
    }
}

fn item(file: &RemoteFile, viewer: Option<String>) -> Item {
    Item {
        key: file.key.clone(),
        kind: match file.is_episode {
            true => ItemKind::Episode,
            false => ItemKind::Film,
        },
        container: file.container.clone(),
        viewer,
    }
}

impl Origins {
    /// Opens a part of a file for `holder`. It takes one of the streams that
    /// the origin allows.
    pub async fn pass(
        &self,
        file: &RemoteFile,
        holder: Holder,
        part: Part,
    ) -> Result<Passing, GetError> {
        let connection = self.get_for(file.origin, &holder).await?;
        // Somebody who only looks at the size watches nothing.
        let viewer = match &holder {
            Holder::Viewer { user, .. } => {
                let vault = self.vault();
                Some(vault.alias(file.origin, *user).map_err(GetError::Vault)?)
            }
            Holder::Shared(_) => None,
        };
        let item = item(file, viewer);
        let slot = connection.slots().take(holder).await?;
        let opened = match open(&connection, &item, part).await {
            Ok(opened) => {
                self.sends(file.origin).await?;
                opened
            }
            Err(error) => {
                self.note(file.origin, Err(&error)).await?;
                return Err(error.into());
            }
        };
        if let Some(total) = opened.total
            && file.size != Some(total)
        {
            taken::found_size(self.pool(), file.id, total).await?;
        }
        let (total, seekable) = (opened.total, opened.seekable);
        let tag = opened.tag.clone();
        let (parts, body) = mpsc::channel(AHEAD);
        let pump = Pump {
            origins: self.clone(),
            connection,
            file: file.clone(),
            item,
            part,
            total,
            tag: opened.tag.clone(),
            slot,
            parts,
        };
        // On its own, because nobody polls the body of a player that pauses,
        // and it still has to make room for others.
        tokio::spawn(pump.run(opened));
        let body = futures_util::stream::unfold(body, async |mut body| {
            Some((body.recv().await?, body))
        });
        Ok(Passing {
            total,
            seekable,
            tag,
            body: body.boxed(),
        })
    }

    /// How large a file is, without reading any of it.
    pub async fn size_of(
        &self,
        file: &RemoteFile,
        holder: Holder,
    ) -> Result<Option<u64>, GetError> {
        if file.size.is_some() {
            return Ok(file.size);
        }
        let first = Part {
            from: 0,
            to: Some(0),
        };
        Ok(self.pass(file, holder, first).await?.total)
    }
}

/// Opens a part. An origin that has just seen the last stream end can still
/// count it.
async fn open(
    connection: &Connection,
    item: &Item,
    part: Part,
) -> Result<Opened, SourceError> {
    let mut tries = 0;
    loop {
        tries += 1;
        let opened = connection.provider().open(item, part).await;
        match opened {
            Err(SourceError::Busy) if tries < BUSY_TRIES => {
                sleep(Duration::from_millis(300) * tries).await;
            }
            done => return done,
        }
    }
}

struct Pump {
    origins: Origins,
    connection: Arc<Connection>,
    file: RemoteFile,
    item: Item,
    part: Part,
    total: Option<u64>,
    tag: Option<String>,
    slot: Slot<Holder>,
    parts: mpsc::Sender<io::Result<Bytes>>,
}

impl Pump {
    async fn run(self, opened: Opened) {
        let sent = tokio::select! {
            biased;
            // The player is gone.
            () = self.parts.closed() => None,
            () = self.slot.ends() => Some(Err(SourceError::Replaced)),
            () = self.connection.ends() => Some(Err(SourceError::Ended)),
            sent = self.pump(opened) => {
                if let Err(error) = &sent {
                    self.remember(error).await;
                }
                Some(sent)
            }
        };
        let Self {
            file, slot, parts, ..
        } = self;
        // Others can have it while this one still hears why.
        drop(slot);
        if let Some(Err(error)) = sent {
            info!(file = %file.id, origin = %file.origin,
                reason = error.code(), "a stream of a source broke off");
            let error = parts.send(Err(io::Error::other(error)));
            let _ = timeout(HEARS, error).await;
        }
    }

    /// Whoever asks for the title again right away hears why it stopped.
    async fn remember(&self, error: &SourceError) {
        let noted = self.origins.note(self.file.origin, Err(error)).await;
        if let Err(error) = noted {
            warn!(origin = %self.file.origin, %error, "nobody noted a break");
        }
    }

    async fn pump(&self, opened: Opened) -> Result<(), SourceError> {
        let mut at = self.part.from;
        let end = match (self.part.to, self.total) {
            (Some(to), Some(total)) => Some(total.min(to.saturating_add(1))),
            (Some(to), None) => to.checked_add(1),
            (None, total) => total,
        };
        let is_done = |at: u64| end.is_some_and(|end| at >= end);
        let (mut body, mut tries) = (opened.body, 0);
        let seekable = opened.seekable;
        loop {
            let broken = loop {
                match body.next().await {
                    Some(Ok(mut bytes)) => {
                        // More than was asked for is not part of the answer.
                        let left = end.map_or(u64::MAX, |end| end - at);
                        let left = usize::try_from(left);
                        bytes.truncate(left.unwrap_or(usize::MAX));
                        at += bytes.len() as u64;
                        tries = 0;
                        while !bytes.is_empty() {
                            let piece = bytes.split_to(bytes.len().min(PIECE));
                            if self.parts.send(Ok(piece)).await.is_err() {
                                return Ok(());
                            }
                        }
                        if is_done(at) {
                            return Ok(());
                        }
                    }
                    Some(Err(error)) => break error,
                    // Without a size, this is what an end looks like.
                    None if end.is_none() => return Ok(()),
                    None => break SourceError::Unreachable,
                }
            };
            // The origin must see this one end before the next one begins.
            drop(body);
            if !seekable || !broken.passes() {
                return Err(broken);
            }
            body = loop {
                if tries >= TRIES {
                    return Err(broken);
                }
                tries += 1;
                sleep(Duration::from_millis(250) * tries).await;
                let rest = Part {
                    from: at,
                    to: self.part.to,
                };
                match open(&self.connection, &self.item, rest).await {
                    // Parts of two files would make neither.
                    Ok(next)
                        if next.total != self.total || next.tag != self.tag =>
                    {
                        return Err(SourceError::Gone);
                    }
                    Ok(next) => {
                        debug!(file = %self.file.id, at, "went on after a break");
                        break next.body;
                    }
                    Err(error) if !error.passes() => return Err(error),
                    Err(_) => {}
                }
            };
        }
    }
}
