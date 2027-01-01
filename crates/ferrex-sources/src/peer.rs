//! Another Ferrex server that shares titles with this one.
//!
//! Two servers know each other by the keys of their direct connection. So
//! there is no password here: whoever gets a request knows who sent it before
//! it arrives. A share goes one way. For the other way there is another one.

mod wire;

pub use wire::{Confirm, Join, Joined, Page, Share, State};

use crate::{
    error::SourceError,
    offer::{Account, Offer, Section, SectionOf},
    provider::{Batch, Details, Item, Offers, Opened, Part, Provider, opened},
};
use async_trait::async_trait;
use futures_util::{StreamExt, stream};
use reqwest::{
    Client, RequestBuilder, Response, StatusCode,
    header::{self, HeaderMap, HeaderName},
};
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;
use tokio::time::timeout;
use url::Url;

/// A POST with a [`Join`] uses an invitation. The answer is [`Joined`].
pub const JOIN: &str = "/api/v1/peer/join";
/// A POST with a [`Confirm`] follows that.
pub const CONFIRM: &str = "/api/v1/peer/confirm";
/// The [`Share`] of whoever asks.
pub const SHARE: &str = "/api/v1/peer/share";
/// A [`Page`] of what is shared: `of=films` or `of=series`, and `after` the
/// last one before.
pub const TITLES: &str = "/api/v1/peer/titles";
/// Every episode of a series, as a [`Page`].
pub const EPISODES: &str = "/api/v1/peer/series/{id}/episodes";
/// The bytes of a file, or a part of them.
pub const FILE: &str = "/api/v1/peer/files/{id}";
/// A POST ends the share from the side that uses it.
pub const LEAVE: &str = "/api/v1/peer/leave";

/// Has the made-up name of whoever watches. It is the same for the same
/// person each time, and says nothing else about them.
pub const VIEWER: HeaderName = HeaderName::from_static("x-ferrex-viewer");
/// Says why something was refused, in the words of [`SourceError::code`].
pub const REASON: HeaderName = HeaderName::from_static("x-ferrex-reason");

/// Longest wait for an answer. It includes finding a way to the server.
const ANSWER: Duration = Duration::from_secs(20);
/// Longest wait for the next bytes.
const SILENCE: Duration = Duration::from_secs(30);
/// Longest wait for all of an answer, however slowly it comes.
const WHOLE: Duration = Duration::from_secs(60);
/// Longest answer.
const LONGEST: usize = 16 * 1024 * 1024;
/// Most pages of a catalogue. No server has so many films.
const PAGES: usize = 5_000;

/// What another server shares with this one.
#[derive(Debug, Clone)]
pub struct Peer {
    base: Url,
    http: Client,
}

impl Peer {
    /// `base` leads to the other server through a connection that has made
    /// sure who is at its other end, such as a bridge on this machine.
    pub fn through(base: &str) -> Result<Self, SourceError> {
        let base = Url::parse(base).map_err(|_| SourceError::Unexpected)?;
        let http = Client::builder()
            .no_proxy()
            .referer(false)
            // Another server has no reason to send anybody on.
            .redirect(reqwest::redirect::Policy::none())
            .read_timeout(SILENCE)
            .user_agent(concat!("Ferrex/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { base, http })
    }

    /// Uses an invitation. It works once.
    pub async fn join(&self, join: &Join) -> Result<Joined, SourceError> {
        self.post(JOIN, join).await
    }

    /// Shows the half of the digits that the [`Join`] was sealed with.
    pub async fn confirm(&self, half: &str) -> Result<(), SourceError> {
        let half = half.to_owned();
        let _: serde_json::Value =
            self.post(CONFIRM, &Confirm { half }).await?;
        Ok(())
    }

    /// Tells the other side that this one no longer uses the share.
    pub async fn leave(&self) -> Result<(), SourceError> {
        let _: serde_json::Value = self.post(LEAVE, &()).await?;
        Ok(())
    }

    /// What the other side allows.
    pub async fn share(&self) -> Result<Share, SourceError> {
        self.get(SHARE, &[]).await
    }

    fn at(&self, path: &str, asked: &[(&str, &str)]) -> Url {
        let mut url = self.base.clone();
        let path = format!("{}{path}", url.path().trim_end_matches('/'));
        url.set_path(&path);
        if !asked.is_empty() {
            url.query_pairs_mut().extend_pairs(asked);
        }
        url
    }

    async fn get<Answer: DeserializeOwned>(
        &self,
        path: &str,
        asked: &[(&str, &str)],
    ) -> Result<Answer, SourceError> {
        ask(self.http.get(self.at(path, asked))).await
    }

    async fn post<Answer: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<Answer, SourceError> {
        ask(self.http.post(self.at(path, &[])).json(body)).await
    }

    async fn page(
        &self,
        path: &str,
        asked: &[(&str, &str)],
    ) -> Result<(Batch, Option<String>), SourceError> {
        let page: Page = self.get(path, asked).await?;
        let sent = page.titles.len();
        // One that this server does not understand costs nobody the others.
        let offers = page.titles.into_iter();
        let offers = offers.filter_map(|one| serde_json::from_value(one).ok());
        let offers: Vec<Offer> = offers.collect();
        let unreadable = sent - offers.len();
        Ok((Batch { offers, unreadable }, page.next))
    }
}

async fn ask<Answer: DeserializeOwned>(
    request: RequestBuilder,
) -> Result<Answer, SourceError> {
    let answer = async {
        let response = timeout(ANSWER, request.send()).await;
        read(response.map_err(|_| SourceError::Unreachable)??).await
    };
    let answer = timeout(WHOLE, answer).await;
    answer.map_err(|_| SourceError::Unreachable)?
}

async fn read<Answer: DeserializeOwned>(
    mut response: Response,
) -> Result<Answer, SourceError> {
    if !response.status().is_success() {
        return Err(refusal(response.status(), response.headers()));
    }
    let mut answer = Vec::new();
    while let Some(bytes) = response.chunk().await? {
        if answer.len() + bytes.len() > LONGEST {
            return Err(SourceError::Unexpected);
        }
        answer.extend_from_slice(&bytes);
    }
    serde_json::from_slice(&answer).map_err(|_| SourceError::Unexpected)
}

fn refusal(status: StatusCode, headers: &HeaderMap) -> SourceError {
    let reason = headers.get(REASON).and_then(|word| word.to_str().ok());
    match reason {
        Some("source-ended") => SourceError::Ended,
        Some("source-waiting") => SourceError::Waiting,
        Some("source-busy") => SourceError::Busy,
        Some("source-gone") => SourceError::Gone,
        Some("source-slow-down") => {
            let seconds = headers.get(header::RETRY_AFTER);
            let seconds =
                seconds.and_then(|one| one.to_str().ok()?.parse().ok());
            SourceError::SlowDown(seconds.map(Duration::from_secs))
        }
        _ if status == StatusCode::FORBIDDEN => SourceError::Ended,
        _ if status == StatusCode::NOT_FOUND => SourceError::Gone,
        // The bridge says so when it finds no way.
        _ if status.is_server_error() => SourceError::Unreachable,
        _ => SourceError::Unexpected,
    }
}

#[async_trait]
impl Provider for Peer {
    async fn account(&self) -> Result<Account, SourceError> {
        let share = self.share().await?;
        match share.state {
            State::Active => Ok(Account {
                streams: share.streams,
                in_use: None,
                ends: share.ends,
            }),
            State::Asked => Err(SourceError::Waiting),
            State::Ended | State::Unknown => Err(SourceError::Ended),
        }
    }

    async fn sections(&self) -> Result<Vec<Section>, SourceError> {
        Ok(self.share().await?.sections)
    }

    fn list<'a>(&'a self, section: &Section) -> Offers<'a> {
        let of = match section.of {
            SectionOf::Films => "films",
            SectionOf::Series => "series",
        };
        let next = move |page: Option<(Option<String>, usize)>| async move {
            let Some((after, number)) = page else {
                return Ok(None);
            };
            let mut asked = vec![("of", of)];
            asked.extend(after.as_deref().map(|after| ("after", after)));
            let (batch, next) = self.page(TITLES, &asked).await?;
            // One that has nothing and wants to be asked again, or that goes
            // round in a circle, would never end.
            let nothing = batch.offers.is_empty() && batch.unreadable == 0;
            if next.is_some() && (nothing || next == after || number >= PAGES) {
                return Err(SourceError::Unexpected);
            }
            let next = next.map(|next| (Some(next), number + 1));
            Ok(Some((batch, next)))
        };
        stream::try_unfold(Some((None, 1)), next).boxed()
    }

    async fn episodes(&self, series: &str) -> Result<Vec<Offer>, SourceError> {
        let path = EPISODES.replace("{id}", &segment(series)?);
        Ok(self.page(&path, &[]).await?.0.offers)
    }

    /// Another server says everything at once.
    async fn details(
        &self,
        _: SectionOf,
        _: &str,
    ) -> Result<Details, SourceError> {
        Ok(Details::default())
    }

    async fn open(
        &self,
        item: &Item,
        part: Part,
    ) -> Result<Opened, SourceError> {
        let path = FILE.replace("{id}", &segment(&item.key)?);
        let mut request = self
            .http
            .get(self.at(&path, &[]))
            .header(header::RANGE, part.range())
            .header(header::ACCEPT_ENCODING, "identity");
        if let Some(viewer) = &item.viewer {
            request = request.header(VIEWER, viewer);
        }
        let response = timeout(ANSWER, request.send()).await;
        let response = response.map_err(|_| SourceError::Unreachable)??;
        let status = response.status();
        if !status.is_success() && status != StatusCode::RANGE_NOT_SATISFIABLE {
            return Err(refusal(status, response.headers()));
        }
        opened(response, part)
    }
}

/// A key that is a part of a path and nothing more.
fn segment(key: &str) -> Result<String, SourceError> {
    let plain = |one: u8| one.is_ascii_alphanumeric() || one == b'-';
    let fits = (1..=64).contains(&key.len()) && key.bytes().all(plain);
    fits.then(|| key.to_owned()).ok_or(SourceError::Gone)
}
