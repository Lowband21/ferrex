use super::Alert;
use crate::{
    domains::ui::channels::{
        self, ChannelsMessage as C,
        authoring::personal::{
            self, Message, WritePayload,
            model::{Route, WritePhase},
        },
        personal_playback,
    },
    state::State,
};

pub(super) fn collect(state: &State, all: &mut Vec<Alert>) {
    let channels = &state.domains.ui.state.channels;
    if channels.broadcast.open {
        channels.broadcast.alerts(all);
        return;
    }
    if channels::playback_recovery_available(state) {
        let playback = &channels.personal_playback;
        let id = if state.interface_mode.is_tenfoot() {
            "tenfoot-channel-original-retry"
        } else {
            "channel-playback-again"
        };
        all.push(
            Alert::new(
                "Playback was not confirmed",
                playback.recovery_message(),
            )
            .ui(
                "Retry original action",
                id,
                C::PersonalPlayback(personal_playback::Message::Retry),
            ),
        );
    }
    if channels.personal_finite {
        let preview = if channels.reviewing_saved_order().is_some() {
            channels
                .definitions
                .iter()
                .find(|d| Some(d.id) == channels.selected)
                .map(|d| &d.preview)
        } else {
            channels.review_preview()
        };
        if let Some(preview) = preview
            && let Some(alert) =
                Alert::warnings("Check the lineup", &preview.warnings)
        {
            all.push(alert.about(preview.preview_id).quietly());
        }
        if !channels.busy
            && let Some(error) = &channels.error
        {
            let mut alert = Alert::new("Channel lineup", error);
            if channels.commands.pending.is_none()
                && channels.save_attempt.is_none()
            {
                alert = alert.quietly();
            }
            if channels.commands.pending.is_some() {
                alert = alert.ui(
                    "Retry original action",
                    "channel-retry",
                    C::RetryCommand,
                );
            }
            all.push(alert);
        }
        for words in [&channels.preview_notice, &channels.runtime_notice]
            .into_iter()
            .flatten()
        {
            all.push(Alert::new("Channel lineup", words).quietly());
        }
        return;
    }
    let p = &channels.personal;
    let route = &p.presentation.route;
    if let Some((id, forecast)) = personal::visible_forecast(p)
        && let Some(alert) = Alert::warnings(
            "Schedule preview",
            forecast.notices.iter().map(|notice| &notice.message),
        )
    {
        all.push(alert.about(id).quietly());
    }
    if matches!(route, Route::Directory)
        && !channels.busy
        && channels.commands.pending.is_none()
    {
        for save in channels.guide_save_checks() {
            let why = format!(
                "Review the order of “{}” before retrying.",
                save.preview.request.title
            );
            let check = Message::Guide(
                personal::guide::Action::CheckLineupSave(save.id),
            );
            all.push(
                Alert::new("A lineup save needs checking", why)
                    .quietly()
                    .about(save.id)
                    .ui("Check save", "lineup-check", C::Personal(check)),
            );
        }
    }
    if let Route::Board(id) = *route
        && let Some(error) = p.playback_error_for(id)
        && !p.takeover_offered(id)
        && !channels::playback_recovery_available(state)
    {
        let (name, action) = if p.playback_pending.is_some() {
            ("Retry original action", Message::RetryPlayback)
        } else {
            ("Refresh channel", Message::Refresh)
        };
        all.push(
            Alert::new("Channel playback", error.to_string())
                .about(id)
                .ui(name, "board-retry", C::Personal(action)),
        );
    }
    if matches!(
        route,
        Route::Board(_) | Route::Sources(_) | Route::TurnSettings(_)
    ) && let Some(why) = &p.forecast_error
    {
        all.push(
            Alert::new("Couldn’t update upcoming turns", why)
                .quietly()
                .ui("Refresh", "forecast-retry", C::Personal(Message::Refresh)),
        );
    }
    if let Route::WatchRecord(id) = *route
        && let Some(why) = &p.watch_error
    {
        all.push(
            Alert::new("Watch record unavailable", why)
                .quietly()
                .about(id)
                .ui(
                    "Reload watch record",
                    "watch-record-retry",
                    C::Personal(Message::RefreshWatch(id)),
                ),
        );
    }
    for (id, attempt) in &p.writes {
        let relevant = match &attempt.payload {
            WritePayload::Save { draft, .. } => {
                p.draft.as_ref().is_some_and(|d| d.id == draft.id)
            }
            WritePayload::Manual { .. } => {
                matches!(*route, Route::WatchRecord(media) if p.manual_attempt_matches(attempt, media))
            }
            WritePayload::Follow { .. } => {
                matches!(route, Route::Picker(_))
                    && p.preset_follow
                        .is_some_and(|(_, command, _)| command == *id)
            }
        };
        if !relevant
            || matches!(
                attempt.phase,
                WritePhase::Committed | WritePhase::Pending
            )
        {
            continue;
        }
        if attempt.phase == WritePhase::Rejected
            && let WritePayload::Save { draft, .. } = &attempt.payload
            && p.definition_review
                .as_ref()
                .is_some_and(|review| review.draft_id == draft.id)
        {
            all.push(
                Alert::new(
                    "Saved settings changed",
                    "Review them before saving again.",
                )
                .about(id),
            );
            continue;
        }
        let why = attempt
            .failure
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                if attempt.was_uncertain {
                    "This action isn’t confirmed. Retry uses the same request."
                        .into()
                } else {
                    "Couldn’t complete this action.".into()
                }
            });
        let mut alert = Alert::new("Channel update", why).about(id);
        if attempt.phase == WritePhase::Rejected
            && let Route::WatchRecord(media) = *route
        {
            alert = alert.ui(
                "Reload watch record",
                "channel-reload-record",
                C::Personal(Message::RefreshWatch(media)),
            );
        } else if attempt.unresolved()
            || matches!(attempt.payload, WritePayload::Save { .. })
        {
            alert = alert.ui(
                "Retry",
                "channel-write-retry",
                C::Personal(Message::RetryWrite(*id)),
            );
        }
        all.push(alert);
    }
    if let Some(why) = &p.error {
        all.push(Alert::new("Channels", why).quietly().ui(
            "Reload",
            "channels-refresh",
            C::Personal(Message::Refresh),
        ));
    }
    if matches!(p.presentation.route, Route::Builder)
        && let Some(why) = &p.builder.error
    {
        all.push(Alert::new("Channel builder", why).quietly());
    }
    if matches!(p.presentation.route, Route::SourceSettings(..))
        && let Some(why) = &p.selection.error
    {
        all.push(Alert::new("Episode selection", why).quietly());
    }
    if matches!(p.presentation.route, Route::Picker(_)) {
        if let Some(why) = &p.picker_page().error {
            all.push(Alert::new("Search stopped", why).ui(
                "Retry search",
                "channel-search-retry",
                C::Personal(Message::PickerSearch),
            ));
        }
        if personal::standard::following_entry(p)
            && let Some(why) = &p.following.error
        {
            all.push(Alert::new("Following", why).quietly().ui(
                "Check Following",
                "channel-check-following",
                C::Personal(Message::RefreshFollowing),
            ));
        }
    }
}
