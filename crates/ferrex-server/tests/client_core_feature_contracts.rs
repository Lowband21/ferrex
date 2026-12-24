//! Check the account handlers' private wire shapes against the mobile
//! corpus. No running service, database, or credentials are required.
use ferrex_client_core::{
    account::{AccountClient, DeviceAction, SubtitlePreference},
    feature::{FeatureGrant, FeatureRequest},
};
use ferrex_core::{
    api::types::{
        ApiResponse, content_access::AccountContentPolicy,
        playback_defaults::SubtitleMode,
    },
    domain::users::{
        rbac::{OverridePermissionRequest, Permission, Role, UserPermissions},
        user::{User, UserSession, UserUpdateRequest},
    },
};
use ferrex_server::handlers::users::{
    auth::{device_handlers, user_preferences},
    role_handlers::{RoleWithPermissions, RolesResponse},
    security_settings_handlers::{
        DeviceTrustPolicyResponse, PinPolicyResponse, SecuritySettingsResponse,
        UpdateSecuritySettingsRequest,
    },
    setup::PasswordPolicyResponse,
    user_management::{UserListResponse, UserResponse},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0000 | n)
}

fn current() -> AccountClient {
    let grant = FeatureGrant {
        account_id: id(0xacc).to_string(),
        server_id: id(0x5e).to_string(),
        policy_revision: 7,
        corpus_revision: 11,
        permitted_libraries: vec![id(0xa1).to_string(), id(0xa2).to_string()],
    };
    AccountClient::new(&grant, &id(0xd2).to_string(), true).unwrap()
}

fn payload<T: DeserializeOwned>(request: FeatureRequest) -> T {
    serde_json::from_slice(&request.body.unwrap()).unwrap()
}

fn answer<T: Serialize>(value: T) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(value)).unwrap()
}

// Compare JSON objects independently of key order. Byte-for-byte delivery
// to each generated binding is covered by client-core's copy checks.
fn contract<T: Serialize>(response: T, corpus: &[u8]) -> Vec<u8> {
    let bytes = answer(response);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        serde_json::from_slice::<Value>(corpus).unwrap()
    );
    bytes
}

#[test]
fn current_profile_devices_and_sign_ins_use_the_handlers_wire_types() {
    let client = current();
    let user = User {
        id: id(0xacc),
        username: "operator".into(),
        display_name: "Operator".into(),
        email: None,
        avatar_url: None,
        created_at: "2025-11-14T12:00:00Z".parse().unwrap(),
        updated_at: "2025-11-14T12:00:00Z".parse().unwrap(),
        last_login: None,
        is_active: true,
        preferences: Default::default(),
    };
    let profile = client.decode_profile(200, None, &answer(&user)).unwrap();
    let edit: UserUpdateRequest = payload(
        client
            .edit_profile(&profile.display_name, None, None)
            .unwrap(),
    );
    assert!(edit.new_password.is_none() && edit.current_password.is_none());
    assert_eq!(edit.display_name, Some(user.display_name.clone()));
    let put = serde_json::to_vec(&user).unwrap();
    assert_eq!(
        client
            .edited_profile(&user.display_name, 200, None, &put)
            .unwrap(),
        profile
    );
    let prefs: user_preferences::UpdatePreferencesRequest =
        payload(client.set_subtitles(SubtitlePreference::On).unwrap());
    assert!(prefs.auto_login_enabled.is_none());
    assert_eq!(prefs.subtitle_mode, Some(SubtitleMode::On));
    let response = contract(
        user_preferences::PreferencesResponse {
            auto_login_enabled: false,
            subtitle_mode: SubtitleMode::On,
        },
        include_bytes!(
            "../../ferrex-client-core/fixtures/account_preferences/on.json"
        ),
    );
    assert_eq!(
        client
            .decode_subtitles(
                Some(SubtitlePreference::On),
                200,
                None,
                &response
            )
            .unwrap(),
        Some(SubtitlePreference::On)
    );

    let device = id(0xd3).to_string();
    let rename: device_handlers::RenameDeviceRequest = payload(
        client
            .change_device(DeviceAction::Rename, &device, Some(" TV "))
            .unwrap(),
    );
    assert_eq!(rename.device_id, id(0xd3));
    assert_eq!(rename.device_name, "TV");
    let renamed = device_handlers::RenameDeviceResponse {
        device_id: rename.device_id,
        device_name: rename.device_name,
    };
    let allocated = client
        .changed_device(
            DeviceAction::Rename,
            &device,
            Some("TV"),
            200,
            None,
            &answer(renamed),
        )
        .unwrap();
    assert_eq!(allocated.as_deref(), Some("TV"));
    let revoke: device_handlers::DeviceTarget = payload(
        client
            .change_device(DeviceAction::Revoke, &device, None)
            .unwrap(),
    );
    let trust: device_handlers::DeviceTarget = payload(
        client
            .change_device(DeviceAction::ForgetTrust, &device, None)
            .unwrap(),
    );
    let removal: device_handlers::DeviceTarget = payload(
        client
            .change_device(DeviceAction::Remove, &device, None)
            .unwrap(),
    );
    assert_eq!(removal.device_id, id(0xd3));
    assert_eq!(revoke.device_id, id(0xd3));
    assert_eq!(trust.device_id, id(0xd3));
    let sessions = [UserSession {
        id: id(0x987),
        user_id: user.id,
        device_name: None,
        ip_address: None,
        user_agent: None,
        last_active: 1_700_000_001,
        created_at: 1_700_000_000,
    }];
    let result = client
        .decode_sign_ins(200, None, &serde_json::to_vec(&sessions).unwrap())
        .unwrap();
    assert_eq!(result[0].active_ms, 1_700_000_001_000);
}

fn operator() -> UserPermissions {
    UserPermissions {
        user_id: id(0xacc),
        roles: vec![Role {
            id: id(0xe1),
            name: "operator".into(),
            description: None,
            is_system: false,
            created_at: 1_700_000_000,
        }],
        permissions: [
            ("users:read", true),
            ("users:manage_roles", true),
            ("libraries:read", true),
            ("users:delete", false),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
        permission_details: None,
    }
}

fn managed(n: u128, active: bool) -> UserResponse {
    UserResponse {
        id: id(n),
        username: format!("sample-{n}"),
        display_name: "Guest".into(),
        email: None,
        avatar_url: None,
        is_active: active,
        roles: vec!["user".into()],
        created_at: 1_700_000_000,
        updated_at: 1_700_000_010,
        last_login: None,
        session_count: 0,
    }
}

#[test]
fn directory_role_and_effective_permissions_match_the_server() {
    let rights = contract(
        operator(),
        include_bytes!(
            "../../ferrex-client-core/fixtures/account_permissions/operator.json"
        ),
    );
    let admin = current().administration(200, None, &rights).unwrap();
    let page = contract(
        UserListResponse {
            total: 2,
            limit: 256,
            offset: 0,
            users: vec![managed(1, true), managed(2, false)],
        },
        include_bytes!(
            "../../ferrex-client-core/fixtures/admin_users/directory.json"
        ),
    );
    let users = admin.users().unwrap().accept(200, None, &page).unwrap();
    assert!(users.complete && !users.users[1].active);
    let roles = contract(
        RolesResponse {
            roles: vec![RoleWithPermissions {
                role: Role {
                    id: id(0xe2),
                    name: "user".into(),
                    description: Some("Default".into()),
                    is_system: true,
                    created_at: 1_700_000_000,
                },
                permissions: vec!["media:stream".into()],
            }],
        },
        include_bytes!(
            "../../ferrex-client-core/fixtures/admin_roles/default.json"
        ),
    );
    let role = admin.decode_roles(200, None, &roles).unwrap().remove(0);
    let user = &users.users[0].id;
    assert!(admin.delete_user(user).is_err());
    let assigned: Vec<Uuid> =
        payload(admin.assign(user, &[role.id]).unwrap().request());
    assert_eq!(assigned, [id(0xe2)]);
    let catalog = [Permission {
        id: id(0xa),
        name: "media:stream".into(),
        category: "media".into(),
        description: None,
    }];
    let permission = admin
        .decode_catalog(200, None, &answer(catalog))
        .unwrap()
        .remove(0);
    let command = admin
        .set_permission(user, &permission.name, false, None)
        .unwrap();
    let change: OverridePermissionRequest = payload(command.request());
    assert_eq!(change.user_id, id(1));
    assert_eq!(change.permission, "media:stream");
    assert!(!change.granted);
    assert_eq!(command.acknowledge(200, None, &answer(())).unwrap(), *user);
}

#[test]
fn administrator_policies_preserve_every_group() {
    let mut rights = operator();
    rights.roles[0].name = "admin".into();
    let admin = current()
        .administration(200, None, &answer(rights))
        .unwrap();
    let password = PasswordPolicyResponse {
        enforce: true,
        min_length: 12,
        require_uppercase: true,
        require_lowercase: true,
        require_number: true,
        require_special: false,
    };
    let response = contract(
        SecuritySettingsResponse {
            admin_password_policy: password.clone(),
            user_password_policy: password,
            pin_policy: PinPolicyResponse {
                min_length: 4,
                max_length: 8,
                require_numeric: true,
                reject_repeated_digits: true,
                max_consecutive_identical: 2,
                reject_sequential_digits: true,
            },
            device_trust_policy: DeviceTrustPolicyResponse {
                remember_device_default: false,
                trust_duration_days: 14,
                pin_max_attempts: 5,
                pin_lockout_minutes: 15,
                admin_pin_unlock_enabled: false,
            },
        },
        include_bytes!(
            "../../ferrex-client-core/fixtures/admin_security/complete.json"
        ),
    );
    let settings = admin.decode_security(None, 200, None, &response).unwrap();
    let write = admin.set_security(&settings, &settings, &settings).unwrap();
    let request: UpdateSecuritySettingsRequest = payload(write);
    assert!(request.admin_password_policy.require_uppercase);
    assert_eq!(request.user_password_policy.min_length, 12);
    assert_eq!(request.pin_policy.unwrap().max_length, 8);
    assert!(
        !request
            .device_trust_policy
            .unwrap()
            .admin_pin_unlock_enabled
    );
    let policy = contract(
        AccountContentPolicy {
            account_id: id(1),
            all_libraries: false,
            library_ids: vec![ferrex_model::LibraryId(id(0xa1))],
            revision: 6,
            updated_by: Some(id(0xacc)),
            updated_at: "2025-11-14T12:00:00Z".parse().unwrap(),
        },
        include_bytes!(
            "../../ferrex-client-core/fixtures/admin_policy/restricted.json"
        ),
    );
    assert_eq!(
        admin
            .decode_policy(&id(1).to_string(), 200, None, &policy)
            .unwrap()
            .revision,
        6
    );
}
