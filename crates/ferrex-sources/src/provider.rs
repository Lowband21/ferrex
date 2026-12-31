//! What Ferrex needs from an origin, whatever its kind.
//!
//! A new kind of provider implements [`Provider`] and nothing else. How titles
//! are matched, taken in, chosen and played does not depend on the kind.

use crate::{
    error::SourceError,
    offer::{Account, Claims, Offer, Release, Section},
};
use async_trait::async_trait;
use bytes::Bytes;
use futures_util::stream::BoxStream;
use std::fmt;

/// A system with films and series that somebody else runs.
#[async_trait]
pub trait Provider: fmt::Debug + Send + Sync {
    /// Signs in, and says what the login may do.
    async fn account(&self) -> Result<Account, SourceError>;

    /// The parts of the catalogue that an administrator can choose from.
    async fn sections(&self) -> Result<Vec<Section>, SourceError>;

    /// What one section lists, as it arrives. A catalogue can hold hundreds
    /// of thousands of titles, so nobody has all of it in memory. Dropping the
    /// stream ends the request.
    fn list<'a>(&'a self, section: &Section) -> Offers<'a>;

    /// The episodes of one series, by its key. Costs the origin a request of
    /// its own, so ask only for a series that somebody wants.
    async fn episodes(&self, series: &str) -> Result<Vec<Offer>, SourceError>;

    /// More about one film, by its key. Costs a request of its own too.
    async fn details(&self, film: &str) -> Result<Details, SourceError>;

    /// Opens a part of a title. It takes one of the streams that the login
    /// allows until the body is dropped.
    async fn open(
        &self,
        item: &Item,
        part: Part,
    ) -> Result<Opened, SourceError>;
}

/// Batches of a section.
pub type Offers<'a> = BoxStream<'a, Result<Batch, SourceError>>;

/// Some titles of a section.
#[derive(Debug, Default)]
pub struct Batch {
    /// In the origin's order.
    pub offers: Vec<Offer>,
    /// Entries that made no sense. They cost nobody the rest of the list.
    pub unreadable: usize,
}

/// What an origin says about a film when asked for it alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    /// Who it is.
    pub claims: Claims,
    /// What the file is like.
    pub release: Release,
}

/// Something that can be played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The origin's key for it.
    pub key: String,
    /// A film or an episode.
    pub kind: ItemKind,
    /// Extension of the file, as the origin gave it.
    pub container: Option<String>,
}

/// What an [`Item`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// A film.
    Film,
    /// One episode.
    Episode,
}

/// The bytes that a player asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Part {
    /// The first one.
    pub from: u64,
    /// The last one. Without it, everything to the end.
    pub to: Option<u64>,
}

/// A part of a title on its way.
pub struct Opened {
    /// Position of the first byte in the file.
    pub from: u64,
    /// Bytes that follow, if the origin says so.
    pub length: Option<u64>,
    /// Size of the whole file, if the origin says so.
    pub total: Option<u64>,
    /// Whether the origin can start in the middle.
    pub seekable: bool,
    /// Changes with the file, where the origin has such a thing.
    pub tag: Option<String>,
    /// The bytes. An error ends them.
    pub body: BoxStream<'static, Result<Bytes, SourceError>>,
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Opened")
            .field("from", &self.from)
            .field("length", &self.length)
            .field("total", &self.total)
            .field("seekable", &self.seekable)
            .finish_non_exhaustive()
    }
}
