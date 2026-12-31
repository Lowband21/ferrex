//! Exact account directory and role-handler envelopes used by Android and
//! iOS. Server-private response rows are assembled here from their JSON
//! field contracts. Policy and mutation inputs use the server types.
use super::{STATUS, account::effective, id, references::grant};
use crate::{
    ResponseError, WINDOW_MAX,
    account::{
        AccountClient,
        administration::{Administration, ManagedRole, UserAccess},
    },
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::api::types::ApiResponse;
use serde_json::{Value, json};

fn success(value: impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(value)).unwrap()
}

fn client() -> AccountClient {
    AccountClient::new(&grant(), &id(0xd2).to_string(), true).unwrap()
}

fn operator(rights: Value) -> Administration {
    client()
        .administration(200, None, &success(rights))
        .unwrap()
}

/// Somebody who has these permissions and no others.
fn holder(permissions: &[&str]) -> Administration {
    let mut rights = effective();
    rights["permissions"] = permissions
        .iter()
        .map(|key| (key.to_string(), json!(true)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    operator(rights)
}

fn administrator() -> Administration {
    let mut role = effective();
    role["roles"][0]["name"] = json!("admin");
    operator(role)
}

fn user(n: u128, active: bool) -> Value {
    json!({"id":id(n),"username":format!("sample-{n}"),"display_name":"Guest",
        "email":null,"avatar_url":null,"created_at":1700000000,"updated_at":1700000010,"last_login":null,
        "is_active":active,"roles":["user"],"session_count":0})
}

fn page(offset: usize, total: usize, users: Vec<Value>) -> Value {
    json!({"total":total,"limit":WINDOW_MAX,"offset":offset,"users":users})
}

fn directory() -> Value {
    page(0, 2, vec![user(1, true), user(2, false)])
}

fn roles() -> Value {
    json!({"roles":[{"id":id(0xe2),"name":"user","description":"Default","is_system":true,"created_at":1700000000,
                     "permissions":["media:stream"]}]})
}

fn policy() -> Value {
    json!({"account_id":id(1),"all_libraries":false,"library_ids":[id(0xa1)],"revision":6,
           "updated_at":"2025-11-14T12:00:00Z","updated_by":id(0xacc)})
}

pub(super) fn root() -> Root {
    Root {
        name: "admin_users",
        what: "GET /api/v1/users, UserListResponse including inactive accounts",
        fixtures: || vec![Fixture::success("directory", directory())],
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                operator(effective()).users().unwrap().accept(s, r, b)?
            ))
        },
        enums: Vec::new,
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}
pub(super) fn roles_root() -> Root {
    Root {
        name: "admin_roles",
        what: "GET /api/v1/roles, flattened RoleWithPermissions rows",
        fixtures: || vec![Fixture::success("default", roles())],
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                operator(effective()).decode_roles(s, r, b)?
            ))
        },
        enums: Vec::new,
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}
pub(super) fn policy_root() -> Root {
    Root {
        name: "admin_policy",
        what: "GET /api/v1/admin/users/{id}/content-access, AccountContentPolicy",
        fixtures: || vec![Fixture::success("restricted", policy())],
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                administrator().decode_policy(&id(1).to_string(), s, r, b)?
            ))
        },
        enums: Vec::new,
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

#[test]
fn directory_never_uses_a_partial_or_changed_total_as_proof_of_absence() {
    let mut directory = operator(effective()).users().unwrap();
    let first = directory.request().unwrap();
    assert_eq!(first.query[0].value, "true");
    let feed = |offset, total, users| success(page(offset, total, users));
    assert_eq!(
        directory.accept(200, None, &feed(0, 100 * WINDOW_MAX + 1, vec![])),
        Err(crate::ResponseError::TooLarge)
    );
    let one = directory
        .accept(200, None, &feed(0, 2, vec![user(1, true)]))
        .unwrap();
    assert!(!one.complete);
    assert_eq!(directory.request().unwrap().query[2].value, "1");
    for invalid in [
        feed(0, 2, vec![user(2, false)]),
        feed(1, 3, vec![user(2, false)]),
        feed(1, 2, vec![user(1, false)]),
        feed(1, 2, vec![]),
        feed(1, 2, vec![user(2, false), user(3, false)]),
    ] {
        assert_eq!(
            directory.accept(200, None, &invalid),
            Err(ResponseError::Malformed)
        );
    }
    let last = directory
        .accept(200, None, &feed(1, 2, vec![user(2, false)]))
        .unwrap();
    assert!(last.complete && !last.users[0].active);
    assert!(directory.request().is_err());
}

#[test]
fn only_the_role_makes_an_administrator() {
    let manager = manager();
    let subject = id(1).to_string();
    assert!(!manager.rights().administrator);
    assert!(manager.security().is_err());
    assert!(
        manager
            .edit_user(&subject, fields(), Some("fixture"))
            .is_err()
    );
    let mut limited = effective();
    limited["roles"][0]["name"] = json!("admin");
    limited["permissions"]["users:manage_roles"] = json!(false);
    let admin = operator(limited);
    assert!(admin.roles().is_ok(), "nothing is denied to them");
    assert!(admin.security().is_ok());
    assert!(admin.edit_user(&subject, fields(), Some("fixture")).is_ok());
}

#[test]
fn whoever_may_only_look_changes_nothing() {
    let subject = id(1).to_string();
    let session = id(9).to_string();
    let viewer = holder(&["users:read", "server:read_settings"]);
    assert!(viewer.users().is_ok());
    assert!(viewer.sign_ins(&subject).is_ok());
    assert!(viewer.end_sign_in(&subject, &session).is_err());
    let access = viewer
        .decode_policy(&subject, 200, None, &success(policy()))
        .unwrap();
    assert!(viewer.set_policy(access.clone()).is_err());
    let rules = viewer
        .decode_security(None, 200, None, &success(security()))
        .unwrap();
    assert!(viewer.set_security(&rules, &rules, &rules).is_err());

    let decides = holder(&["users:read", "users:manage_roles"]);
    assert!(decides.set_policy(access).is_ok());
    let changes = holder(&["users:read", "users:update"]);
    assert!(changes.end_sign_in(&subject, &session).is_ok());
    let sets = holder(&["server:read_settings", "server:update_settings"]);
    assert!(sets.set_security(&rules, &rules, &rules).is_ok());
}

#[test]
fn nobody_gives_what_they_do_not_have_or_changes_an_administrator() {
    let role = |n: u128, name: &str, permissions: &[&str]| ManagedRole {
        id: id(n).to_string(),
        name: name.into(),
        summary: None,
        permissions: permissions.iter().map(|p| p.to_string()).collect(),
    };
    let over_accounts = [
        "users:read",
        "users:create",
        "users:update",
        "users:delete",
        "users:manage_roles",
    ];
    let offered = [
        role(0xe1, "user", &["media:stream"]),
        role(0xe2, "admin", &["users:manage_roles"]),
        role(0xe3, "scanner", &["libraries:scan"]),
        role(0xe4, "manager", &over_accounts),
    ];
    let account = |n: u128, names: &[&str], alone: &[&str]| {
        let held = offered.iter().filter(|r| names.contains(&&*r.name));
        let alone = alone.iter().map(|p| p.to_string());
        UserAccess {
            user: id(n).to_string(),
            administrator: names.contains(&"admin"),
            roles: held.clone().map(|r| r.id.clone()).collect(),
            granted: held
                .flat_map(|r| r.permissions.clone())
                .chain(alone)
                .collect(),
            denied: vec![],
        }
    };
    let turns = |who: &Administration, target: Option<&UserAccess>| {
        let may = |r: &&ManagedRole| who.may_turn(r, target);
        let names = offered.iter().filter(may).map(|r| r.name.as_str());
        names.collect::<Vec<_>>()
    };
    let all = ["user", "admin", "scanner", "manager"];
    let me = 0xacc;
    let manager = holder(&over_accounts);
    let admin = administrator();

    let ben = account(1, &["user"], &[]);
    assert_eq!(turns(&manager, Some(&ben)), ["user", "manager"]);
    let scanner = account(1, &["user", "scanner"], &[]);
    let taken = turns(&manager, Some(&scanner));
    assert_eq!(taken, ["user", "scanner", "manager"], "taking away is fine");
    let scans = account(1, &["user"], &["libraries:scan"]);
    let nothing_new = turns(&manager, Some(&scans));
    assert_eq!(nothing_new, ["user", "scanner", "manager"]);
    assert_eq!(turns(&manager, None), ["user", "manager"]);
    assert_eq!(turns(&admin, None), all);

    let clara = account(2, &["user", "admin"], &[]);
    assert!(!manager.may_touch(&clara) && admin.may_touch(&clara));
    assert!(turns(&manager, Some(&clara)).is_empty());
    assert_eq!(turns(&admin, Some(&clara)), all);

    let own = account(me, &["user", "manager"], &[]);
    assert!(turns(&manager, Some(&own)).is_empty());
    let own = account(me, &["user", "admin"], &[]);
    assert_eq!(turns(&admin, Some(&own)), ["scanner", "manager"]);
}

#[test]
fn what_a_target_may_do_is_not_what_the_operator_may() {
    let operator = operator(effective());
    let subject = id(1).to_string();
    assert!(
        operator
            .decode_access(&subject, 200, None, &success(effective()))
            .is_err()
    );
    let mut target = effective();
    target["user_id"] = json!(subject);
    target["roles"][0]["name"] = json!("admin");
    let answer = operator
        .decode_access(&subject, 200, None, &success(target))
        .unwrap();
    assert_eq!(answer.denied, vec!["users:delete"]);
    assert!(answer.administrator);
    assert!(!operator.rights().administrator);
    assert!(operator.policy("../").is_err());
    let mut hidden = policy();
    hidden["library_ids"] = json!([id(42)]);
    assert_eq!(
        operator.decode_policy(&subject, 200, None, &success(hidden)),
        Err(ResponseError::Forbidden)
    );
    assert!(
        operator
            .decode_policy(&id(2).to_string(), 200, None, &success(policy()))
            .is_err()
    );
}

#[test]
fn playback_and_cross_account_replies_create_no_admin_capability() {
    let playback =
        AccountClient::new(&grant(), &id(0xd2).to_string(), false).unwrap();
    assert!(
        playback
            .administration(200, None, &success(effective()))
            .is_err()
    );
    let mut value = effective();
    value["user_id"] = json!(id(3));
    assert!(client().administration(200, None, &success(value)).is_err());
}

#[test]
fn operator_sessions_use_the_correct_envelope_and_target() {
    let session = administrator();
    let user = id(1).to_string();
    let me = id(0xacc).to_string();
    let row = |owner: &str| json!([{"id":id(5),"user_id":owner,"last_active":1700000000}]);
    assert_eq!(
        session.sign_ins(&me).unwrap().path,
        "/api/v1/users/sessions"
    );
    assert_eq!(
        session.sign_ins(&user).unwrap().path,
        format!("/api/v1/admin/users/{user}/sessions")
    );
    assert!(
        session
            .decode_sign_ins(&user, 200, None, &success(row(&user)))
            .is_ok()
    );
    assert!(
        session
            .decode_sign_ins(&user, 200, None, &success(row(&me)))
            .is_err()
    );
    assert!(
        session
            .decode_sign_ins(&me, 200, None, &success(row(&me)))
            .is_err()
    );
    assert!(
        session
            .decode_sign_ins(
                &me,
                200,
                None,
                &serde_json::to_vec(&row(&me)).unwrap()
            )
            .is_ok()
    );
}

fn manager() -> Administration {
    let mut permissions = effective();
    for p in ["users:create", "users:update", "users:delete"] {
        permissions["permissions"][p] = json!(true);
    }
    operator(permissions)
}

fn fields() -> crate::account::administration::UserFields {
    crate::account::administration::UserFields {
        display_name: "Guest".into(),
        email: None,
        avatar_url: None,
        active: true,
    }
}

#[test]
fn user_edits_preserve_hidden_fields_and_do_not_implicitly_replace_roles_or_passwords()
 {
    use ferrex_api_types::api::types::users_admin::{
        CreateUserRequest, UpdateUserRequest,
    };
    let client = manager();
    let target = id(1).to_string();
    let action = client.edit_user(&target, fields(), None).unwrap();
    let submitted: UpdateUserRequest =
        serde_json::from_slice(&action.request().body.unwrap()).unwrap();
    assert!(
        submitted.email.is_none()
            && submitted.avatar_url.is_none()
            && submitted.new_password.is_none()
            && submitted.role_ids.is_none()
    );
    assert_eq!(
        action
            .acknowledge(200, None, &success(user(1, true)))
            .unwrap(),
        target
    );
    assert!(
        action
            .acknowledge(200, None, &success(user(2, true)))
            .is_err()
    );
    assert!(
        action
            .acknowledge(200, None, &success(user(1, false)))
            .is_err()
    );
    let create = client
        .create_user(" sample-1 ", fields(), &[], "fixture-password")
        .unwrap();
    let submitted: CreateUserRequest =
        serde_json::from_slice(&create.request().body.unwrap()).unwrap();
    assert!(submitted.role_ids.is_empty());
    assert!(!format!("{create:?}").contains("fixture-password"));
    assert_eq!(
        create
            .acknowledge(200, None, &success(user(1, true)))
            .unwrap(),
        target
    );
    assert!(
        create
            .acknowledge(200, None, &success(user(2, true)))
            .is_err()
    );
    assert!(client.create_user("user", fields(), &[], "").is_err());
    let mut denied = effective();
    denied["permissions"]["users:manage_roles"] = json!(false);
    denied["permissions"]["users:create"] = json!(true);
    let admin = operator(denied);
    assert!(
        admin
            .create_user("user", fields(), &[id(4).to_string()], "fixture")
            .is_err()
    );
    assert!(admin.create_user("user", fields(), &[], "fixture").is_ok());
    assert!(admin.edit_user(&target, fields(), None).is_err());
    assert!(admin.delete_user(&target).is_err());
}

#[test]
fn a_new_account_goes_by_the_name_that_the_server_keeps() {
    let create = manager()
        .create_user("Ben ", fields(), &[], "fixture")
        .unwrap();
    let submitted: Value =
        serde_json::from_slice(&create.request().body.unwrap()).unwrap();
    assert_eq!(submitted["username"], "ben");
    let mut kept = user(1, true);
    kept["username"] = json!("ben");
    assert_eq!(
        create.acknowledge(200, None, &success(kept)).unwrap(),
        id(1).to_string()
    );
}

#[test]
fn account_removal_cannot_delete_self_or_use_a_unit_envelope() {
    let client = manager();
    let me = id(0xacc).to_string();
    let other = id(1).to_string();
    assert!(client.delete_user(&me).is_err());
    assert!(client.edit_user(&me, fields(), Some("fixture")).is_err());
    let mut disabled = fields();
    disabled.active = false;
    assert!(client.edit_user(&me, disabled, None).is_err());
    let delete = client.delete_user(&other).unwrap();
    assert!(delete.acknowledge(200, None, &success(())).is_err());
    assert_eq!(delete.acknowledge(204, None, b"").unwrap(), other);
    let session = id(9).to_string();
    assert_eq!(
        client.end_sign_in(&me, &session).unwrap().request().path,
        format!("/api/v1/users/sessions/{session}")
    );
    let action = client.end_sign_in(&other, &session).unwrap();
    assert_eq!(
        action.request().path,
        format!("/api/v1/admin/users/{other}/sessions/{session}")
    );
    assert_eq!(action.acknowledge(204, None, b"").unwrap(), other);
}

#[test]
fn assignment_and_override_use_exact_role_ids_and_distinguish_a_false_override()
{
    let admin = operator(effective());
    let user = id(1).to_string();
    let role = id(0xe2).to_string();
    assert!(admin.assign(&user, &[role.clone(), role.clone()]).is_err());
    let select = admin.assign(&user, std::slice::from_ref(&role)).unwrap();
    let body: Value =
        serde_json::from_slice(&select.request().body.unwrap()).unwrap();
    assert_eq!(body, json!([role]));
    assert_eq!(select.acknowledge(200, None, &success(())).unwrap(), user);
    let change = admin
        .set_permission(&user, "users:delete", false, None)
        .unwrap();
    let body: Value =
        serde_json::from_slice(&change.request().body.unwrap()).unwrap();
    assert_eq!(body["user_id"], user);
    assert_eq!(body["granted"], false);
    assert!(change.acknowledge(204, None, b"").is_err());
    assert!(change.acknowledge(200, None, &success(())).is_ok());
}

#[test]
fn policy_mutations_are_revision_checked_and_never_conflate_empty_with_all() {
    let admin = administrator();
    let target = id(1).to_string();
    let mut access = admin
        .decode_policy(&target, 200, None, &success(policy()))
        .unwrap();
    access.all = true;
    assert!(admin.set_policy(access.clone()).is_err());
    access.all = false;
    access.libraries = vec![id(9).to_string()];
    assert!(admin.set_policy(access.clone()).is_err());
    access.libraries.clear();
    let action = admin.set_policy(access).unwrap();
    let body: Value =
        serde_json::from_slice(&action.request().body.unwrap()).unwrap();
    assert_eq!(
        body,
        json!({"all_libraries":false,"expected_revision":6,"library_ids":[]})
    );
    assert!(matches!(
        action.acknowledge(409, None, b""),
        Err(ResponseError::Conflict { .. })
    ));
    assert!(action.acknowledge(200, None, &success(policy())).is_err());
    let mut result = policy();
    result["revision"] = json!(7);
    result["library_ids"] = json!([]);
    assert_eq!(
        action.acknowledge(200, None, &success(&result)).unwrap(),
        target
    );
    result["all_libraries"] = json!(true);
    assert!(action.acknowledge(200, None, &success(result)).is_err());
}

use super::unit_enum;
use ferrex_api_types::types::library::{Library, LibraryType};

fn library() -> Library {
    serde_json::from_value(json!({
        "id":id(0xa1),"name":"Cinema","library_type":"Movies","paths":["/media/cinema"],"scan_interval_minutes":90,
        "last_scan":null,"enabled":true,"auto_scan":false,"watch_for_changes":true,"analyze_on_scan":false,"max_retry_attempts":3,
        "movie_ref_batch_size":250,"created_at":"2025-11-14T12:00:00Z","updated_at":"2025-11-14T12:00:00Z","media":null
    })).unwrap()
}

fn security() -> Value {
    let password = json!({"enforce":true,"min_length":12,"require_uppercase":true,"require_lowercase":true,"require_number":true,"require_special":false});
    json!({
        "admin_password_policy":password,"user_password_policy":password,
        "pin_policy":{"min_length":4,"max_length":8,"require_numeric":true,"reject_repeated_digits":true,
                       "max_consecutive_identical":2,"reject_sequential_digits":true},
        "device_trust_policy":{"remember_device_default":false,"trust_duration_days":14,"pin_max_attempts":5,
                                "pin_lockout_minutes":15,"admin_pin_unlock_enabled":false}
    })
}

pub(super) fn libraries_root() -> Root {
    Root {
        name: "admin_libraries",
        what: "GET /api/v1/libraries, permitted configuration without a media snapshot",
        fixtures: || vec![Fixture::success("movies", vec![library()])],
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                operator(effective()).decode_libraries(s, r, b)?
            ))
        },
        enums: || {
            vec![(
                "$.data[].library_type",
                unit_enum!(LibraryType, Movies, Series),
            )]
        },
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

pub(super) fn security_root() -> Root {
    Root {
        name: "admin_security",
        what: "GET and PUT /api/v1/admin/security/password-policy, SecuritySettingsResponse",
        fixtures: || vec![Fixture::success("complete", security())],
        decode: |s, r, b| {
            Ok(format!(
                "{:#?}\n",
                administrator().decode_security(None, s, r, b)?
            ))
        },
        enums: Vec::new,
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        sets: &[],
        maps: &[],
    }
}

#[test]
fn saving_a_library_is_not_a_scan_and_requires_the_exact_grant() {
    use crate::account::administration::LibraryOperation;
    use ferrex_api_types::api::types::library::{
        CreateLibraryRequest, UpdateLibraryRequest,
    };
    let mut rights = effective();
    for op in ["libraries:create", "libraries:update", "libraries:delete"] {
        rights["permissions"][op] = json!(true);
    }
    let admin = operator(rights);
    let mut saved = admin
        .decode_libraries(200, None, &success([library()]))
        .unwrap()
        .remove(0);
    let settings = saved.settings.clone();
    assert!(
        operator(effective())
            .create_library(settings.clone())
            .is_err()
    );
    let create = admin.create_library(settings.clone()).unwrap();
    let submitted: CreateLibraryRequest =
        serde_json::from_slice(&create.body.unwrap()).unwrap();
    assert!(!submitted.start_scan);
    assert_eq!(submitted.paths, settings.paths);
    let update = admin.edit_library(&saved, settings.clone()).unwrap();
    let update: UpdateLibraryRequest =
        serde_json::from_slice(&update.body.unwrap()).unwrap();
    assert_eq!(update.movie_ref_batch_size, Some(250));
    let mut invalid = settings.clone();
    invalid.kind = crate::catalog_index::CatalogMediaKind::Series;
    assert!(admin.edit_library(&saved, invalid).is_err());
    // Without a folder, all titles of a library come from elsewhere.
    let mut without = saved.clone();
    without.settings.paths.clear();
    let renamed = without.settings.clone();
    assert!(admin.edit_library(&without, renamed.clone()).is_ok());
    assert!(admin.edit_library(&saved, renamed).is_err());
    assert!(
        admin
            .changed_library(
                LibraryOperation::Update,
                Some(&saved.id),
                200,
                None,
                &success("Library deleted")
            )
            .is_err()
    );
    assert_eq!(
        admin
            .changed_library(
                LibraryOperation::Create,
                None,
                200,
                None,
                &success(id(42))
            )
            .unwrap(),
        id(42).to_string()
    );
    saved.id = id(42).to_string();
    assert!(admin.edit_library(&saved, settings).is_err());
    assert!(admin.delete_library(&saved.id).is_err());
    let mut hidden = library();
    hidden.id.0 = id(42);
    assert_eq!(
        admin.decode_libraries(200, None, &success([hidden])),
        Err(ResponseError::Forbidden)
    );
}

#[test]
fn security_writes_preserve_all_groups_and_fail_on_a_stale_or_unrecognized_policy()
 {
    let admin = administrator();
    let original = admin
        .decode_security(None, 200, None, &success(security()))
        .unwrap();
    let mut desired = original.clone();
    desired.user_password_policy.min_length += 1;
    assert!(operator(effective()).security().is_err());
    assert!(admin.set_security(&original, &desired, &desired).is_err());
    let request = admin.set_security(&original, &original, &desired).unwrap();
    assert_eq!(request.method, crate::feature::FeatureMethod::Put);
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body.unwrap()).unwrap(),
        json!(desired)
    );
    assert!(
        admin
            .decode_security(Some(&desired), 200, None, &success(&desired))
            .is_ok()
    );
    assert!(
        admin
            .decode_security(Some(&desired), 200, None, &success(security()))
            .is_err()
    );
    let mut unknown = security();
    unknown["pin_policy"]["unfamiliar"] = json!(true);
    assert!(
        admin
            .decode_security(None, 200, None, &success(unknown))
            .is_err()
    );
    desired.device_trust_policy.admin_pin_unlock_enabled = true;
    assert!(admin.set_security(&original, &original, &desired).is_err());
    desired.device_trust_policy.admin_pin_unlock_enabled = false;
    desired.pin_policy.max_length = 3;
    assert!(admin.set_security(&original, &original, &desired).is_err());
}
