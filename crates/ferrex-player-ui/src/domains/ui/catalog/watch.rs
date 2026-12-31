//! Watched status for an individual work, or a confirmed set of episodes.
//! Read and commit use the same subject, grant and preview revision.
use super::*;
use ferrex_player_kit::{Kit, action, dialog, dialog::Dialog};
use ferrex_presentation::watch_actions::{self, WatchScopeKind};

#[derive(Clone, Copy)]
pub enum Input {
    Choose,
    Set(bool),
    Apply,
    Close,
}

#[derive(Default)]
pub(super) enum Panel {
    #[default]
    Hidden,
    Choice,
    Reading(bool),
    Confirm(WatchChange),
    Writing,
}

impl Panel {
    pub(super) fn visible(&self) -> bool {
        !matches!(self, Self::Hidden)
    }
}

pub(super) fn allowed(s: &Surface, t: &CatalogTitle) -> bool {
    s.browser.enabled
        && t.available
        && s.session().is_some_and(|a| a.can_mark_video(&s.grant, t))
}

fn scope(title: &CatalogTitle) -> Option<WatchScopeKind> {
    match title.kind.as_str() {
        "tv.series" => Some(WatchScopeKind::Series),
        "tv.season" => Some(WatchScopeKind::Season),
        _ => None,
    }
}

pub(super) fn action_for(s: &Surface) -> Option<(&'static str, Action)> {
    let d = s.detail.as_ref()?;
    if !allowed(s, &d.summary) {
        return None;
    }
    let (label, input) = if scope(&d.summary).is_some() {
        ("Mark episodes…", Input::Choose)
    } else if d.media.as_ref()?.viewer.as_ref()?.finished {
        ("Mark unwatched", Input::Set(false))
    } else {
        ("Mark watched", Input::Set(true))
    };
    Some((label, Action::Mark(input)))
}

pub(super) fn act(s: &mut Surface, input: Input) -> Task<DomainMessage> {
    if matches!(input, Input::Close) {
        if s.watch.visible() && !matches!(s.watch, Panel::Writing) {
            s.watch = Panel::Hidden;
            s.busy = false;
            s.nav.refresh();
            return s.art();
        }
        return Task::none();
    }
    let Some(title) = s
        .detail
        .as_ref()
        .map(|d| d.summary.clone())
        .filter(|t| allowed(s, t))
    else {
        return Task::none();
    };
    if s.busy
        || !s.local_video()
        || s.lists.visible
        || s.editor.visible
        || s.transfer.visible
        || s.room_controls
    {
        return Task::none();
    }
    let batch = scope(&title).is_some();
    let (watched, preview) = match (input, &s.watch) {
        (Input::Choose, Panel::Hidden) if batch => {
            s.watch = Panel::Choice;
            s.reviewing = false;
            s.nav.refresh();
            s.notice = None;
            return Task::none();
        }
        (Input::Set(on), Panel::Choice) if batch => (on, None),
        (Input::Set(on), Panel::Hidden)
            if !batch
                && s.detail
                    .as_ref()
                    .and_then(|d| d.media.as_ref()?.viewer.as_ref())
                    .is_some_and(|v| v.finished != on) =>
        {
            (on, None)
        }
        (Input::Apply, Panel::Confirm(plan)) if plan.changed > 0 => {
            (plan.watched, Some(plan.clone()))
        }
        _ => return Task::none(),
    };
    s.reviewing = false;
    s.nav.refresh();
    s.notice = None;
    s.busy = true;
    s.changing = preview.is_some();
    s.watch = if s.changing {
        Panel::Writing
    } else {
        Panel::Reading(watched)
    };
    let token = s.token();
    let conn = s.connection.clone();
    let grant = s.grant.clone();
    Task::perform(
        async move {
            conn.video_watch(&grant, &title, watched, preview.as_ref())
                .await
        },
        move |result| msg(Message::Marked(token, Box::new(result))),
    )
}

/// The active season may still be the same after a single mark or
/// a batch update from another device. Its badges need the new viewer facts.
pub(super) fn status_changed(
    before: &CatalogDetail,
    after: &CatalogDetail,
) -> bool {
    let status = |page: &CatalogDetail| {
        let facts = page.overview.as_ref();
        (
            facts.map(|o| o.watched),
            facts
                .and_then(|o| o.following.as_ref())
                .map(|next| next.item),
            page.media
                .as_ref()
                .and_then(|m| m.viewer.as_ref())
                .map(|v| v.finished),
        )
    };
    before.summary.target == after.summary.target
        && status(before) != status(after)
}

pub(super) fn received(
    state: &mut State,
    result: Result<WatchChange, HistoryError>,
) -> DomainUpdateResult {
    let Some(s) = state.catalog.surface.as_mut() else {
        return none();
    };
    let writing = matches!(s.watch, Panel::Writing);
    if !s.busy || !(writing || matches!(s.watch, Panel::Reading(_))) {
        return none();
    }
    s.busy = false;
    s.changing = false;
    // Even an unconfirmed write may have applied on the server.
    s.inline.revalidate |= writing;
    let response = match result {
        Ok(reply) => reply,
        Err(e) => {
            s.watch = Panel::Hidden;
            if matches!(
                e.failure,
                HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
                    | HistoryFailure::Reauthentication
                    | HistoryFailure::Missing
                    | HistoryFailure::Gone
            ) {
                return failure(state, e);
            }
            s.notice=Some(if matches!(e.failure,HistoryFailure::Conflict){
                "The selection changed. Check the updated watch status before trying again."
            }else if writing && e.delivery==ferrex_player_api::history::Delivery::Uncertain {
                "The server didn’t confirm the change. Check the updated status before trying again."
            }else{"Couldn’t change watched status. Check your connection and try again."}.into());
            let refresh = s.on_route().unwrap_or_default();
            if writing {
                feed::invalidate(&mut state.catalog)
            }
            return done(refresh);
        }
    };
    if let Panel::Reading(requested) = s.watch {
        if response.watched != requested {
            s.watch = Panel::Hidden;
            return done(s.on_route().unwrap_or_default());
        }
        let batch = s
            .detail
            .as_ref()
            .is_some_and(|d| scope(&d.summary).is_some());
        let changes = response.changed > 0;
        s.watch = Panel::Confirm(response);
        if !batch && changes {
            return done(act(s, Input::Apply));
        }
        return none();
    }
    s.watch = Panel::Hidden;
    let refresh = s.on_route().unwrap_or_default();
    feed::invalidate(&mut state.catalog);
    done(refresh)
}

pub(super) fn question<'a>(
    k: &Kit,
    s: &'a Surface,
) -> Option<Dialog<'a, UiMessage>> {
    let title = &s.detail.as_ref()?.summary;
    let send = |input| s.click(Action::Mark(input));
    let cancel = || send(Input::Close);
    let close = |label: &'static str| {
        action(k, label).id("mark-cancel").on_press(cancel())
    };
    let ask = match &s.watch {
        Panel::Hidden => return None,
        Panel::Choice => {
            let kind = scope(title)?;
            let choose = |on, id: &'static str| {
                action(k, watch_actions::action_label(kind, on))
                    .id(id)
                    .on_press(send(Input::Set(on)))
            };
            dialog(k,"Watched status",cancel())
                .say(format!("How should Ferrex mark the episodes of “{}” for your account?",title.title))
                .action(close("Cancel")).action(choose(false,"mark-off"))
                .action(choose(true,"mark-on")).starts_on("mark-cancel").width(600.)
        }
        Panel::Reading(_) => dialog(k, "Watched status", cancel())
            .waits("Checking the current status…"),
        Panel::Writing => {
            dialog(k, "Watched status", cancel()).waits("Saving…")
        }
        Panel::Confirm(plan) => {
            let status = if plan.watched { "watched" } else { "unwatched" };
            let label = if plan.watched {
                "Mark watched"
            } else {
                "Mark unwatched"
            };
            if plan.changed == 0 {
                let words = if plan.resolved == 0 {
                    "There’s nothing available to mark.".to_string()
                } else {
                    format!("Everything in this selection is already {status}.")
                };
                dialog(k, "No changes", cancel())
                    .say(words)
                    .action(close("Close"))
                    .starts_on("mark-cancel")
            } else {
                let title = format!(
                    "Mark {} {} {status}?",
                    plan.changed,
                    if plan.changed == 1 {
                        "episode"
                    } else {
                        "episodes"
                    }
                );
                let note = format!(
                    "{} of {} available episodes will change for your account. This includes specials. Films and saved playback positions stay as they are.",
                    plan.changed, plan.resolved
                );
                dialog(k, title, cancel())
                    .say(note)
                    .action(close("Cancel"))
                    .action(
                        action(k, label)
                            .lead()
                            .id("mark-confirm")
                            .on_press(send(Input::Apply)),
                    )
                    .starts_on("mark-cancel")
            }
        }
    };
    Some(ask)
}
