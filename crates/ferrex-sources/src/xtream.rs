//! Providers that speak the protocol of Xtream Codes, such as Dispatcharr.
//!
//! Nobody ever wrote it down, and every server answers a little differently:
//! numbers come as words, an empty object as an empty list, and a list with
//! gaps as an object. So everything but the key and the name can be missing.

mod login;
mod panel;
mod wire;

pub use login::{BadLogin, Login};
pub use panel::{Panel, Rows};

use crate::{
    error::SourceError,
    offer::{Account, Offer, Section, SectionOf},
    provider::{
        Batch, Details, Item, ItemKind, Offers, Opened, Part, Provider,
    },
};
use async_trait::async_trait;
use futures_util::{StreamExt, TryStreamExt};

/// Stands for the whole catalogue in place of a section's key.
pub const EVERYTHING: &str = "*";

/// The films and series of one account.
#[derive(Debug, Clone)]
pub struct Xtream {
    panel: Panel,
}

impl Xtream {
    /// Uses an account that others can use as well.
    pub fn new(panel: Panel) -> Self {
        Self { panel }
    }

    fn batch<Row>(
        &self,
        rows: Rows<Row>,
        offer: impl Fn(Row) -> Option<Offer>,
    ) -> Batch {
        let sent = rows.good.len() + rows.bad;
        let offers = rows.good.into_iter().filter_map(offer);
        let offers = offers.map(|mut offer| {
            // What is stored about a title must not open the account.
            let tells = |at: &String| self.panel.login().is_in(at);
            offer.cover = offer.cover.filter(|at| !tells(at));
            offer
        });
        let offers: Vec<Offer> = offers.collect();
        let unreadable = sent - offers.len();
        Batch { offers, unreadable }
    }
}

#[async_trait]
impl Provider for Xtream {
    async fn account(&self) -> Result<Account, SourceError> {
        self.panel.account().await
    }

    async fn sections(&self) -> Result<Vec<Section>, SourceError> {
        let one = |action, of| async move {
            let rows = self.panel.rows::<wire::Category>(action, &[]);
            let rows: Vec<Rows<_>> = rows.try_collect().await?;
            let rows = rows.into_iter().flat_map(|rows| rows.good);
            Ok::<_, SourceError>(rows.filter_map(move |row| row.section(of)))
        };
        let (films, series) = tokio::try_join!(
            one("get_vod_categories", SectionOf::Films),
            one("get_series_categories", SectionOf::Series),
        )?;
        Ok(films.chain(series).collect())
    }

    fn list<'a>(&'a self, section: &Section) -> Offers<'a> {
        let only = (section.key != EVERYTHING)
            .then(|| ("category_id", section.key.clone()));
        let only = only.as_slice();
        match section.of {
            SectionOf::Films => {
                let rows = self.panel.rows("get_vod_streams", only);
                rows.map_ok(|rows| self.batch(rows, wire::Film::offer))
                    .boxed()
            }
            SectionOf::Series => {
                let rows = self.panel.rows("get_series", only);
                rows.map_ok(|rows| self.batch(rows, wire::Series::offer))
                    .boxed()
            }
        }
    }

    async fn episodes(&self, series: &str) -> Result<Vec<Offer>, SourceError> {
        let ask = [("series_id", series.to_owned())];
        let answer = self.panel.one("get_series_info", &ask).await;
        let answer: wire::SeriesInfo = answer?;
        Ok(answer.offers(series))
    }

    async fn details(
        &self,
        of: SectionOf,
        key: &str,
    ) -> Result<Details, SourceError> {
        Ok(match of {
            SectionOf::Films => {
                let ask = [("vod_id", key.to_owned())];
                let answer = self.panel.one("get_vod_info", &ask).await;
                let answer: wire::FilmInfo = answer?;
                answer.details()
            }
            SectionOf::Series => {
                let ask = [("series_id", key.to_owned())];
                let answer = self.panel.one("get_series_info", &ask).await;
                let answer: wire::SeriesInfo = answer?;
                answer.details()
            }
        })
    }

    async fn picture(&self, address: &str) -> Result<Vec<u8>, SourceError> {
        self.panel.picture(address).await
    }

    async fn open(
        &self,
        item: &Item,
        part: Part,
    ) -> Result<Opened, SourceError> {
        let folder = match item.kind {
            ItemKind::Film => "movie",
            ItemKind::Episode => "series",
        };
        // Every server has a file under this name when it gave none.
        let container = item.container.as_deref().unwrap_or("mp4");
        self.panel.open(folder, &item.key, container, part).await
    }
}
