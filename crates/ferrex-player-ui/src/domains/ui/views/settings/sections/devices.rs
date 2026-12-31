//! Where the account is signed in.

use super::{account, awaited};
use crate::{
    domains::{
        settings::workspace::{
            Action as Do, DeviceChange, Loaded, Message, Route,
        },
        ui::messages::UiMessage,
    },
    remote,
    state::State,
};
use chrono::{DateTime, Local, Utc};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, cell, dialog, dialog::Dialog, empty,
    entry, facts, field, footer, height, label, paint::Paint, panel, prose,
    ruled, scroll, space, surface, tabs, tone,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row},
};
use serde_json::Value;
use std::borrow::Cow;
use uuid::Uuid;

pub(in super::super) fn devices<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let workspace = &state.domains.settings.workspace;
    let sessions = workspace.route == Route::Sessions;
    let tab = |name, route: Route| {
        let open = workspace.route == route;
        let tab = cell(kit, name).selected(open);
        if open {
            tab
        } else {
            tab.on_press(account(Message::Open(route)))
        }
    };
    let tabs = tabs(
        kit,
        [
            tab("Devices", Route::Devices),
            tab("Signed in now", Route::Sessions),
        ],
    );
    let list = workspace.loaded.data.as_array();
    let page: Element<'a, UiMessage> = match list {
        None => {
            let words = ["The list is on its way.", "The list is missing"];
            awaited(kit, workspace, Icon::MonitorSmartphone, words)
        }
        Some(list) if list.is_empty() => {
            let title = "Nothing is signed in";
            let words = "Devices appear here once somebody signs in on them.";
            panel(empty(kit, Icon::MonitorSmartphone, title, words)).into()
        }
        Some(list) if sessions => {
            let may = !workspace.is_changing();
            let rows = list.iter().enumerate();
            let rows = rows.filter_map(|(i, one)| session(kit, i, one, may));
            super::super::scrolls(state, kit, Column::with_children(rows))
        }
        Some(list) => {
            let loaded = &workspace.loaded;
            let mut known: Vec<_> = list
                .iter()
                .filter_map(|one| Some((id(one)?, one)))
                .collect();
            // What somebody looks for is most likely the device in use, or
            // one that was used a moment ago.
            known.sort_by_key(|(id, one)| {
                let used = last_used(one).map(|at| at.timestamp());
                (!loaded.device_is_current(*id), std::cmp::Reverse(used))
            });
            let chosen = workspace.chosen;
            let rows = known.into_iter().enumerate().map(|(i, (id, one))| {
                device(kit, i, id, one, loaded, chosen == Some(id))
            });
            super::super::scrolls(state, kit, Column::with_children(rows))
        }
    };
    Column::new().push(tabs).push(page).into()
}

fn id(one: &Value) -> Option<Uuid> {
    one["id"].as_str()?.parse().ok()
}

/// The name somebody gave it, or what it is.
fn name(device: &Value) -> &str {
    let name = device["name"].as_str().map(str::trim);
    name.filter(|name| !name.is_empty()).unwrap_or("Device")
}

fn platform(device: &Value) -> (Icon, &str) {
    match device["platform"].as_str().unwrap_or_default() {
        "linux" => (Icon::Monitor, "Linux"),
        "macos" => (Icon::Laptop, "macOS"),
        "windows" => (Icon::Monitor, "Windows"),
        "android" => (Icon::Smartphone, "Android"),
        "ios" => (Icon::Smartphone, "iOS"),
        "tvos" => (Icon::Tv, "tvOS"),
        "webos" => (Icon::Tv, "webOS"),
        "tizen" => (Icon::Tv, "Tizen"),
        "web" => (Icon::Globe, "Browser"),
        "" | "unknown" => (Icon::Monitor, "Not known"),
        other => (Icon::Monitor, other),
    }
}

fn last_used(device: &Value) -> Option<DateTime<Utc>> {
    ["last_activity", "last_seen_at"].iter().find_map(|key| {
        let at = device[*key].as_str()?;
        Some(DateTime::parse_from_rfc3339(at).ok()?.to_utc())
    })
}

/// How long ago something was, as people say it.
fn since(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (now - at).num_minutes();
    let days = {
        let day = |at: DateTime<Utc>| at.with_timezone(&Local).date_naive();
        (day(now) - day(at)).num_days()
    };
    match (minutes, days) {
        (..2, _) => "just now".into(),
        (2..60, _) => format!("{minutes} minutes ago"),
        (_, 0) => {
            format!("today at {}", at.with_timezone(&Local).format("%H:%M"))
        }
        (_, 1) => "yesterday".into(),
        (_, 2..=13) => format!("{days} days ago"),
        _ => format!("on {}", at.with_timezone(&Local).format("%-d %B %Y")),
    }
}

fn device<'a>(
    kit: &Kit,
    index: usize,
    id: Uuid,
    one: &'a Value,
    loaded: &Loaded,
    chosen: bool,
) -> Element<'a, UiMessage> {
    let (sign, _) = platform(one);
    let ended = one["status"] == "revoked";
    let (detail, ink) = if loaded.device_is_current(id) {
        ("This device".to_owned(), Ink::Live)
    } else if ended {
        ("Signed out".to_owned(), Ink::Dim)
    } else {
        let used = last_used(one).map(|at| since(at, Utc::now()));
        let used = used.unwrap_or_else(|| "at a time not known".into());
        (format!("Used {used}"), Ink::Dim)
    };
    let row = entry(kit, name(one))
        .icon(sign)
        .detail(detail, ink)
        .selected(chosen)
        .id(format!("settings-device:{id}"))
        .on_press(account(Message::Choose((!chosen).then_some(id))));
    let row = if index == 0 { row.first() } else { row };
    if loaded.device_is_remembered(id) && !ended {
        row.aside("Trusted", "").into()
    } else {
        row.into()
    }
}

/// Where a sign-in is in use.
fn place(session: &Value) -> (&str, &str) {
    let device = session["device_name"].as_str().unwrap_or("A device");
    let address = session["ip_address"].as_str();
    (device, address.unwrap_or("Address not known"))
}

fn session<'a>(
    kit: &Kit,
    index: usize,
    one: &'a Value,
    may: bool,
) -> Option<Element<'a, UiMessage>> {
    let id = id(one)?;
    let (device, address) = place(one);
    let used = one["last_active"].as_i64();
    let used = used.and_then(|at| {
        // Some servers count in milliseconds.
        let at = if at > 10_000_000_000 { at / 1000 } else { at };
        DateTime::from_timestamp(at, 0)
    });
    let used = used.map(|at| format!("used {}", since(at, Utc::now())));
    let detail = match used {
        Some(used) => format!("{address}, {used}"),
        None => address.to_owned(),
    };
    let words = Column::new()
        .push(label(kit, device).strong().fill())
        .push(label(kit, detail).size(Type::Small).ink(Ink::Dim).fill());
    let out = action(kit, "Sign out")
        .bare()
        .icon(Icon::LogOut)
        .id(format!("settings-session:{id}"))
        .on_press_maybe(
            may.then(|| account(Message::Ask(Do::RevokeSession(id)))),
        );
    let line = Row::new()
        .push(words.width(Length::Fill))
        .push(out)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let row = ruled(kit, line).height(height::ENTRY);
    Some(if index == 0 {
        row.first().into()
    } else {
        row.into()
    })
}

/// The details of the chosen device: its name, and what ends its access.
pub(in super::super) fn details<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, UiMessage>> {
    let workspace = &state.domains.settings.workspace;
    if workspace.route != Route::Devices {
        return None;
    }
    let loaded = &workspace.loaded;
    let id = workspace.chosen?;
    let one = loaded.device(id)?;
    let (_, platform) = platform(one);
    let used = last_used(one).map(|at| since(at, Utc::now()));
    let ended = one["status"] == "revoked";
    let access = match (ended, loaded.device_is_remembered(id)) {
        (true, _) => "Signed out",
        (false, true) => "Signed in, and trusted",
        (false, false) => "Signed in",
    };
    let known = facts(
        kit,
        [
            ("System", platform.into()),
            ("Used", used.map_or("Not known".into(), Cow::from)),
            ("Access", access.into()),
            // Two devices can have the same name.
            ("Number", number(loaded, id).into()),
        ],
    );

    let key = id.to_string();
    let draft = state.remote.device_name_draft(&key, name(one));
    let rename = {
        let key = key.clone();
        move |name| {
            UiMessage::Remote(remote::Message::DeviceNameDraft {
                id: key.clone(),
                name,
            })
        }
    };
    let save = UiMessage::Remote(remote::Message::SaveDeviceName(key));
    let differs = draft.trim() != name(one) && !draft.trim().is_empty();
    let rename = Row::new()
        .push(
            field::text(kit, draft)
                .id("settings-device-name")
                .on_input(rename)
                .on_submit(save.clone())
                .width(Length::Fill),
        )
        .push(action(kit, "Rename").on_press_maybe(differs.then_some(save)))
        .spacing(kit.px(space::SMALL));

    let words = if loaded.device_is_current(id) {
        "This is the device you use now. Whatever ends its access signs you \
         out here."
    } else {
        "Sign out ends its access and keeps it on the list. Forget also \
         makes it ask for your password next time. Remove takes it off the \
         list and frees its name."
    };
    let content = Column::new()
        .push(known)
        .push(rename)
        .push(prose(kit, words, Type::Small, Ink::Dim))
        .spacing(kit.px(space::EDGE));
    let content = surface(Paint::none(), content)
        .padding(kit.pad(16.0, space::EDGE))
        .width(Length::Fill);

    let ask = |change| account(Message::Ask(Do::ChangeDevice(id, change)));
    let may = !workspace.is_changing();
    let mut steps = vec![
        action(kit, "Remove")
            .danger()
            .on_press_maybe(may.then(|| ask(DeviceChange::Remove))),
    ];
    if !ended {
        if loaded.device_is_remembered(id) {
            steps.push(
                action(kit, "Forget").on_press_maybe(
                    may.then(|| ask(DeviceChange::ForgetTrust)),
                ),
            );
        }
        steps.push(
            action(kit, "Sign out")
                .on_press_maybe(may.then(|| ask(DeviceChange::Revoke))),
        );
    }
    let all = Column::new()
        .push(bar(kit, name(one)))
        .push(scroll(kit, content))
        .push(footer(kit, steps));
    Some(surface(Paint::fill(tone::raised()), all).fill().into())
}

/// What has to be answered before a device or a sign-in loses its access.
pub(in super::super) fn question<'a>(
    state: &State,
    kit: &Kit,
) -> Option<Dialog<'a, UiMessage>> {
    let workspace = &state.domains.settings.workspace;
    let loaded = &workspace.loaded;
    let (which, (title, consequence, yes)) = match workspace.confirm? {
        Do::RevokeSession(id) => {
            let which = loaded.device(id).map(place);
            let which = which.map(|(device, at)| format!("{device}, {at}"));
            let words = "It has to sign in again. All others stay signed in.";
            (which, ("Sign it out?", words.to_owned(), "Sign out"))
        }
        Do::ChangeDevice(id, change) => {
            let name = loaded.device(id).map_or("Device", name);
            let which = format!("{name}, {}", number(loaded, id));
            (Some(which), ending(loaded, id, change))
        }
    };
    let mut dialog = dialog(kit, title, account(Message::Cancel));
    // Names occur twice in such lists, so it says which one is meant.
    if let Some(which) = which {
        dialog = dialog.push(label(kit, which).strong().fill());
    }
    let dialog = dialog
        .say(consequence)
        .action(
            action(kit, "Cancel")
                .id("settings-cancel")
                .on_press(account(Message::Cancel)),
        )
        .action(
            action(kit, yes)
                .danger()
                .id("settings-confirm")
                .on_press(account(Message::Execute)),
        )
        .starts_on("settings-cancel");
    Some(dialog)
}

/// The words of the question for a device: its title, what happens, and the
/// name of the button.
fn ending(
    loaded: &Loaded,
    id: Uuid,
    change: DeviceChange,
) -> (&'static str, String, &'static str) {
    let here = if loaded.device_is_current(id) {
        " It is the device you use now, so you will be signed out here."
    } else if loaded.current_device_session_id.is_none() {
        " If it is the device you use now, you will be signed out here."
    } else {
        ""
    };
    let (title, consequence, yes) = match change {
        DeviceChange::Revoke => (
            "Sign this device out?",
            "It has to sign in again. It stays on the list and keeps its \
             name.",
            "Sign out",
        ),
        DeviceChange::ForgetTrust => (
            "Forget this device?",
            "It is signed out, and it asks for the password next time.",
            "Forget",
        ),
        DeviceChange::Remove => (
            "Remove this device?",
            "It is signed out and leaves the list. Another one can take its \
             name.",
            "Remove",
        ),
    };
    (title, format!("{consequence}{here}"), yes)
}

/// The end of its number, which differs between devices. Numbers start with
/// the time they were given, so their beginnings are alike.
fn number(loaded: &Loaded, id: Uuid) -> String {
    let whole = id.simple().to_string();
    let end = &whole[20..];
    let all = loaded.data.as_array().into_iter().flatten();
    let others = all.filter_map(self::id).filter(|other| *other != id);
    let mut others = others.map(|other| other.simple().to_string());
    if others.any(|other| other.ends_with(end)) {
        id.to_string()
    } else {
        format!("…{end}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_of_devices_differ_and_do_not_depend_on_their_order() {
        let ids: [Uuid; 3] = [
            "01a15769-3782-79f3-8406-dca072b6cff5",
            "01a15769-3782-79f3-8406-123456789abc",
            "01a15769-3782-79f3-9999-dca072b6cff5",
        ]
        .map(|id| id.parse().unwrap());
        let mut loaded = Loaded {
            data: json!([{"id": ids[0]}, {"id": ids[1]}]),
            ..Default::default()
        };
        let [first, second] = [ids[0], ids[1]].map(|id| number(&loaded, id));
        assert_ne!(first, second);
        loaded.data.as_array_mut().unwrap().reverse();
        assert_eq!(number(&loaded, ids[0]), first);
        // Where the ends are alike, the whole number is needed.
        let third = json!({"id": ids[2]});
        loaded.data.as_array_mut().unwrap().push(third);
        assert_eq!(number(&loaded, ids[0]), ids[0].to_string());
        assert_eq!(number(&loaded, ids[2]), ids[2].to_string());
    }

    #[test]
    fn ending_access_warns_whoever_would_be_signed_out() {
        let [current, other] = [Uuid::new_v4(), Uuid::new_v4()];
        let mut loaded = Loaded {
            data: json!([{"id": current}, {"id": other}]),
            ..Default::default()
        };
        for change in [
            DeviceChange::Revoke,
            DeviceChange::ForgetTrust,
            DeviceChange::Remove,
        ] {
            for (known, asked, warns) in [
                (Some(current), current, true),
                (Some(current), other, false),
                (None, other, true),
            ] {
                loaded.current_device_session_id = known;
                let (_, words, _) = ending(&loaded, asked, change);
                assert_eq!(words.contains("signed out here"), warns);
            }
        }
    }

    #[test]
    fn times_are_said_as_people_say_them() {
        let now = Local::now().date_naive().and_hms_opt(12, 0, 0).unwrap();
        let now = now.and_local_timezone(Local).unwrap().to_utc();
        let ago =
            |minutes| since(now - chrono::Duration::minutes(minutes), now);
        assert_eq!(ago(0), "just now");
        assert_eq!(ago(5), "5 minutes ago");
        assert_eq!(ago(120), "today at 10:00");
        assert_eq!(ago(20 * 60), "yesterday");
        assert_eq!(ago(3 * 24 * 60), "3 days ago");
        assert!(ago(40 * 24 * 60).starts_with("on "));
    }
}
