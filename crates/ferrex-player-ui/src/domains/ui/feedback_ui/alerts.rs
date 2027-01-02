//! The window owns the dialog. The feature that failed keeps the draft,
//! request and retry. Acknowledging a warning never discards those.
mod channels;
mod library;
mod queue;
mod search;
mod settings;

use super::FeedbackMessage;
use crate::{
    common::{
        focus::SpatialAction,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        channels::broadcast,
        messages::UiMessage,
        playback_ui::{PlaybackMessage, ordinary},
        shell_ui::{UiShellMessage, tenfoot},
        types::ViewState,
        views,
        windows::WindowKind,
    },
    state::State,
};
use ferrex_player_kit::{
    Icon, Kit, action, dialog, dialog::Dialog, notice::News, over, toast,
    with_toasts,
};
use iced::{
    Element, Task,
    widget::{Column, Id, container},
};
pub(super) use queue::History;
use queue::Presentation;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

/// As long as it takes to read a page again.
const READS: Duration = Duration::from_secs(5);

/// No diagnostic text or account data is retained after a dismissal.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Key(u64);

struct Choice {
    id: Id,
    label: &'static str,
    message: DomainMessage,
}

pub(crate) struct Alert {
    key: Key,
    title: &'static str,
    detail: String,
    choices: Vec<Choice>,
    quiet: bool,
    keep_for_review: bool,
    /// Its first choice only reads once more what the page shows.
    rereads: bool,
    builder: bool,
    review: Vec<(Key, &'static str, String)>,
    close: Option<UiMessage>,
    dismiss_id: &'static str,
}

impl Alert {
    pub(crate) fn new(title: &'static str, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        let mut hash = DefaultHasher::new();
        (title, &detail).hash(&mut hash);
        Self {
            key: Key(hash.finish()),
            title,
            detail,
            choices: Vec::new(),
            quiet: false,
            keep_for_review: false,
            rereads: false,
            builder: false,
            review: Vec::new(),
            close: None,
            dismiss_id: "alert-dismiss",
        }
    }

    /// Distinguish equal messages for different titles and requests.
    pub(crate) fn about(mut self, subject: impl Hash) -> Self {
        let mut hash = DefaultHasher::new();
        (self.key, subject).hash(&mut hash);
        self.key = Key(hash.finish());
        self
    }

    /// Multiple warnings about a single preview belong together. Keep the
    /// full list available even after the first report has been dismissed.
    pub(crate) fn warnings<'a>(
        title: &'static str,
        lines: impl IntoIterator<Item = &'a String>,
    ) -> Option<Self> {
        let mut seen = std::collections::HashSet::new();
        let lines = lines
            .into_iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty() && seen.insert(*line))
            .collect::<Vec<_>>();
        if lines.is_empty() {
            return None;
        }
        let mut alert = Self::new(title, lines.join("\n\n"));
        alert.keep_for_review = true;
        Some(alert)
    }

    pub(crate) fn quietly(mut self) -> Self {
        // A failed action can return exactly the same words as an earlier
        // background refresh. Acknowledging one must not silence the other.
        if !self.quiet {
            self = self.about("background");
            self.quiet = true;
        }
        self.keep_for_review = true;
        self
    }

    /// A read in the background failed, and its choice only repeats it. The
    /// app does that by itself once a server that was away is back, so until
    /// then nobody has to hear of it.
    pub(crate) fn rereads(mut self) -> Self {
        self = self.quietly();
        self.rereads = true;
        self
    }

    pub(crate) fn draft(mut self) -> Self {
        self.builder = true;
        self
    }

    fn on_close(
        mut self,
        id: &'static str,
        close: impl Into<UiMessage>,
    ) -> Self {
        self.dismiss_id = id;
        self.close = Some(close.into());
        self
    }

    pub(crate) fn action(
        mut self,
        label: &'static str,
        id: impl Into<Id>,
        message: impl Into<DomainMessage>,
    ) -> Self {
        self.choices.push(Choice {
            id: id.into(),
            label,
            message: message.into(),
        });
        self
    }

    pub(crate) fn ui(
        self,
        label: &'static str,
        id: impl Into<Id>,
        message: impl Into<UiMessage>,
    ) -> Self {
        self.action(label, id, DomainMessage::Ui(message.into()))
    }

    fn dismiss(&self) -> DomainMessage {
        let close = self
            .close
            .clone()
            .unwrap_or_else(|| FeedbackMessage::DismissAlert(self.key).into());
        DomainMessage::Ui(close)
    }

    fn dialog<'a>(
        self,
        state: &'a State,
        kit: &Kit,
    ) -> Dialog<'a, DomainMessage> {
        let close = self.dismiss();
        let ask = dialog(kit, self.title, close.clone()).centered();
        let ask = if self.builder {
            // Status checks and edits can fail while the original recovery
            // is open. Keep its controls in place and its keyboard focus.
            ask.width(780.0)
                .push(crate::domains::ui::exploration::view::stopped(
                    state, kit,
                ))
                .problem(state.domains.ui.state.exploration.error.as_deref())
        } else if !self.review.is_empty() {
            self.review.into_iter().fold(
                ask,
                |ask, (key, title, explanation)| {
                    let choose = DomainMessage::Ui(
                        FeedbackMessage::ReviewAlert(key).into(),
                    );
                    let ask = ask.push(
                        action(kit, title)
                            .id(format!("alert-review:{}", key.0))
                            .on_press(choose),
                    );
                    if explanation.is_empty() {
                        ask
                    } else {
                        ask.say(explanation)
                    }
                },
            )
        } else if self.detail.trim().is_empty() {
            ask
        } else {
            ask.warning(self.detail)
        };
        let mut ask = ask
            .action(action(kit, "Dismiss").id(self.dismiss_id).on_press(close))
            .starts_on(self.dismiss_id);
        for choice in self.choices {
            let go = action(kit, choice.label)
                .id(choice.id)
                .on_press(choice.message);
            ask = ask.action(go);
        }
        ask
    }
}

/// Only the window showing the affected page can take over its input.
fn collect(state: &State, window: WindowKind) -> Vec<Alert> {
    reports(state, window, None)
}

fn reports(
    state: &State,
    window: WindowKind,
    detail: Option<Vec<Alert>>,
) -> Vec<Alert> {
    let mut all = gather(state, window, detail);
    let history = &state.domains.ui.state.toast_manager.history;
    if state.connection.away()
        || crate::remote::server_restarts(state)
        || history
            .rereading
            .is_some_and(|until| Instant::now() < until)
    {
        all.retain(|alert| !alert.rereads);
    }
    all
}

/// The server is back. Read again what the pages could not read meanwhile.
pub(crate) fn read_again(state: &mut State) -> Task<DomainMessage> {
    let mut all = gather(state, WindowKind::Main, None);
    if state.windows.get(WindowKind::Search).is_some() {
        all.extend(gather(state, WindowKind::Search, None));
    }
    let mut tasks: Vec<_> = all
        .into_iter()
        .filter(|alert| alert.rereads)
        .filter_map(|alert| alert.choices.into_iter().next())
        .map(|choice| Task::done(choice.message))
        .collect();
    if tasks.is_empty() {
        return Task::none();
    }
    let history = &mut state.domains.ui.state.toast_manager.history;
    history.rereading = Some(Instant::now() + READS);
    // What fails again is news, also if nothing else happens by then.
    tasks.push(Task::perform(
        async { tokio::time::sleep(READS).await },
        |()| DomainMessage::NoOp,
    ));
    Task::batch(tasks)
}

fn gather(
    state: &State,
    window: WindowKind,
    detail: Option<Vec<Alert>>,
) -> Vec<Alert> {
    let mut all = Vec::new();
    let ui = &state.domains.ui.state;
    if !state.is_authenticated
        || state.endpoint.draining()
        || views::auth::access_error_shown(state)
    {
        return all;
    }
    if window == WindowKind::Search {
        search::collect(state, &mut all, true);
        return all;
    }
    if window == WindowKind::PlayerOverlay
        || matches!(
            ui.view,
            ViewState::Player
                | ViewState::LoadingVideo { .. }
                | ViewState::VideoError { .. }
        )
    {
        return all;
    }
    if state.interface_mode.is_tenfoot()
        && let Some(words) = ui
            .tenfoot_shell
            .notice
            .as_deref()
            .filter(|words| !words.trim().is_empty())
    {
        let close = UiShellMessage::TenFoot(tenfoot::Message::DismissNotice);
        all.push(
            Alert::new("Couch view", words).on_close("couch-dismiss", close),
        );
    }
    // Never put a page's recovery in front of an unrelated editor or a
    // confirmation. The underlying issue will still be there on return.
    if crate::remote::controller::is_open(state)
        || crate::domains::ui::bulk_watch::dialog_open(state)
        || ui.collection_save.visible
        || ui.tenfoot_shell.confirm_sign_out
        || crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        || ordinary::finder::active(state)
    {
        return all;
    }
    for item in ui
        .toast_manager
        .toasts
        .iter()
        .filter(|t| t.level.needs_answer())
    {
        let title = "Something went wrong";
        let mut alert = Alert::new(title, &item.message)
            .about(item.id)
            .on_close("alert-dismiss", FeedbackMessage::DismissToast(item.id));
        if item.action.is_some() {
            alert = alert.ui(
                "Review",
                "alert-review",
                FeedbackMessage::ActivateToast(item.id),
            );
        }
        all.push(alert);
    }
    if ui.connections.active() {
        all.extend(ui.connections.alert(state));
        return all;
    }
    if ui.artwork.editor.is_some() {
        crate::domains::ui::artwork::alerts(state, &mut all);
        return all;
    }
    if ui.sharing.is_some()
        || views::collection_continuation::alerts(state, &mut all)
    {
        return all;
    }
    if state.domains.search.state.presentation.is_overlay() {
        search::collect(state, &mut all, true);
    } else {
        match ui.view {
            ViewState::Search(_) => search::collect(state, &mut all, false),
            ViewState::UserSettings => settings::collect(state, &mut all),
            ViewState::Library | ViewState::CollectionDetail { .. } => {
                library::collect(state, &mut all)
            }
            ViewState::Channels => channels::collect(state, &mut all),
            _ if views::tenfoot::detail::is_tenfoot_detail_route(state) => {
                all.extend(
                    detail.unwrap_or_else(|| {
                        views::tenfoot::detail::alerts(state)
                    }),
                );
            }
            _ => {}
        }
    }
    all
}

fn active(state: &State, window: WindowKind) -> Option<Alert> {
    let history = &state.domains.ui.state.toast_manager.history;
    Presentation::new(collect(state, window), history, window).dialog
}

/// Reconcile the current screen's conditions after applying the result that
/// changed them. Retain only identities and deadlines, never old actions.
pub(crate) fn reconcile(state: &mut State) {
    if !state.is_authenticated || state.endpoint.draining() {
        state.domains.ui.state.toast_manager = super::ToastManager::default();
        return;
    }
    let retry = state.ordinary_playback.retry_available();
    state.domains.ui.state.toast_manager.playback_retry(retry);
    let main = collect(state, WindowKind::Main);
    let search = if state.windows.get(WindowKind::Search).is_some() {
        collect(state, WindowKind::Search)
    } else {
        Vec::new()
    };
    let ui = &mut state.domains.ui.state;
    ui.toast_manager
        .history
        .update(main, search, Instant::now());
    if ui.toast_manager.history.recall.is_none()
        && ui.tenfoot_shell.header_focus
            == Some(tenfoot::HeaderTarget::Notifications)
    {
        ui.tenfoot_shell.header_focus = Some(tenfoot::HeaderTarget::Account);
    }
}

pub(crate) fn count(state: &State) -> usize {
    state.domains.ui.state.toast_manager.history.count
}

pub(crate) fn can_review(state: &State) -> bool {
    state
        .domains
        .ui
        .state
        .toast_manager
        .history
        .recall
        .is_some()
}

/// Keep the persistent warning control beside the other collection
/// commands. Floating it in the corner can cover Edit or Save indefinitely.
pub(crate) fn collection_review(state: &State) -> Option<Key> {
    let ui = &state.domains.ui.state;
    let key = ui.toast_manager.history.recall?;
    let ViewState::CollectionDetail { collection_id } = ui.view else {
        return None;
    };
    if state.interface_mode.is_tenfoot()
        || state.domains.search.state.presentation.is_overlay()
        || ui.connections.active()
        || ui.artwork.editor.is_some()
        || ui.sharing.is_some()
    {
        return None;
    }
    use crate::domains::ui::{
        collections::collections_tab, tabs::CollectionDetailLoadState,
    };
    matches!(
        collections_tab(state)?.detail_states.get(&collection_id),
        Some(CollectionDetailLoadState::Loaded(_))
    )
    .then_some(key)
}

pub(crate) fn review(state: &mut State) {
    let history = &mut state.domains.ui.state.toast_manager.history;
    history.review = history.recall;
}

// A detail page assembles its notices while it reads the title and rails.
pub(crate) fn window<'a>(
    state: &'a State,
    kind: WindowKind,
    content: Element<'a, DomainMessage>,
    detail: Option<Vec<Alert>>,
) -> Element<'a, DomainMessage> {
    present(state, kind, content, reports(state, kind, detail))
}

#[cfg(test)]
pub(crate) fn compose<'a>(
    state: &'a State,
    window: WindowKind,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    present(state, window, content, collect(state, window))
}

fn present<'a>(
    state: &'a State,
    window: WindowKind,
    content: Element<'a, DomainMessage>,
    all: Vec<Alert>,
) -> Element<'a, DomainMessage> {
    let live_tv = window == WindowKind::Main
        && matches!(state.domains.ui.state.view, ViewState::Channels)
        && state.domains.ui.state.channels.broadcast.open;
    let kit = &if live_tv {
        broadcast::controls(state)
    } else {
        state.domains.ui.state.size_provider.kit()
    };
    let news = &state.domains.ui.state.toast_manager;
    let shown = Presentation::new(all, &news.history, window);
    let quiet = shown.quiet.as_ref().map(|a| {
        let close = format!("alert-toast-close:{}", a.key.0);
        let long = a.detail.contains('\n') || a.detail.chars().count() > 120;
        if a.keep_for_review && (a.choices.is_empty() || long) {
            let review =
                DomainMessage::Ui(FeedbackMessage::ReviewAlert(a.key).into());
            let summary = if long { a.title } else { a.detail.as_str() };
            return Element::from(
                toast(kit, News::Attention, format!("{summary} · Review"))
                    .id("alert-details")
                    .close_id(close)
                    .on_press_maybe(Some(review))
                    .on_close(a.dismiss()),
            );
        }
        let mut message = if a.detail.is_empty() {
            a.title.to_owned()
        } else {
            a.detail.clone()
        };
        let choice = a.choices.first();
        if let Some(choice) = choice {
            message.push_str(" · ");
            message.push_str(choice.label);
        }
        let notice = toast(kit, News::Attention, message)
            .close_id(close)
            .on_close(a.dismiss());
        let notice = match choice {
            Some(choice) => notice
                .id(choice.id.clone())
                .on_press_maybe(Some(choice.message.clone())),
            None => notice,
        };
        Element::from(notice)
    });
    let next = shown.dialog;
    let recall = shown
        .recall
        .filter(|key| {
            window != WindowKind::Main || collection_review(state) != Some(*key)
        })
        .filter(|_| {
            !state.interface_mode.is_tenfoot()
                || window != WindowKind::Main
                || state.domains.search.state.presentation.is_overlay()
        })
        .map(|key| {
            let review =
                DomainMessage::Ui(FeedbackMessage::ReviewAlert(key).into());
            action(kit, shown.count.to_string())
                .icon(Icon::TriangleAlert)
                .explained("Review warnings")
                .id("alert-reopen")
                .on_press(review)
        });
    let playing_here = window == WindowKind::PlayerOverlay
        || (window == WindowKind::Main
            && state.windows.get(WindowKind::PlayerOverlay).is_none());
    let mut floating = Column::new().push(quiet).push(recall);
    if state.is_authenticated && !state.endpoint.draining() {
        if window == WindowKind::Main
            && crate::domains::ui::catalog::loading(state)
        {
            floating =
                floating.push(toast(kit, News::Plain, "Loading library…"));
        }
        if live_tv && state.domains.ui.state.channels.broadcast.saving() {
            floating = floating.push(toast(kit, News::Plain, "Saving…"));
        }
        if playing_here
            && let Some(id) = news.playback
            && !news.toasts.iter().any(|t| t.id == id)
        {
            let retry = PlaybackMessage::Ordinary(ordinary::Message::Retry);
            let words = if state.ordinary_playback.starting() {
                "Retry playback"
            } else {
                "Retry saving your place"
            };
            floating = floating.push(
                action(kit, words)
                    .icon(Icon::TriangleAlert)
                    .id("ordinary-playback-again")
                    .on_press(DomainMessage::Ui(retry.into())),
            );
        }
        for item in &news.toasts {
            let playback = news.playback == Some(item.id);
            if !item.level.needs_answer()
                && (if playback || item.where_it_plays {
                    playing_here
                } else {
                    window == WindowKind::Main
                })
            {
                floating = floating
                    .push(views::toast_overlay::one(kit, item, playback));
            }
        }
    }
    let page = with_toasts(kit, content, floating);
    let key = next.as_ref().map(|a| a.key);
    let layer =
        container(over(page, next.map(|alert| alert.dialog(state, kit))));
    match key {
        Some(key) => layer.id(scope(key)).into(),
        None => layer.into(),
    }
}

fn scope(key: Key) -> Id {
    Id::from(format!("alert:{}", key.0))
}

pub(crate) fn covers_input(state: &State) -> bool {
    let window = state
        .windows
        .focused
        .and_then(|id| state.windows.get_kind(id))
        .unwrap_or(WindowKind::Main);
    let history = &state.domains.ui.state.toast_manager.history;
    match window {
        WindowKind::Main => history.scene.is_some(),
        WindowKind::Search => history.search_scene.is_some(),
        _ => false,
    }
}

pub(crate) fn scene(state: &State) -> Option<Key> {
    if !state.interface_mode.is_tenfoot() {
        return None;
    }
    state.domains.ui.state.toast_manager.history.scene
}

pub(crate) fn spatial(
    state: &State,
    action: SpatialAction,
) -> Option<DomainUpdateResult> {
    // Ordinary movement must not re-read the page (including all the
    // episodes of a series) to discover that no dialog was drawn.
    if !covers_input(state) {
        return None;
    }
    let window = state
        .windows
        .focused
        .and_then(|id| state.windows.get_kind(id))
        .unwrap_or(WindowKind::Main);
    let alert = active(state, window)?;
    let task = match action {
        SpatialAction::Back => Task::done(alert.dismiss()),
        SpatialAction::Move(_) | SpatialAction::Activate => {
            crate::domains::ui::shell_ui::remote_scope::alert_input(
                state,
                window,
                scope(alert.key),
                action,
            )
        }
        _ => Task::none(),
    };
    Some(DomainUpdateResult::task(task))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connection::testing,
        domains::ui::collections::{
            CollectionsMessage, collections_tab_mut, hydration,
        },
    };
    use ferrex_presentation::connection_lifecycle::ConnectionFailure;
    use futures::StreamExt;

    #[tokio::test]
    async fn a_read_that_failed_with_the_server_away_repeats_before_it_is_news()
    {
        let (mut state, id, _) = hydration::tests::fixture(2).await;
        state.domains.ui.state.view =
            ViewState::CollectionDetail { collection_id: id };
        let warns = |state: &mut State| {
            reconcile(state);
            can_review(state)
        };
        let page = collections_tab_mut(&mut state).workspaces.get_mut(&id);
        page.unwrap().error = Some("No answer".into());
        assert!(warns(&mut state), "the server is there");

        let grant = state.content_access.as_deref().cloned().unwrap();
        let lost = Err(ConnectionFailure::Network);
        drop(testing::reverify(&mut state, lost));
        assert!(state.connection.away());
        assert!(!warns(&mut state));

        let back = testing::reverify(&mut state, Ok(grant));
        assert!(!state.connection.away());
        assert!(!warns(&mut state), "it is about to be read again");
        let mut asked = iced_runtime::task::into_stream(back).unwrap();
        loop {
            let next = tokio::time::timeout(READS, asked.next()).await;
            let action = next.unwrap().expect("nothing reads it again");
            if let iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Collections(CollectionsMessage::LoadEditSnapshot(
                    page,
                )),
            )) = action
            {
                assert_eq!(page, id);
                break;
            }
        }

        // That did not help either.
        let news = &mut state.domains.ui.state.toast_manager.history;
        news.rereading = Some(Instant::now());
        assert!(warns(&mut state));
    }
}
