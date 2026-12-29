//! The pages that belong to the person or to this app.

mod appearance;
mod connection;
#[cfg(feature = "demo")]
mod demo;
mod devices;
mod performance;
mod playback;
mod posters;
mod profile;
mod sign_in;

pub(super) use appearance::appearance;
pub(super) use connection::connection;
#[cfg(feature = "demo")]
pub(super) use demo::demo;
pub(super) use devices::{details, devices, question};
pub(super) use performance::performance;
pub(super) use playback::{leaving_story, playback};
pub(super) use posters::posters;
pub(super) use profile::profile;
pub(super) use sign_in::sign_in;

use crate::{
    domains::{
        settings::{tuning::Tuning, workspace},
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    infra::runtime_config::RuntimeConfig,
};
use ferrex_player_kit::{
    Icon, Kit, Source, empty, label, loading, panel, setting,
    setting::Setting,
    slider::{Slider, slider},
    space,
};
use iced::{Alignment, Element, Length, widget::Row};

fn account(message: workspace::Message) -> UiMessage {
    SettingsUiMessage::Workspace(message).into()
}

/// The placeholder for a page that depends on a reply.
fn awaited<'a>(
    kit: &Kit,
    workspace: &workspace::Workspace,
    icon: Icon,
    [soon, missing]: [&'static str; 2],
) -> Element<'a, UiMessage> {
    if workspace.busy || workspace.error.is_none() {
        return panel(loading(kit, "Asking the server", soon)).into();
    }
    let words = "The server has to answer before it can be shown.";
    panel(empty(kit, icon, missing, words)).into()
}

/// Says that a setting was changed, with the way back, or that it has its
/// usual value.
fn changed<'a>(
    row: Setting<'a, UiMessage>,
    undo: Option<UiMessage>,
) -> Setting<'a, UiMessage> {
    match undo {
        Some(undo) => row.source(Source::Here).undo(undo),
        None => row,
    }
}

/// A slider with its amount in words beside it, which may be as long as
/// "0.55 titles/s".
fn measured<'a>(
    kit: &Kit,
    slider: impl Into<Element<'a, UiMessage>>,
    amount: String,
) -> Element<'a, UiMessage> {
    Row::new()
        .push(slider)
        .push(label(kit, amount).right().width(kit.px(92.0)))
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// The slider of an amount, which is kept once it is settled.
fn tuner<'a>(
    kit: &Kit,
    config: &RuntimeConfig,
    tuning: &'static Tuning,
) -> Slider<'a, UiMessage> {
    let (range, amount) = (tuning.range.clone(), tuning.amount(config));
    let set = move |amount| SettingsUiMessage::Tune(tuning, amount).into();
    slider(kit, range, amount, set)
        .step(tuning.step)
        .rest(tuning.usual())
        .on_release(SettingsUiMessage::Tuned(tuning).into())
}

/// The way back for those of the amounts that somebody set.
fn untuned(
    config: &RuntimeConfig,
    tunings: impl IntoIterator<Item = &'static Tuning>,
) -> Option<UiMessage> {
    let set = tunings.into_iter().filter(|one| one.is_set(config));
    let set: Vec<_> = set.collect();
    (!set.is_empty()).then(|| SettingsUiMessage::Untune(set).into())
}

/// One amount as a row.
fn tuned<'a>(
    kit: &Kit,
    config: &RuntimeConfig,
    tuning: &'static Tuning,
) -> Element<'a, UiMessage> {
    let amount = tuning.say(tuning.amount(config));
    let control = measured(kit, tuner(kit, config, tuning), amount);
    let row = setting(kit, tuning.name, control).help(tuning.help);
    changed(row, untuned(config, [tuning])).into()
}
