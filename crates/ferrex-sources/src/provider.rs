//! What Ferrex needs from an origin, whatever its kind.
//!
//! A new kind of provider implements [`Provider`] and nothing else. How titles
//! are matched, taken in, chosen and played does not depend on the kind.

use crate::{
    error::SourceError,
    offer::{Account, Claims, Offer, Release, Section, SectionOf},
};
use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt, stream::BoxStream};
use reqwest::{Response, StatusCode, header};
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

    /// More about one film or one series, by its key. Costs a request of its
    /// own too.
    async fn details(
        &self,
        of: SectionOf,
        key: &str,
    ) -> Result<Details, SourceError>;

    /// The picture at an address that one of its offers has as its cover.
    /// Whoever asks makes sure that it is one.
    async fn picture(&self, _address: &str) -> Result<Vec<u8>, SourceError> {
        Err(SourceError::Gone)
    }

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

/// What an origin says about a title when asked for it alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    /// Who it is.
    pub claims: Claims,
    /// What the file is like.
    pub release: Release,
    /// What happens in it.
    pub story: Option<String>,
    /// Who made it.
    pub by: Option<String>,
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
    /// A made-up name for whoever watches, for an origin that counts viewers.
    /// It never says who they are.
    pub viewer: Option<String>,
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

impl Part {
    /// The same in the words of HTTP.
    pub(crate) fn range(self) -> String {
        match self.to {
            Some(to) => format!("bytes={}-{to}", self.from),
            None => format!("bytes={}-", self.from),
        }
    }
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

/// Larger than any film, by far. Whoever says so is wrong or means harm.
const LARGEST: u64 = 1 << 44;

/// Reads the head of an answer with media, whoever sent it.
pub(crate) fn opened(
    response: Response,
    part: Part,
) -> Result<Opened, SourceError> {
    let headers = response.headers();
    let word = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let status = response.status();
    let length = response.content_length();
    let (from, total) = match status {
        StatusCode::PARTIAL_CONTENT => {
            let range = word(header::CONTENT_RANGE).and_then(content_range);
            range.ok_or(SourceError::Unexpected)?
        }
        StatusCode::OK if part.from > 0 => {
            return Err(SourceError::CannotSeek);
        }
        StatusCode::OK => (0, length),
        StatusCode::RANGE_NOT_SATISFIABLE => {
            return Err(SourceError::Unexpected);
        }
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(SourceError::SignIn);
        }
        StatusCode::NOT_FOUND | StatusCode::GONE => {
            return Err(SourceError::Gone);
        }
        // The last two are words of panels of their own.
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
            return Err(SourceError::Busy);
        }
        status if matches!(status.as_u16(), 458 | 509) => {
            return Err(SourceError::Busy);
        }
        status if status.is_server_error() => {
            return Err(SourceError::Unreachable);
        }
        _ => return Err(SourceError::Unexpected),
    };
    if from != part.from || total.is_some_and(|total| total > LARGEST) {
        return Err(SourceError::Unexpected);
    }
    // An excuse in place of a film.
    let kind = word(header::CONTENT_TYPE).unwrap_or_default();
    if ["text/", "application/json"]
        .iter()
        .any(|one| kind.starts_with(one))
    {
        return Err(SourceError::Unexpected);
    }
    // A weak one can stay the same while the bytes change.
    let tag = word(header::ETAG).filter(|tag| tag.starts_with('"'));
    let tag = tag.map(str::to_owned);
    let body = response.bytes_stream().map_err(SourceError::from).boxed();
    let seekable = status == StatusCode::PARTIAL_CONTENT;
    Ok(Opened {
        from,
        length,
        total,
        seekable,
        tag,
        body,
    })
}

/// The first byte and the size of the file in `bytes 0-99/1000`.
fn content_range(text: &str) -> Option<(u64, Option<u64>)> {
    let (range, total) = text.strip_prefix("bytes ")?.split_once('/')?;
    let (from, _) = range.split_once('-')?;
    Some((from.trim().parse().ok()?, total.trim().parse().ok()))
}
