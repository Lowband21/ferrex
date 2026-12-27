//! What a demonstration shows: how much of it there is, and where it is.

use super::below;
use crate::{
    domains::ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    state::State,
};
use ferrex_player_kit::{
    Elide, Ink, Kit, Source, above, action, attention, changes, failed, field,
    label, loading, panel, setting, statement,
};
use iced::{Element, widget::Column};

pub(in super::super) fn demo<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let demo = &state.domains.library.state.demo_controls;
    let send = |message: SettingsUiMessage| UiMessage::from(message);
    let error = demo.error.as_deref();
    let again = action(kit, "Look again")
        .id("settings-demo-refresh")
        .busy(demo.is_loading)
        .on_press(send(SettingsUiMessage::DemoRefreshStatus));
    let Some(folder) = &demo.demo_root else {
        let state = match error {
            Some(error) => {
                failed(kit, "The server shows no demo", error).action(again)
            }
            None => {
                loading(kit, "Asking the server", "Its demo is on the way.")
            }
        };
        return panel(state).into();
    };

    let differs = |now: Option<usize>, wanted: &str| {
        now.is_some_and(|now| wanted.trim() != now.to_string())
    };
    let size = |name: &'static str,
                now: Option<usize>,
                wanted: &'a str,
                typed: fn(String) -> SettingsUiMessage| {
        // A demo without such a library has nothing to size.
        let count = now?;
        let input = field::number(kit, wanted, "titles")
            .id(format!("settings-demo-{name}"))
            .on_input(move |wanted| send(typed(wanted)))
            .on_submit(send(SettingsUiMessage::DemoApplySizing));
        let row = setting(kit, name, input)
            .help(format!("On the server now: {count}"));
        Some(if differs(now, wanted) {
            row.source(Source::Pending)
        } else {
            row.plain()
        })
    };
    let movies = size(
        "Movies",
        demo.movies_current,
        &demo.movies_input,
        SettingsUiMessage::DemoMoviesTargetChanged,
    );
    let series = size(
        "Series",
        demo.series_current,
        &demo.series_input,
        SettingsUiMessage::DemoSeriesTargetChanged,
    );

    let known = |name: &'static str, value: String, help: &'static str| {
        let value = label(kit, value).strong().elide(Elide::Middle).fill();
        setting(kit, name, value).help(help).plain()
    };
    let account = demo.demo_username.clone().unwrap_or_default();
    let libraries = demo.demo_library_ids.len().to_string();
    let rows = Column::new()
        .push(
            statement(kit, "Demo")
                .note("Titles without real films behind them", Ink::Dim)
                .trail(again.bare()),
        )
        .push(movies)
        .push(series)
        .push(known(
            "Media folder",
            folder.display().to_string(),
            "The server keeps the empty files of the demo here.",
        ))
        .push(known(
            "Account",
            account,
            "Whoever tries the demo signs in with it.",
        ))
        .push(known(
            "Libraries",
            libraries,
            "Those that belong to the demo.",
        ));
    let page = super::super::scrolls(state, kit, rows);

    let changed = differs(demo.movies_current, &demo.movies_input)
        || differs(demo.series_current, &demo.series_input);
    let bar = changed.then(|| {
        changes(
            kit,
            "The demo has another size",
            "The server adds or removes titles until it fits.",
            send(SettingsUiMessage::DemoDiscardSizing),
            (!demo.is_updating)
                .then(|| send(SettingsUiMessage::DemoApplySizing)),
        )
        .busy(demo.is_updating)
        .into()
    });
    let error =
        error.map(|error| attention(kit, "That did not work", error).into());
    below(error, above(page, bar))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_test::simulator;

    #[tokio::test(flavor = "current_thread")]
    async fn another_size_waits_until_it_is_applied() {
        let mut state = State::new("http://demo.invalid".into());
        let kit = Kit::new(1.0);
        // Nothing is known yet, so there is nothing to change.
        assert!(simulator(demo(&state, &kit)).find("Movies").is_err());

        let known = &mut state.domains.library.state.demo_controls;
        known.demo_root = Some("/demo".into());
        known.movies_current = Some(12);
        known.movies_input = "12".into();
        let mut page = simulator(demo(&state, &kit));
        assert!(page.find("Movies").is_ok());
        assert!(page.find("Series").is_err(), "it has no such library");
        assert!(page.find("Apply").is_err(), "nothing differs");
        drop(page);

        state.domains.library.state.demo_controls.movies_input = "20".into();
        let mut page = simulator(demo(&state, &kit));
        page.click("Apply").unwrap();
        assert!(matches!(
            page.into_messages().collect::<Vec<_>>().as_slice(),
            [UiMessage::Settings(SettingsUiMessage::DemoApplySizing)]
        ));
    }
}
