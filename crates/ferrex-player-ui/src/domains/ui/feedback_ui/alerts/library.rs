//! Messages about a page that still has something to show. An empty page
//! keeps its own loading, failure and retry state.
use super::{Alert, FeedbackMessage};
use crate::{
    domains::ui::{
        catalog,
        collections::{
            self, CollectionsMessage as M, state::EDIT_SOURCE_CHANGED,
        },
        home_rows::{self, runtime},
        library_ui::{LibraryUiMessage, all_libraries},
        shell_ui::Scope,
        tabs::{CollectionItemsLoadState, CollectionsLoadState},
        types::ViewState,
        views::{
            collections::collection_status_summary,
            library_surface::card_summaries, tenfoot,
        },
    },
    state::State,
};
use ferrex_core::api::types::collections::CollectionId;

pub(super) fn collect(state: &State, all: &mut Vec<Alert>) {
    let ui = &state.domains.ui.state;
    if catalog::visible(state) {
        catalog::alerts(state, all);
        return;
    }
    if let ViewState::CollectionDetail { collection_id } = ui.view {
        collection(state, collection_id, all);
        return;
    }
    if let Some(words) =
        ui.error_message.as_deref().filter(|s| !s.trim().is_empty())
    {
        let alert = Alert::new("Library", words)
            .on_close("library-dismiss-error", FeedbackMessage::ClearError);
        all.push(if state.scan_monitor.last_error.as_deref() == Some(words) {
            alert.quietly()
        } else {
            alert
        });
    }
    match tenfoot::route(state) {
        Some(tenfoot::Route::Browse(id)) => {
            for (kind, why, retry) in tenfoot::browse::statuses(state, id) {
                let title = match kind {
                    "query" => "The library did not refresh",
                    "summaries" => "Title information is unavailable",
                    _ => "The title did not open",
                };
                let mut alert = Alert::new(title, why).about(id);
                if let Some(retry) = retry {
                    alert = alert.ui(
                        "Retry",
                        format!("browse-retry-{kind}"),
                        retry,
                    );
                }
                all.push(if matches!(kind, "query" | "summaries") {
                    alert.quietly()
                } else {
                    alert
                });
            }
            return;
        }
        Some(tenfoot::Route::Home) => return home(state, all),
        _ => {}
    }
    match ui.scope {
        Scope::Home => home(state, all),
        Scope::BrowseAll
            if all_libraries::applied(state).is_some()
                && all_libraries::retained(state).error.is_some() =>
        {
            all.push(
                Alert::new(
                    "Your libraries were not refreshed",
                    "What you see may be out of date.",
                )
                .ui(
                    "Try again",
                    "browse-retry-refresh",
                    LibraryUiMessage::RetryAllLibraries,
                )
                .quietly(),
            );
        }
        Scope::Collections => {
            if let Some(tab) = collections::collections_tab(state)
                && !tab.summaries.is_empty()
                && let CollectionsLoadState::Error(why) = &tab.load_state
            {
                all.push(
                    Alert::new("The collections did not load again", why)
                        .ui("Try again", "collection-retry", M::Retry)
                        .quietly(),
                );
            }
        }
        _ => {}
    }
}

fn home(state: &State, all: &mut Vec<Alert>) {
    if home_rows::snapshot(state).is_some()
        && state.domains.ui.state.home_rows.layout.error.is_some()
    {
        all.push(
            Alert::new(
                "Home was not refreshed",
                "What you see may be out of date.",
            )
            .ui(
                "Try again",
                "home-refresh",
                LibraryUiMessage::HomeRows(runtime::Message::RetryLayout),
            )
            .quietly(),
        );
    }
}

pub(crate) fn collection(
    state: &State,
    id: CollectionId,
    all: &mut Vec<Alert>,
) {
    let Some(tab) = collections::collections_tab(state) else {
        return;
    };
    let workspace = tab.workspaces.get(&id);
    if let Some(w) = workspace
        && let Some(why) = w.error.as_deref()
    {
        let (title, why, name, again) = if w.is_editing() {
            ("Nothing was changed", why, "Reload", M::Retry)
        } else if w.lacks_saved_titles() {
            (
                "The changes are saved, but not shown yet",
                why.strip_prefix("Saved. ").unwrap_or(why),
                "Try again",
                M::ReadSavedTitles(id),
            )
        } else {
            let title = "The collection cannot be edited right now";
            if why == EDIT_SOURCE_CHANGED {
                (title, why, "Reload", M::Retry)
            } else {
                (title, why, "Try again", M::LoadEditSnapshot(id))
            }
        };
        let alert = Alert::new(title, why).about(id).ui(
            name,
            "collection-reload",
            again,
        );
        all.push(if w.is_editing() {
            alert
        } else {
            alert.quietly()
        });
    }
    let items = tab.item_states.get(&id);
    if let Some(items) = items
        && let CollectionItemsLoadState::Error(why) = &items.load_state
        && (state.interface_mode.is_tenfoot()
            || workspace
                .and_then(|w| w.library_input())
                .is_some_and(|input| !input.rows.is_empty()))
    {
        let title = if items.has_more() {
            "The next titles did not load"
        } else {
            "The titles did not load"
        };
        all.push(
            Alert::new(title, why)
                .about(id)
                .ui(
                    "Try again",
                    "collection-retry-titles",
                    collections::retry_items(id, items),
                )
                .quietly(),
        );
    }
    if let Some(error) = card_summaries::capability_error(state)
        .or_else(|| card_summaries::error(state))
    {
        let again =
            LibraryUiMessage::CardSummaries(card_summaries::Message::Retry);
        all.push(
            Alert::new("Some titles have no picture or details", error)
                .about(id)
                .ui("Try again", "collection-retry-pictures", again)
                .quietly(),
        );
    }
    if let Some(refresh) = tab.refresh_states.get(&id)
        && let Some(detail) = workspace.and_then(|w| w.published())
        && let Some(error) =
            collection_status_summary(&detail.detail, items, Some(refresh))
                .refresh_error
    {
        all.push(
            Alert::new("The collection was not updated", error)
                .about(id)
                .ui(
                    "Try again",
                    "collection-details-retry",
                    M::RefreshMaterialization(id),
                ),
        );
    }
}
