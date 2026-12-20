//! A read-only player lineup from the acknowledged occurrence. An unavailable
//! slot keeps its place without a media identifier or a title. The forecast
//! has its own grant and freshness checks and can never become a navigation target.
use super::*;

/// Only the host holding the current playback receipt can read this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlaybackLineup {
    /// Index within the current finite list or committed turn.
    pub cursor: u16,
    /// Replayed deliveries can be neighbors from different turns.
    pub replaying: bool,
    /// Saved order, preserving repeated titles, holes and replay neighbors.
    pub entries: Vec<Option<ChannelProgramme>>,
    /// A separate, expiring preview of later turns.
    pub forecast: Option<ChannelForecast>,
}

impl ChannelClient {
    pub(super) fn playback_lineup(
        &self,
        doc: ChannelSessionDocument,
    ) -> Option<ChannelPlaybackLineup> {
        match doc {
            ChannelSessionDocument::Finite(session) => {
                Some(ChannelPlaybackLineup {
                    cursor: u16::try_from(session.cursor).ok()?,
                    replaying: false,
                    entries: project(&session.lineup.entries)
                        .ok()?
                        .into_iter()
                        .map(Some)
                        .collect(),
                    forecast: None,
                })
            }
            ChannelSessionDocument::Personal(session) => {
                let entries =
                    crate::channels::programme::delivered_rows(&session)?;
                let replaying = session.replaying_item();
                let forecast = self
                    .project_forecast(
                        session.future,
                        session.definition_revision,
                        usize::from(self.support().max_forecast),
                    )
                    .ok()
                    .filter(|f| !f.stale && !f.programme.is_empty());
                Some(ChannelPlaybackLineup {
                    cursor: session.item_index,
                    replaying,
                    entries,
                    forecast,
                })
            }
        }
    }
}

impl ChannelPlayback {
    /// Host display only. Recheck the grant before resolving any title.
    pub fn lineup(
        &self,
        grant: &FeatureGrant,
    ) -> Result<Option<ChannelPlaybackLineup>, Error> {
        if grant != &self.target.client.grant {
            return Err(Error::Stale);
        }
        Ok(self.lineup.clone())
    }
}
