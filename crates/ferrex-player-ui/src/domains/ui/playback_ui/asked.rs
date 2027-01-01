//! What the page of a title asks the server each time it is opened.
use crate::{
    domains::ui::shell_ui::tenfoot::current_detail_context, state::State,
};
use ferrex_core::player_prelude::MediaID;
use ferrex_presentation::navigation::CallerToken;

/// The answer about the page that was opened last.
#[derive(Debug)]
pub(crate) struct Asked<T>(Option<Page<T>>);

#[derive(Debug)]
struct Page<T> {
    /// Its opening, which a new sign-in makes another.
    caller: CallerToken,
    media: MediaID,
    answer: T,
    /// The answer may no longer be true.
    is_old: bool,
}

impl<T> Default for Asked<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Default> Asked<T> {
    /// The opening for which the page of `media` has to ask now. This runs
    /// after every message, so it first looks at what costs nothing.
    pub(super) fn due(
        &self,
        state: &State,
        media: MediaID,
    ) -> Option<CallerToken> {
        let caller = state.domains.ui.state.navigation.caller();
        let is_known = self.0.as_ref().is_some_and(|page| {
            page.caller == caller && page.media == media && !page.is_old
        });
        (!is_known
            && state.connection.network_actions()
            && current_detail_context(state) == Some(media))
        .then_some(caller)
    }

    /// The same title asked about again keeps its answer until the new one.
    pub(super) fn begin(&mut self, caller: CallerToken, media: MediaID) {
        let answer = self
            .0
            .take()
            .filter(|page| {
                page.media == media && page.caller.epoch == caller.epoch
            })
            .map(|page| page.answer)
            .unwrap_or_default();
        self.0 = Some(Page {
            caller,
            media,
            answer,
            is_old: false,
        });
    }

    /// The answer to an earlier opening says nothing about this one.
    pub(super) fn take(&mut self, caller: CallerToken, answer: T) {
        let page = self.0.as_mut();
        if let Some(page) = page.filter(|page| page.caller == caller) {
            page.answer = answer;
        }
    }

    /// Has the page ask once more as soon as it is on screen again.
    pub(super) fn outdate(&mut self) {
        if let Some(page) = &mut self.0 {
            page.is_old = true;
        }
    }

    pub(super) fn about(&self, media: MediaID) -> Option<&T> {
        let page = self.0.as_ref().filter(|page| page.media == media)?;
        Some(&page.answer)
    }
}
