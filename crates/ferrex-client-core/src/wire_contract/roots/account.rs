//! Self-service and administration use a mixture of bare and enveloped
//! replies. Reuse the server's device and preference types, and the exact
//! fields of the handlers whose DTOs remain server-private.
use super::{STATUS, id, references::grant, unit_enum};
use crate::{
    account::{AccountClient, DeviceAction, SubtitlePreference},
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::{ApiResponse, playback_defaults::SubtitleMode},
    domain::users::auth::device::{
        AuthDeviceStatus, AuthenticatedDevice, Platform,
    },
    types::chrono::DateTime,
};
use serde_json::json;

fn client(full: bool) -> AccountClient {
    AccountClient::new(&grant(), &id(0xd2).to_string(), full).unwrap()
}
fn success(value: impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(value)).unwrap()
}

fn device(n: u128, platform: Platform) -> AuthenticatedDevice {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    AuthenticatedDevice {
        id: id(n),
        user_id: id(0xacc),
        fingerprint: "example".into(),
        name: "Living room".into(),
        platform,
        app_version: None,
        hardware_id: None,
        status: AuthDeviceStatus::Trusted,
        pin_configured: n == 0xd2,
        failed_attempts: 0,
        locked_until: None,
        first_authenticated_by: id(0xacc),
        first_authenticated_at: now,
        trusted_until: None,
        last_seen_at: now,
        last_activity: now,
        auto_login_enabled: false,
        revoked_by: None,
        revoked_at: None,
        revoked_reason: None,
        created_at: now,
        updated_at: now,
        metadata: json!({"internal":"not-for-projection"}),
    }
}

pub(super) fn root() -> Root {
    Root {
        name: "account_devices",
        what: "GET /api/v1/auth/device/list, AuthenticatedDevice list",
        fixtures: || {
            vec![Fixture::success(
                "same_label",
                vec![
                    device(0xd3, Platform::Android),
                    device(0xd2, Platform::IOS),
                ],
            )]
        },
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                client(true).decode_devices(
                    &[id(0xd2).to_string()],
                    s,
                    r,
                    b
                )?
            ))
        },
        enums: || {
            vec![
                (
                    "$.data[].platform",
                    unit_enum!(
                        Platform, MacOS, Linux, Windows, IOS, Android, TvOS,
                        Web, WebOS, Tizen, Unknown
                    ),
                ),
                (
                    "$.data[].status",
                    unit_enum!(AuthDeviceStatus, Pending, Trusted, Revoked),
                ),
            ]
        },
        refused: &[],
        checked: &[STATUS],
        opaque: &[(
            "$.data[].metadata",
            "Registration-specific metadata is discarded before projection.",
        )],
        sets: &[],
        maps: &[],
    }
}

#[test]
fn platform_is_a_display_hint_only_on_account_reads() {
    let mut row = serde_json::to_value(device(0xd4, Platform::WebOS)).unwrap();
    for (wire, label) in [
        ("webos", "webos"),
        ("tizen", "tizen"),
        ("future_tv", "unknown"),
    ] {
        row["platform"] = json!(wire);
        let rows = client(true)
            .decode_devices(&[], 200, None, &success([&row]))
            .unwrap();
        assert_eq!(rows[0].platform, label);
    }
    row["status"] = json!("future_status");
    assert!(
        client(true)
            .decode_devices(&[], 200, None, &success([row]))
            .is_err()
    );
}

pub(super) fn preferences_root() -> Root {
    Root {
        name: "account_preferences",
        what: "GET and PUT /api/v1/users/me/preferences, PreferencesResponse",
        fixtures: || {
            vec![Fixture::success(
                "on",
                json!({"auto_login_enabled":false,"subtitle_mode":SubtitleMode::On}),
            )]
        },
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                client(false).decode_subtitles(None, s, r, b)?
            ))
        },
        enums: || {
            vec![(
                "$.data.subtitle_mode",
                unit_enum!(SubtitleMode, Auto, On, Off),
            )]
        },
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

pub(super) fn effective() -> serde_json::Value {
    json!({"user_id":id(0xacc),"roles":[{"id":id(0xe1),"name":"operator","description":null,"is_system":false,"created_at":1700000000}],
        "permissions":{"users:read":true,"users:manage_roles":true,"libraries:read":true,"users:delete":false}})
}

pub(super) fn permissions_root() -> Root {
    Root {
        name: "account_permissions",
        what: "GET /api/v1/users/me/permissions, effective roles with overrides",
        fixtures: || vec![Fixture::success("operator", effective())],
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                client(true).decode_permissions(s, r, b)?
            ))
        },
        enums: Vec::new,
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &["$.data.permissions"],
    }
}

#[test]
fn a_playback_login_does_not_inherit_management_from_the_owner() {
    let client = client(false);
    let mut profile = effective();
    profile["roles"][0]["name"] = json!("admin");
    let rights = client
        .decode_permissions(200, None, &success(profile))
        .unwrap();
    assert!(
        !rights.administrator
            && rights.roles.is_empty()
            && rights.granted.is_empty()
    );
    assert!(client.devices().is_err());
    assert!(client.trusted().is_err());
    assert!(client.sign_ins().is_err());
    assert!(client.end_sign_in(&id(42).to_string()).is_err());
    assert!(client.edit_profile("name", None, None).is_err());
    let request = client.set_subtitles(SubtitlePreference::Auto).unwrap();
    assert_eq!(request.body.unwrap(), br#"{"subtitle_mode":"auto"}"#);
    assert!(
        client
            .decode_subtitles(
                Some(SubtitlePreference::On),
                200,
                None,
                &success(json!({"subtitle_mode":"off"}))
            )
            .is_err()
    );
}

#[test]
fn profile_is_bound_to_the_owner_and_put_is_bare() {
    let client = client(true);
    let mut value = json!({"id":id(0xacc),"username":"sample","display_name":"Sample","is_active":true});
    assert_eq!(
        client
            .decode_profile(200, None, &success(&value))
            .unwrap()
            .username,
        "sample"
    );
    assert!(
        client
            .edited_profile("Sample", 200, None, &success(&value))
            .is_err()
    );
    assert!(
        client
            .edited_profile(
                "Sample",
                200,
                None,
                &serde_json::to_vec(&value).unwrap()
            )
            .is_ok()
    );
    value["id"] = json!(id(3));
    assert_eq!(
        client.decode_profile(200, None, &success(value)),
        Err(crate::ResponseError::Forbidden)
    );
    let mut stale = effective();
    stale["user_id"] = json!(id(4));
    assert!(
        client
            .decode_permissions(200, None, &success(stale))
            .is_err()
    );
    assert!(client.edit_profile("User", Some("example"), None).is_err());
    let request = client
        .edit_profile("User", Some("example"), Some("replacement"))
        .unwrap();
    assert!(!format!("{request:?}").contains("replacement"));
    let plain = client.edit_profile("User", None, None).unwrap();
    assert_eq!(plain.body.unwrap(), br#"{"display_name":"User"}"#);
}

#[test]
fn rename_receipts_match_the_allocated_label_of_the_requested_device() {
    let account = client(true);
    let target = id(0xd3).to_string();
    let rename = |proposed: &str, actual: &str| {
        account.changed_device(
            DeviceAction::Rename,
            &target,
            Some(proposed),
            200,
            None,
            &success(json!({"device_id":target,"device_name":actual})),
        )
    };
    for label in ["Office", "Office (2)", "Office (13)"] {
        assert_eq!(rename(" Office ", label).unwrap().as_deref(), Some(label));
    }
    for invalid in [
        "office",
        "Office (1)",
        "Office (02)",
        "Office (+2)",
        "Office (2) ",
    ] {
        assert_eq!(
            rename("Office", invalid),
            Err(crate::ResponseError::Malformed)
        );
    }
    let base = "é".repeat(120);
    let long = "é".repeat(128);
    let allocated = format!("{base} (2)");
    assert_eq!(rename(&long, &base).unwrap(), Some(base));
    assert_eq!(rename(&long, &allocated).unwrap(), Some(allocated));
    assert!(rename(&long, &long).is_err());
    assert!(rename(&"é".repeat(129), &"é".repeat(120)).is_err());
    assert!(
        client(false)
            .change_device(DeviceAction::Remove, &target, None)
            .is_err()
    );
    assert!(
        account
            .change_device(DeviceAction::Remove, &target, Some("other"))
            .is_err()
    );
    for action in [
        DeviceAction::Revoke,
        DeviceAction::ForgetTrust,
        DeviceAction::Remove,
    ] {
        assert_eq!(
            account.changed_device(
                action,
                &target,
                None,
                200,
                None,
                &success(())
            ),
            Ok(None)
        );
    }
}

#[test]
fn device_and_session_answers_must_belong_to_the_user() {
    let client = client(true);
    let target = id(0xd3).to_string();
    let trusted = client
        .decode_trusted(
            200,
            None,
            &success(json!([{"device_id":target,"is_current":true}])),
        )
        .unwrap();
    let mut row = device(0xd3, Platform::Android);
    let read = |r: &AuthenticatedDevice| {
        client.decode_devices(&trusted, 200, None, &success([r]))
    };
    let view = read(&row).unwrap();
    assert!(view[0].remembered && !view[0].current);
    assert!(
        client
            .decode_devices(&trusted, 200, None, &success(json!([])))
            .is_err()
    );
    assert!(!format!("{view:?}").contains("not-for-projection"));
    row.user_id = id(8);
    assert!(read(&row).is_err());
    assert!(
        client
            .change_device(DeviceAction::Rename, &target, Some(" \n "))
            .is_err()
    );
    assert!(
        client
            .change_device(DeviceAction::Revoke, &target, Some("name"))
            .is_err()
    );
    let response =
        success(json!({"device_id":id(0xd2),"device_name":"Renamed"}));
    assert!(
        client
            .changed_device(
                DeviceAction::Rename,
                &target,
                Some("Renamed"),
                200,
                None,
                &response
            )
            .is_err()
    );
    assert!(
        client
            .changed_device(
                DeviceAction::ForgetTrust,
                &target,
                None,
                200,
                None,
                &success(())
            )
            .is_ok()
    );
    let sessions = |user, last| {
        serde_json::to_vec(
            &json!([{"id":id(0xbcd),"user_id":id(user),"last_active":last}]),
        )
        .unwrap()
    };
    assert!(
        client
            .decode_sign_ins(200, None, &sessions(1, 1_700_000_000_i64))
            .is_err()
    );
    for time in [1_700_000_000, 1_700_000_000_000] {
        assert_eq!(
            client
                .decode_sign_ins(200, None, &sessions(0xacc, time))
                .unwrap()[0]
                .active_ms,
            1_700_000_000_000
        );
    }
    let wrapped = success(
        json!([{"id":id(0xbcd),"user_id":id(0xacc),"last_active":1_700_000_000}]),
    );
    assert!(client.decode_sign_ins(200, None, &wrapped).is_err());
    assert!(client.ended_sign_in(200, None, b"{}").is_err());
    assert!(client.ended_sign_in(204, None, b"").is_ok());
}
