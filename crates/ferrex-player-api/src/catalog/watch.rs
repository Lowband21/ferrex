//! A watched change is previewed against the specific library and viewer.
//! The confirmation ticket stays with that selection, including on retry.
use super::*;
use ferrex_core::api::types::catalog::{
    ItemRef, Scope, VideoWatchRequest, VideoWatchResult,
};

#[derive(Clone)]
pub struct WatchChange {
    target: ItemRef,
    expected: Scope,
    pub watched: bool,
    pub resolved: u32,
    pub changed: u32,
    confirmation: Option<String>,
}

impl std::fmt::Debug for WatchChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchChange")
            .field("watched", &self.watched)
            .field("resolved", &self.resolved)
            .field("changed", &self.changed)
            .finish_non_exhaustive()
    }
}

impl CatalogConnection {
    pub async fn video_watch(
        &self,
        grant: &FeatureGrant,
        title: &CatalogTitle,
        watched: bool,
        preview: Option<&WatchChange>,
    ) -> Result<WatchChange, HistoryError> {
        let (target, expected) = self.command_target(grant, title)?;
        let invalid = || HistoryError::local(HistoryFailure::InvalidRequest);
        let single = matches!(title.kind.as_str(), "film.movie" | "tv.episode");
        if !single && !matches!(title.kind.as_str(), "tv.series" | "tv.season")
        {
            return Err(invalid());
        }
        let confirmation = if let Some(plan) = preview {
            if plan.expected != expected
                || plan.target != target
                || plan.watched != watched
                || plan.changed == 0
            {
                return Err(invalid());
            }
            Some(plan.confirmation.clone().ok_or_else(invalid)?)
        } else {
            None
        };
        let request = VideoWatchRequest {
            target,
            expected: expected.clone(),
            watched,
            confirmation,
        };
        let write = preview.is_some();
        let answer: VideoWatchResult = self
            .title_command(
                grant,
                route::VIDEO_WATCH,
                &expected,
                &request,
                write,
            )
            .await?;
        let delivery = if write {
            Delivery::Uncertain
        } else {
            Delivery::ReadOnly
        };
        let confirmed = answer.confirmation.is_none();
        if answer.target != target
            || answer.watched != watched
            || answer.changed > answer.resolved
            || (single && answer.resolved > 1)
            || write != confirmed
            || answer.confirmation.as_deref().is_some_and(|v| {
                v.len() != 64 || !v.bytes().all(|c| c.is_ascii_hexdigit())
            })
            || preview.is_some_and(|p| {
                p.resolved != answer.resolved || p.changed != answer.changed
            })
        {
            return Err(HistoryError::new(HistoryFailure::Protocol, delivery));
        }
        Ok(WatchChange {
            expected,
            target,
            watched,
            resolved: answer.resolved,
            changed: answer.changed,
            confirmation: answer.confirmation,
        })
    }
}
