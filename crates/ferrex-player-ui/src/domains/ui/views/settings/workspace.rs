//! Production account and delegated user-management presentation.
use crate::{
    domains::{
        settings::workspace::{
            self, Action, DeviceChange, Draft, Message, Route,
        },
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage, theme},
    },
    state::State,
};
use iced::{
    Element, Length,
    widget::{
        Space, button, checkbox, column, container, row, text, text_input,
    },
};
use uuid::Uuid;
fn msg(m: Message) -> UiMessage {
    SettingsUiMessage::Workspace(m).into()
}
fn action<'a>(
    state: &State,
    label: impl Into<String>,
    m: Message,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::views::components::primitives::{
        ControlRole, text_action,
    };
    let sizes = &state.domains.ui.state.size_provider;
    let role = match &m {
        Message::Ask(Action::Save) => ControlRole::Primary,
        Message::Refresh | Message::Back => ControlRole::Quiet,
        _ => ControlRole::Secondary,
    };
    let w = &state.domains.settings.workspace;
    let label = label.into();
    // A recycled list slot must never inherit focus from another account
    // or device. Only route/action identities go into ids, never field data.
    let key = match &m {
        Message::Open(route) => format!("open-{route:?}"),
        Message::Ask(action) => format!("ask-{action:?}"),
        _ => label.clone(),
    };
    let id = format!("settings-{:?}-{key}", w.route);
    text_action(sizes, label, id, (!w.busy).then(|| msg(m)), role)
}
fn device_name(device: &serde_json::Value) -> &str {
    device["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Device")
}
fn device_identifier(loaded: &workspace::Loaded, id: Uuid) -> String {
    // UUIDv7 prefixes describe creation time, so use the random suffix.
    let compact = id.simple().to_string();
    let suffix = &compact[20..];
    let collision = loaded.data.as_array().into_iter().flatten().any(|v| {
        v["id"]
            .as_str()
            .and_then(|v| v.parse::<Uuid>().ok())
            .is_some_and(|other| {
                other != id && other.simple().to_string().ends_with(suffix)
            })
    });
    if collision {
        id.to_string()
    } else {
        format!("…{suffix}")
    }
}
fn device_activity(device: &serde_json::Value) -> String {
    ["last_activity", "last_seen_at"]
        .iter()
        .find_map(|key| {
            device[*key].as_str().and_then(|value| {
                chrono::DateTime::parse_from_rfc3339(value).ok()
            })
        })
        .map(|time| {
            format!(
                "Last active {}",
                time.with_timezone(&chrono::Utc)
                    .format("%Y-%m-%d %H:%M UTC")
            )
        })
        .unwrap_or_else(|| "Last active unavailable".into())
}
fn device_identity<'a>(
    state: &State,
    id: Uuid,
    confirmation: bool,
) -> Element<'a, UiMessage> {
    let loaded = &state.domains.settings.workspace.loaded;
    let fonts = state.domains.ui.state.size_provider.font;
    let Some(device) = loaded.device(id) else {
        return column![
            text(format!("Device ID {id}"))
                .size(fonts.body)
                .wrapping(text::Wrapping::WordOrGlyph),
            text("Device details are no longer in the loaded list.")
                .size(fonts.caption)
        ]
        .spacing(8)
        .into();
    };
    let name = device_name(device);
    let mut info = column![
        text(name.to_owned())
            .size(fonts.body_lg)
            .wrapping(text::Wrapping::WordOrGlyph)
    ]
    .spacing(6);
    if loaded.device_is_current(id) {
        info = info.push(
            text("This device")
                .size(fonts.caption)
                .color(theme::MediaServerTheme::SUCCESS),
        );
    }
    let platform = match device["platform"].as_str().unwrap_or("unknown") {
        "linux" => "Linux",
        "macos" => "macOS",
        "windows" => "Windows",
        "android" => "Android",
        "ios" => "iOS",
        "tvos" => "tvOS",
        "web" => "Web",
        "unknown" | "" => "Platform unavailable",
        other => other,
    };
    let status = device["status"].as_str().unwrap_or("Unknown status");
    info = info
        .push(
            text(format!("{platform} · {status}"))
                .size(fonts.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
        )
        .push(
            text(device_activity(device))
                .size(fonts.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
        );
    let duplicate = loaded
        .data
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| device_name(v) == name)
        .take(2)
        .count()
        > 1;
    if confirmation || duplicate {
        info = info.push(
            text(format!("Device ID {}", device_identifier(loaded, id)))
                .size(fonts.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    info.width(Length::Fill).into()
}
fn device_consequence(
    loaded: &workspace::Loaded,
    id: Uuid,
    change: DeviceChange,
) -> String {
    let mut result = match change {
        DeviceChange::Revoke => "End this device’s sessions. It will stay on the list and keep its name.",
        DeviceChange::ForgetTrust => "Forget this account’s remembered trust on the device and end its sessions there.",
        DeviceChange::Remove => "Remove this device from your account and free its name. Any active sessions on it will end.",
    }.to_owned();
    if loaded.device_is_current(id) {
        result.push_str(" Your current session will end. Sign in with your password to continue.");
    } else if loaded.current_device_session_id.is_none() {
        result
            .push_str(" If you are using this device, you will be signed out.");
    }
    result
}
fn field<'a>(
    state: &State,
    d: &Draft,
    key: &str,
    label: &str,
) -> Element<'a, UiMessage> {
    let key = key.to_owned();
    let input = text_input(label, d.text(&key))
        .id(workspace::field_id(&key))
        .size(state.domains.ui.state.size_provider.font.body)
        .padding(state.domains.ui.state.size_provider.scale(10.))
        .style(theme::TextInput::form(state.interface_mode.is_tenfoot()));
    let input = if state.domains.settings.workspace.busy {
        input
    } else {
        input.on_input(move |v| msg(Message::Edit(key.clone(), v)))
    };
    column![
        text(label.to_owned())
            .size(state.domains.ui.state.size_provider.font.caption),
        input
    ]
    .spacing(6)
    .into()
}
fn flag<'a>(
    state: &State,
    d: &Draft,
    key: &str,
    label: impl Into<String>,
) -> Element<'a, UiMessage> {
    let key = key.to_owned();
    let c = checkbox(d.flag(&key))
        .label(label.into())
        .text_size(state.domains.ui.state.size_provider.font.body)
        .style(theme::Checkbox::style());
    if state.domains.settings.workspace.busy {
        c.into()
    } else {
        c.on_toggle(move |v| msg(Message::Edit(key.clone(), v.to_string())))
            .into()
    }
}
fn secret<'a>(
    state: &State,
    label: &str,
    value: &str,
    kind: u8,
) -> Element<'a, UiMessage> {
    let input = text_input(label, value)
        .id(workspace::field_id(match kind {
            0 => "password",
            1 => "confirm_password",
            _ => "current_password",
        }))
        .secure(true)
        .size(state.domains.ui.state.size_provider.font.body)
        .padding(state.domains.ui.state.size_provider.scale(10.))
        .style(theme::TextInput::form(state.interface_mode.is_tenfoot()));
    let input = if state.domains.settings.workspace.busy {
        input
    } else {
        input.on_input(move |s| {
            msg(match kind {
                0 => Message::Password(s),
                1 => Message::ConfirmPassword(s),
                _ => Message::CurrentPassword(s),
            })
        })
    };
    // Enter on the final secret field opens the same confirmation as Save.
    // Bind the callback to the rendered account/page/modal lifetime.
    let input = if kind == 1 && !state.domains.settings.workspace.busy {
        input.on_submit(msg(Message::SubmitFromField(
            state.focus.input_generation(),
        )))
    } else {
        input
    };
    column![
        text(label.to_owned())
            .size(state.domains.ui.state.size_provider.font.caption),
        input
    ]
    .spacing(6)
    .into()
}
fn roles<'a>(state: &State, d: &Draft) -> Element<'a, UiMessage> {
    let w = &state.domains.settings.workspace;
    let mut c = column![
        text("Roles").size(state.domains.ui.state.size_provider.font.body_lg)
    ]
    .spacing(8);
    for role in &w.loaded.roles {
        let id = role.id;
        let ch = checkbox(d.selected.contains(&id))
            .label(role.name.clone())
            .text_size(state.domains.ui.state.size_provider.font.body)
            .style(theme::Checkbox::style());
        c = c.push(if w.busy {
            ch
        } else {
            ch.on_toggle(move |v| msg(Message::Select(id, v)))
        });
    }
    c.into()
}
pub fn view(state: &State) -> Element<'_, UiMessage> {
    let w = &state.domains.settings.workspace;
    let d = w.draft();
    let fonts = state.domains.ui.state.size_provider.font;
    let title = match &w.route {
        Route::Profile => "Profile".into(),
        Route::Users => "Users".into(),
        Route::User(None) => "Create account".into(),
        Route::User(Some(id)) => w
            .loaded
            .users
            .iter()
            .find(|u| u.id == *id)
            .map(|u| u.display_name.clone())
            .unwrap_or("Account".into()),
        Route::Roles => "Roles".into(),
        Route::Content(_) => "Library access".into(),
        Route::Permissions(_) => "Permission overrides".into(),
        Route::Sessions(_) => "Sessions".into(),
        Route::Devices => "Devices".into(),
        Route::Playback => "Playback".into(),
        Route::Policy => "Server security".into(),
        Route::Discovery => "Collection builder model".into(),
    };
    let sizes = &state.domains.ui.state.size_provider;
    let mut heading = row![]
        .align_y(iced::Alignment::Center)
        .spacing(sizes.spacing.sm);
    // The global Back action already leaves the root settings screen.
    if !w.stack.is_empty() || state.interface_mode.is_tenfoot() {
        heading = heading.push(action(state, "Back", Message::Back));
    }
    let mut c = column![
        heading
            .push(
                text(title)
                    .font(super::heading())
                    .size(fonts.title_lg)
                    .shaping(text::Shaping::Advanced)
                    .width(Length::Fill)
            )
            .push(
                // That page refreshes itself.
                (w.route != Route::Playback).then(|| action(
                    state,
                    "Refresh",
                    Message::Refresh
                ))
            )
    ]
    .spacing(sizes.spacing.md)
    .padding(sizes.scale(12.))
    .max_width(sizes.scale(match w.route {
        Route::Playback => super::server_playback::MAX_WIDTH,
        _ => 820.,
    }));
    // Fixed feedback slots prevent an asynchronous status/error from moving
    // the form's widget-tree position and losing input focus.
    let mut feedback = Vec::new();
    for (value, color) in [
        (
            w.busy.then_some("Checking server…"),
            theme::MediaServerTheme::TEXT_SECONDARY,
        ),
        (w.error.as_deref(), theme::MediaServerTheme::ERROR),
        (w.notice.as_deref(), theme::MediaServerTheme::TEXT_SECONDARY),
    ] {
        let slot: Element<'_, UiMessage> = if let Some(value) = value {
            text(value).size(fonts.body).color(color).into()
        } else {
            Space::new().height(0).into()
        };
        feedback.push(container(slot).into());
    }
    c = c.push(
        iced::widget::Column::from_vec(feedback)
            .width(Length::Fill)
            .spacing(if w.busy || w.error.is_some() || w.notice.is_some() {
                6
            } else {
                0
            }),
    );
    if let Some(id) = w.route.account_id() {
        c = c.push(
            text(w.account_label(id))
                .size(fonts.body)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
        );
    }
    if matches!(w.route, Route::Playback | Route::Policy | Route::Discovery)
        && workspace::broad_admin(state)
    {
        c = c.push(
            row![
                action(state, "Playback", Message::Open(Route::Playback)),
                action(state, "Security", Message::Open(Route::Policy)),
                action(
                    state,
                    "Collection builder",
                    Message::Open(Route::Discovery)
                ),
            ]
            .spacing(8),
        );
    }
    match &w.route {
        Route::Profile => {
            c = c.push(
                text(
                    w.loaded.data["username"]
                        .as_str()
                        .unwrap_or("Your account")
                        .to_owned(),
                )
                .size(fonts.body)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
            );
            c = c.push(field(state, &d, "display_name", "Display name"));
            c = c.push(
                text("Change password (optional)")
                    .font(super::heading())
                    .size(fonts.body_lg),
            );
            c = c
                .push(secret(state, "Current password", &w.current_password, 2))
                .push(secret(state, "New password", &w.password, 0))
                .push(secret(
                    state,
                    "Confirm new password",
                    &w.confirm_password,
                    1,
                ));
            c=c.push(text("Changing your password signs out your sessions. Passwords are cleared after submission.").size(fonts.caption).color(theme::MediaServerTheme::TEXT_SECONDARY));
            let logout: UiMessage = SettingsUiMessage::Logout.into();
            c = c.push(row![
                action(state, "Save profile", Message::Ask(Action::Save)),
                action(state, "Sessions", Message::Open(Route::Sessions(None))),
                crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                    button(text("Log out").size(fonts.caption))
                        .padding([sizes.scale(10.),sizes.spacing.md])
                        .style(theme::Button::Destructive.style())
                        .on_press(logout.clone()),
                    logout, sizes.scale, "settings-log-out"),
            ].spacing(sizes.spacing.sm).wrap());
        }
        Route::Users => {
            let mut tools = row![].spacing(8);
            if workspace::allowed(state, "users:create") {
                tools = tools.push(action(
                    state,
                    "Create account",
                    Message::Open(Route::User(None)),
                ));
            }
            if workspace::allowed(state, "users:manage_roles") {
                tools = tools.push(action(
                    state,
                    "Roles",
                    Message::Open(Route::Roles),
                ));
            }
            c = c.push(tools);
            c = c.push(
                text_input("Search accounts", &w.search)
                    .id(workspace::field_id("search"))
                    .size(fonts.body)
                    .padding(sizes.scale(10.))
                    .style(theme::TextInput::form(
                        state.interface_mode.is_tenfoot(),
                    ))
                    .on_input(|s| msg(Message::Search(s))),
            );
            if w.loaded.users.is_empty() && !w.busy {
                c = c.push(text("No accounts to display.").size(fonts.body));
            }
            for u in w.loaded.users.iter().filter(|u| {
                format!("{} {}", u.username, u.display_name)
                    .to_lowercase()
                    .contains(&w.search.to_lowercase())
            }) {
                c = c.push(
                    container(
                        column![
                            text(u.display_name.clone()).size(fonts.body_lg),
                            text(format!(
                                "{} · {} · {}",
                                u.username,
                                u.roles.join(", "),
                                if u.is_active { "Active" } else { "Inactive" }
                            ))
                            .size(fonts.caption)
                            .color(theme::MediaServerTheme::TEXT_SECONDARY),
                            action(
                                state,
                                "Open account",
                                Message::Open(Route::User(Some(u.id)))
                            )
                        ]
                        .spacing(8),
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .style(theme::Container::Card.style()),
                );
            }
        }
        Route::User(id) => {
            let can_edit = workspace::allowed(
                state,
                if id.is_some() {
                    "users:update"
                } else {
                    "users:create"
                },
            );
            if can_edit {
                if id.is_none() {
                    c = c.push(field(state, &d, "username", "Username"));
                }
                c = c
                    .push(field(state, &d, "display_name", "Display name"))
                    .push(field(state, &d, "email", "Email (optional)"))
                    .push(field(
                        state,
                        &d,
                        "avatar_url",
                        "Avatar URL (optional)",
                    ))
                    .push(flag(state, &d, "is_active", "Account active"));
                c = c
                    .push(secret(
                        state,
                        if id.is_none() {
                            "Password"
                        } else {
                            "New password (optional)"
                        },
                        &w.password,
                        0,
                    ))
                    .push(secret(
                        state,
                        "Confirm password",
                        &w.confirm_password,
                        1,
                    ));
            } else if id.is_none() {
                c = c.push(
                    text(format!(
                        "{} · {}",
                        d.text("username"),
                        d.text("display_name")
                    ))
                    .size(fonts.body),
                );
            }
            if workspace::allowed(state, "users:manage_roles") {
                c = c.push(roles(state, &d));
            }
            if can_edit {
                c = c.push(action(
                    state,
                    "Save account",
                    Message::Ask(Action::Save),
                ));
            } else if id.is_some()
                && workspace::allowed(state, "users:manage_roles")
            {
                c = c.push(action(
                    state,
                    "Save roles",
                    Message::Ask(Action::SaveRoles),
                ));
            }
            if let Some(id) = id {
                if workspace::broad_admin(state) {
                    c = c
                        .push(action(
                            state,
                            "Library access",
                            Message::Open(Route::Content(*id)),
                        ))
                        .push(action(
                            state,
                            "Sessions",
                            Message::Open(Route::Sessions(Some(*id))),
                        ));
                }
                if workspace::allowed(state, "users:manage_roles") {
                    c = c.push(action(
                        state,
                        "Permission overrides",
                        Message::Open(Route::Permissions(*id)),
                    ));
                }
                if workspace::allowed(state, "users:delete")
                    && Some(*id) != w.identity
                {
                    c = c.push(action(
                        state,
                        "Delete account",
                        Message::Ask(Action::Delete(*id)),
                    ));
                }
            }
        }
        Route::Roles => {
            for r in &w.loaded.roles {
                c = c.push(text(r.name.clone()).size(fonts.body_lg)).push(
                    text(r.description.clone().unwrap_or_default())
                        .size(fonts.body),
                );
                if let Some(role) =
                    w.loaded.data["roles"].as_array().and_then(|rs| {
                        rs.iter().find(|v| {
                            v["id"].as_str() == Some(&r.id.to_string())
                        })
                    })
                {
                    if let Some(ps) = role["permissions"].as_array() {
                        c = c.push(
                            text(
                                ps.iter()
                                    .filter_map(ValueExt::string)
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            )
                            .size(fonts.caption)
                            .color(theme::MediaServerTheme::TEXT_SECONDARY),
                        );
                    }
                }
            }
        }
        Route::Content(_) => {
            c = c.push(flag(
                state,
                &d,
                "all_libraries",
                "All libraries, including future libraries",
            ));
            for lib in &w.loaded.libraries {
                if let Some(id) =
                    lib["id"].as_str().and_then(|s| s.parse::<Uuid>().ok())
                {
                    let ch = checkbox(d.selected.contains(&id))
                        .label(
                            lib["name"]
                                .as_str()
                                .unwrap_or("Library")
                                .to_owned(),
                        )
                        .text_size(fonts.body)
                        .style(theme::Checkbox::style());
                    c = c.push(if w.busy || d.flag("all_libraries") {
                        ch
                    } else {
                        ch.on_toggle(move |v| msg(Message::Select(id, v)))
                    });
                }
            }
            if w.conflict {
                c=c.push(text(format!("Latest saved revision: {}. Your draft began at revision {}.",w.loaded.data["revision"],d.revision)).size(fonts.caption)).push(action(state,"Keep my selection using latest revision",Message::Reconcile(true))).push(action(state,"Use saved selection",Message::Reconcile(false)));
            } else {
                c = c.push(action(
                    state,
                    "Save library access",
                    Message::Ask(Action::Save),
                ));
            }
        }
        Route::Permissions(_) => {
            c = c.push(field(state, &d, "reason", "Reason (optional)"));
            if let Some(ps) = w.loaded.data.as_array() {
                for p in ps {
                    if let Some(name) = p["name"].as_str() {
                        let granted = w
                            .loaded
                            .permissions
                            .as_ref()
                            .is_some_and(|p| p.has_permission(name));
                        c = c.push(
                            column![
                                text(if name == "users:share_with" {
                                    "Share with specific users".to_owned()
                                } else {
                                    name.to_owned()
                                })
                                .size(fonts.body),
                                text(
                                    p["description"]
                                        .as_str()
                                        .unwrap_or("")
                                        .to_owned()
                                )
                                .size(fonts.caption),
                                action(
                                    state,
                                    if granted { "Deny" } else { "Allow" },
                                    Message::Ask(Action::Override(
                                        name.into(),
                                        !granted
                                    ))
                                )
                            ]
                            .spacing(6),
                        );
                    }
                }
            }
        }
        Route::Sessions(_) => {
            if let Some(sessions) = w.loaded.data.as_array() {
                if sessions.is_empty() {
                    c = c.push(text("No active sessions.").size(fonts.body));
                }
                for s in sessions {
                    if let Some(id) =
                        s["id"].as_str().and_then(|s| s.parse::<Uuid>().ok())
                    {
                        c = c.push(
                            column![
                                text(
                                    s["device_name"]
                                        .as_str()
                                        .unwrap_or("Session")
                                        .to_owned()
                                )
                                .size(fonts.body_lg),
                                text(format!(
                                    "{} · Last active {}",
                                    s["ip_address"]
                                        .as_str()
                                        .unwrap_or("Unknown address"),
                                    time_label(
                                        s["last_active"].as_i64().unwrap_or(0)
                                    )
                                ))
                                .size(fonts.caption),
                                action(
                                    state,
                                    "Sign out session",
                                    Message::Ask(Action::RevokeSession(id))
                                )
                            ]
                            .spacing(8),
                        );
                    }
                }
            }
        }
        Route::Devices => {
            c = c.push(action(
                state,
                "Sessions",
                Message::Open(Route::Sessions(None)),
            ));
            if let Some(devices) = w.loaded.data.as_array() {
                if devices.is_empty() {
                    c = c.push(text("No devices found.").size(fonts.body));
                }
                for device in devices {
                    if let Some(id) = device["id"]
                        .as_str()
                        .and_then(|s| s.parse::<Uuid>().ok())
                    {
                        let mut card =
                            column![device_identity(state, id, false)]
                                .spacing(12);
                        let key = id.to_string();
                        let name = state
                            .remote
                            .device_name_draft(&key, device_name(device));
                        card=card.push(text_input("Device name",name).on_input({let id=key.clone();move |name|UiMessage::Remote(crate::remote::Message::DeviceNameDraft{id:id.clone(),name})}))
                            .push(button("Save name").on_press(UiMessage::Remote(crate::remote::Message::SaveDeviceName(key))));
                        let mut actions = row![].spacing(8);
                        if device["status"].as_str() != Some("revoked") {
                            actions = actions.push(action(
                                state,
                                "Revoke access",
                                Message::Ask(Action::ChangeDevice(
                                    id,
                                    DeviceChange::Revoke,
                                )),
                            ));
                            if w.loaded.device_is_remembered(id) {
                                actions = actions.push(action(
                                    state,
                                    "Forget trust",
                                    Message::Ask(Action::ChangeDevice(
                                        id,
                                        DeviceChange::ForgetTrust,
                                    )),
                                ));
                            }
                        }
                        actions = actions.push(action(
                            state,
                            "Remove device",
                            Message::Ask(Action::ChangeDevice(
                                id,
                                DeviceChange::Remove,
                            )),
                        ));
                        card = card.push(actions.wrap());
                        c = c.push(
                            container(card)
                                .padding(14)
                                .width(Length::Fill)
                                .style(theme::Container::Card.style()),
                        );
                    }
                }
            }
        }
        Route::Discovery => {
            c = c.push(text("Choose the model that interprets collection ideas and selects titles. Drafts in progress keep their current model.").size(fonts.body));
            let effective = &w.loaded.data["effective"];
            for (stage, label) in
                [("planning", "Interpretation"), ("selection", "Selection")]
            {
                if let (Some(model), Some(provider)) = (
                    effective[stage]["model"].as_str(),
                    effective[stage]["provider"].as_str(),
                ) {
                    c = c.push(
                        text(format!("{label}: {model} · {provider}"))
                            .size(fonts.caption)
                            .color(theme::MediaServerTheme::TEXT_SECONDARY)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    );
                }
            }
            if w.loaded.data["enabled"] == false {
                c = c.push(text("The collection builder is off. Enable discovery in the server configuration before choosing a model.").size(fonts.body));
            } else if workspace::broad_admin(state)
                && w.loaded.data["version"] == 1
            {
                c = c.push(flag(
                    state,
                    &d,
                    "use_defaults",
                    "Use server defaults",
                ));
                if !d.flag("use_defaults") {
                    c = c.push(field(state, &d, "model", "Model ID"))
                        .push(field(state, &d, "provider", "Provider ID"))
                        .push(text("Use the model and provider IDs listed by OpenRouter. Availability and required capabilities are checked when you save.").size(fonts.caption).color(theme::MediaServerTheme::TEXT_SECONDARY));
                }
                if w.conflict {
                    c = c.push(
                        row![
                            action(
                                state,
                                "Keep my draft",
                                Message::Reconcile(true)
                            ),
                            action(
                                state,
                                "Use current settings",
                                Message::Reconcile(false)
                            ),
                        ]
                        .spacing(8),
                    );
                } else {
                    c = c.push(action(
                        state,
                        "Save builder model",
                        Message::Ask(Action::Save),
                    ));
                }
            }
        }
        Route::Playback => {
            let now = w.loaded.playback.as_ref();
            c = c.push(now.map(|now| super::server_playback::view(state, now)));
        }
        Route::Policy => {
            c = c.push(
                text("Server-wide security policy. Changes affect everyone.")
                    .size(fonts.body),
            );
            for (group, title) in workspace::POLICY_GROUPS {
                let prefix = format!("/{group}/");
                let fields: Vec<_> = d
                    .fields
                    .iter()
                    .filter(|(key, _)| key.starts_with(&prefix))
                    .collect();
                if fields.is_empty() {
                    continue;
                }
                c = c
                    .push(Space::new().height(12))
                    .push(text(title).size(fonts.body_lg));
                for (key, value) in fields {
                    let name = key
                        .strip_prefix(prefix.as_str())
                        .unwrap_or(key.as_str());
                    let label = policy_label(name);
                    if name == "admin_pin_unlock_enabled" {
                        c = c.push(text("Administrator actions always require a password.").size(fonts.caption));
                    } else if group == "pin_policy" && name == "require_numeric"
                    {
                        c = c.push(
                            text("PINs use numbers only.").size(fonts.caption),
                        );
                    } else if value == "true" || value == "false" {
                        c = c.push(flag(state, &d, key, label));
                    } else {
                        c = c.push(field(state, &d, key, &label));
                    }
                }
            }
            if workspace::broad_admin(state) {
                c = c.push(action(
                    state,
                    "Save security policy",
                    Message::Ask(Action::Save),
                ));
            }
        }
    }
    container(c).width(Length::Fill).into()
}

fn policy_label(name: &str) -> String {
    match name {
        "enforce" => "Enforce password rules",
        "min_length" => "Minimum length",
        "max_length" => "Maximum length",
        "require_uppercase" => "Require an uppercase letter",
        "require_lowercase" => "Require a lowercase letter",
        "require_number" => "Require a number",
        "require_special" => "Require a special character",
        "reject_repeated_digits" => "Reject repeated digits",
        "max_consecutive_identical" => "Maximum identical digits in a row",
        "reject_sequential_digits" => "Reject sequential digits",
        "remember_device_default" => "Remember devices by default",
        "trust_duration_days" => "Trust duration (days)",
        "pin_max_attempts" => "PIN attempts before lockout",
        "pin_lockout_minutes" => "PIN lockout (minutes)",
        other => return other.replace('_', " "),
    }
    .into()
}

pub fn confirmation(state: &State) -> Option<Element<'_, UiMessage>> {
    let w = &state.domains.settings.workspace;
    let a = w.confirm.as_ref()?;
    let fonts = state.domains.ui.state.size_provider.font;
    let title = match a {
        Action::Save if matches!(w.route, Route::Content(_)) => {
            "Save library access?"
        }
        Action::Save => "Save these changes?",
        Action::Delete(_) => "Permanently delete this account?",
        Action::RevokeSession(_) => "Sign out this session?",
        Action::Override(_, true) => "Allow this permission?",
        Action::Override(_, false) => "Deny this permission?",
        Action::ChangeDevice(_, DeviceChange::ForgetTrust) => {
            "Forget this device’s trust?"
        }
        Action::ChangeDevice(_, DeviceChange::Revoke) => "Revoke access?",
        Action::ChangeDevice(_, DeviceChange::Remove) => "Remove device?",
        Action::SaveRoles => "Replace this account’s roles?",
    };
    let consequence = match a {
        Action::Save => match &w.route {
            Route::Profile if w.password.is_empty() => {
                "Update your display name.".to_owned()
            }
            Route::Profile => "Update your display name and password. Changing your password signs out all your sessions.".to_owned(),
            Route::User(None) => {
                let mut consequence = if workspace::allowed(state, "users:manage_roles") {
                    "Create this account with the entered details, password and selected roles."
                } else {
                    "Create this account with the entered details and password."
                }.to_owned();
                if !w.draft().flag("is_active") {
                    consequence.push_str(" It cannot sign in until activated.");
                }
                consequence
            }
            Route::User(Some(_)) => {
                let mut consequence = "Update this account’s details".to_owned();
                if workspace::allowed(state, "users:manage_roles") {
                    consequence.push_str(" and selected roles");
                }
                consequence.push('.');
                if !w.draft().flag("is_active") {
                    consequence.push_str(" The account will be inactive and all of its sessions will end.");
                } else if !w.password.is_empty() {
                    consequence.push_str(" Changing its password signs out all of its sessions.");
                }
                consequence
            }
            Route::Policy => "These password, PIN and remembered-device rules will apply across the server.".to_owned(),
            Route::Discovery => if w.draft().flag("use_defaults") {
                "Use the server’s default models for new collection drafts.".to_owned()
            } else {
                format!("Use {} through {} for new collection drafts across the server.", w.draft().text("model").trim(), w.draft().text("provider").trim())
            },
            _ => "Changes are checked against saved state.".to_owned(),
        },
        Action::Delete(_) => "Permanently delete this account and its watch progress. This cannot be undone.".to_owned(),
        Action::RevokeSession(_) => "End this session’s access. Other sessions stay signed in.".to_owned(),
        Action::Override(permission,true) if permission=="users:share_with" => "Allow this account to see other active users’ names and choose who can access their collections and channels.".into(),
        Action::Override(permission,false) if permission=="users:share_with" => "Hide the user picker for this account. Existing choices stay in effect until the owner changes visibility.".into(),
        Action::Override(permission, true) => format!("Allow “{permission}” for this account, even if its roles do not grant it."),
        Action::Override(permission, false) => format!("Deny “{permission}” for this account, even if its roles grant it."),
        Action::ChangeDevice(id, change) => device_consequence(&w.loaded, *id, *change),
        Action::SaveRoles => "Replace this account’s current roles with the selected roles. Its permission overrides stay in place.".to_owned(),
    };
    let mut body = column![text(title).size(fonts.body_lg)].spacing(16);
    let account_id = match a {
        Action::Delete(id) => Some(*id),
        _ => w.route.account_id(),
    };
    if let Some(id) = account_id {
        body = body.push(text(w.account_label(id)).size(fonts.caption));
    }
    if let Action::ChangeDevice(id, _) = a {
        body = body.push(device_identity(state, *id, true));
    }
    body = body.push(text(consequence).size(fonts.caption)).push(
        row![
            button(text("Cancel").size(fonts.caption))
                .padding([10, 14])
                .style(
                    if state.domains.settings.workspace.confirm_selected {
                        theme::Button::Secondary
                    } else {
                        theme::Button::Primary
                    }
                    .style()
                )
                .on_press(msg(Message::Cancel)),
            button(
                text(
                    if matches!(
                        a,
                        Action::ChangeDevice(_, DeviceChange::Remove)
                    ) {
                        "Remove device"
                    } else {
                        "Confirm"
                    }
                )
                .size(fonts.caption)
            )
            .padding([10, 14])
            .style(
                if state.domains.settings.workspace.confirm_selected {
                    theme::Button::Primary
                } else {
                    theme::Button::Secondary
                }
                .style()
            )
            .on_press(msg(Message::Execute))
        ]
        .spacing(12)
        .wrap(),
    );
    Some(
        container(
            container(iced::widget::scrollable(body).height(Length::Shrink))
                .padding(20)
                .max_width(state.domains.ui.state.size_provider.scale(520.))
                .style(theme::Container::Card.style()),
        )
        .padding(16)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::Container::ModalOverlay.style())
        .into(),
    )
}
trait ValueExt {
    fn string(&self) -> Option<&str>;
}
impl ValueExt for serde_json::Value {
    fn string(&self) -> Option<&str> {
        self.as_str()
    }
}
fn time_label(value: i64) -> String {
    let seconds = if value > 10_000_000_000 {
        value / 1000
    } else {
        value
    };
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or("Unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn device_identity_identifiers_stay_distinct_and_stable_after_reorder() {
        let first: Uuid =
            "01a15769-3782-79f3-8406-dca072b6cff5".parse().unwrap();
        let second: Uuid =
            "01a15769-3782-79f3-8406-123456789abc".parse().unwrap();
        let mut loaded = workspace::Loaded {
            data: json!([{"id":first,"name":"same name"},{"id":second,"name":"same name"}]),
            ..Default::default()
        };
        let a = device_identifier(&loaded, first);
        let b = device_identifier(&loaded, second);
        assert_ne!(a, b);
        loaded.data.as_array_mut().unwrap().reverse();
        assert_eq!(device_identifier(&loaded, first), a);
        assert_eq!(device_identifier(&loaded, second), b);
        let collision: Uuid =
            "01a15769-3782-79f3-9999-dca072b6cff5".parse().unwrap();
        loaded
            .data
            .as_array_mut()
            .unwrap()
            .push(json!({"id":collision,"name":"same name"}));
        assert_eq!(device_identifier(&loaded, first), first.to_string());
        assert_eq!(
            device_identifier(&loaded, collision),
            collision.to_string()
        );
    }

    #[test]
    fn device_identity_confirmation_warns_for_authoritative_self_without_trust()
    {
        let current = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut loaded = workspace::Loaded {
            current_device_session_id: Some(current),
            trusted: vec![json!({"device_id":other,"is_current":true})],
            ..Default::default()
        };
        for change in [
            DeviceChange::Revoke,
            DeviceChange::ForgetTrust,
            DeviceChange::Remove,
        ] {
            assert!(
                device_consequence(&loaded, current, change)
                    .contains("Your current session will end")
            );
            assert!(
                !device_consequence(&loaded, other, change)
                    .contains("Your current session will end")
            );
        }
        loaded.current_device_session_id = None;
        assert!(
            device_consequence(&loaded, other, DeviceChange::Remove)
                .contains("If you are using this device")
        );
    }
}
