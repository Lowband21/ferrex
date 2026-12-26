//! An administrator looks after accounts in the console.

use anyhow::Result;
use axum::http::{Method, StatusCode, header::SET_COOKIE};
use axum_test::TestResponse;
use chrono::Duration;
use console::{Console, data};
use ferrex_console::{
    browser::{GO_ON, LOGIN, OURS, SESSION},
    people::{
        Account, DEVICE, Draft, Edit, PEOPLE, PERSON, People, SIGN_OUT, Wanted,
    },
    rights::Exception,
};
use ferrex_core::api::routes::v1;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::BTreeSet;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;

const PASSWORD: &str = "Password#123";
const PROTECTED: &str = "Only an administrator can change an administrator, \
                         sign them out or remove their devices";

impl Console {
    /// What an answer says: that it worked, or why not.
    async fn send(
        &self,
        bearer: &str,
        method: Method,
        path: &str,
        body: Value,
    ) -> (u16, String) {
        let request = self.server.method(method, path).json(&body);
        let answer = request.add_header("authorization", bearer).await;
        let said = answer.json::<Value>()["error"].clone();
        let said = said["message"].as_str().or(said.as_str());
        let said = said.unwrap_or_default().to_owned();
        (answer.status_code().as_u16(), said)
    }

    /// The same as Anna.
    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Value,
    ) -> (u16, String) {
        self.send(&self.bearer, method, path, body).await
    }

    async fn people(&self) -> People {
        self.get(PEOPLE).await
    }

    async fn account(&self, username: &str) -> Account {
        let all = self.people().await.accounts.into_iter();
        let one = all.filter(|one| one.username == username).next_back();
        one.unwrap_or_else(|| panic!("{username} has no account"))
    }

    /// Signs in with a new device and returns what its requests have as
    /// `authorization`.
    async fn sign_in(&self, username: &str, password: &str) -> Option<String> {
        let device = json!({
            "device_id": Uuid::new_v4(),
            "device_name": format!("{username}'s television"),
            "platform": "android",
            "app_version": "1.0.0",
        });
        let login = json!({"username": username, "password": password,
            "device_info": device});
        let answer =
            self.server.post(v1::auth::device::LOGIN).json(&login).await;
        let token = answer.json::<Value>()["data"]["session_token"].clone();
        token.as_str().map(|token| format!("Bearer {token}"))
    }

    /// Signs in with a browser that calls itself `agent`, or goes on there
    /// if it has `cookies`, and returns those that it has now.
    async fn browse(
        &self,
        username: &str,
        agent: &str,
        cookies: Option<&str>,
    ) -> String {
        let request = match cookies {
            Some(cookies) => {
                self.server.post(GO_ON).add_header("cookie", cookies)
            }
            None => self.server.post(LOGIN).json(&json!({
                "username": username, "password": PASSWORD,
            })),
        };
        let request = request.add_header(OURS, "1");
        let answer = request.add_header("user-agent", agent).await;
        answer.assert_status_ok();
        kept(&answer)
    }

    /// Whether a browser with these cookies is signed in.
    async fn browses(&self, cookies: &str) -> bool {
        let request = self.server.get(SESSION);
        let answer = request.add_header("cookie", cookies).await;
        answer.status_code() == StatusCode::OK
    }

    /// Somebody who looks after accounts and is no administrator.
    async fn helper(&self) -> Result<String> {
        let new = Wanted {
            username: Some("helper".into()),
            ..ben(&self.people().await)
        };
        self.ask(Method::POST, PEOPLE, json!(new)).await;
        let id = self.account("helper").await.id;
        let rbac = &self.state.unit_of_work().rbac;
        for right in ["users:read", "users:update", "users:manage_roles"] {
            rbac.override_user_permission(id, right, true, id, None)
                .await?;
        }
        Ok(self.sign_in("helper", PASSWORD).await.unwrap())
    }

    async fn is_in(&self, bearer: &str) -> bool {
        let request = self.server.get(v1::users::CURRENT);
        let answer = request.add_header("authorization", bearer).await;
        answer.status_code() == StatusCode::OK
    }
}

/// The cookies that a browser would keep of an answer.
fn kept(answer: &TestResponse) -> String {
    let all = answer.headers().get_all(SET_COOKIE).iter();
    let pairs = all.map(|cookie| {
        let cookie = cookie.to_str().unwrap();
        cookie.split(';').next().unwrap().to_owned()
    });
    pairs.collect::<Vec<_>>().join("; ")
}

async fn library(pool: &PgPool, name: &str) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries (id, name, library_type, paths) \
         VALUES ($1, $2, 'movies', ARRAY['/media/' || $2])",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await?;
    Ok(id)
}

fn role(all: &People, name: &str) -> Uuid {
    all.roles.iter().find(|role| role.name == name).unwrap().id
}

fn ben(all: &People) -> Wanted {
    Wanted {
        username: Some("Ben".into()),
        name: " Ben Müller ".into(),
        password: Some(PASSWORD.into()),
        roles: vec![role(all, "user")],
        libraries: None,
        active: true,
        exceptions: None,
        seen: None,
    }
}

fn decided(right: &str, allowed: bool, reason: Option<&str>) -> Exception {
    Exception {
        right: right.into(),
        allowed,
        reason: reason.map(Into::into),
        by: None,
    }
}

fn person(id: Uuid) -> String {
    PERSON.replace("{id}", &id.to_string())
}

async fn recorded(pool: &PgPool) -> Result<Vec<(String, String)>> {
    let rows = sqlx::query_as(
        "SELECT action, summary FROM server_changes ORDER BY changed_at, id",
    );
    Ok(rows.fetch_all(pool).await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_account_is_added_changed_and_deleted(pool: PgPool) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let [films, series] = [
        library(&pool, "Films").await?,
        library(&pool, "Series").await?,
    ];
    let all = console.people().await;
    let start = recorded(&pool).await?.len();
    let new = Wanted {
        libraries: Some(vec![films]),
        ..ben(&all)
    };
    let added = console.ask(M::POST, PEOPLE, json!(new)).await;
    assert_eq!(added, (200, String::new()));
    let account = console.account("ben").await;
    assert_eq!(
        (account.name.as_str(), account.active),
        ("Ben Müller", true)
    );
    assert_eq!(account.libraries, Some(vec![films]));
    assert_eq!(account.roles, new.roles);
    assert!(console.sign_in("ben", PASSWORD).await.is_some());

    let missing = |change: fn(&mut Wanted)| {
        let mut wanted = Wanted {
            username: Some("eve".into()),
            ..ben(&all)
        };
        change(&mut wanted);
        json!(wanted)
    };
    for (body, status, words) in [
        (json!(new), 409, "Username already exists"),
        (
            missing(|one| one.username = None),
            400,
            "Choose what they type to sign in",
        ),
        (missing(|one| one.password = None), 400, "Choose a password"),
        (
            missing(|one| one.roles.clear()),
            400,
            "Choose at least one role",
        ),
        (
            missing(|one| one.libraries = Some(vec![Uuid::nil()])),
            400,
            "One or more libraries do not exist",
        ),
    ] {
        let refused = console.ask(M::POST, PEOPLE, body).await;
        assert_eq!(refused, (status, words.into()));
    }
    let names = console.people().await.accounts.into_iter();
    assert_eq!(names.count(), 2, "nothing is left of what was refused");

    // Everything at once, with a new password that signs the old one out.
    let path = person(account.id);
    let changed = Wanted {
        username: None,
        name: "Benjamin".into(),
        password: Some("Another#456".into()),
        roles: vec![role(&all, "guest")],
        libraries: Some(vec![series]),
        active: true,
        exceptions: None,
        seen: None,
    };
    let done = console.ask(M::PUT, &path, json!(changed)).await;
    assert_eq!(done, (200, String::new()));
    let account = console.account("ben").await;
    assert_eq!(account.name, "Benjamin");
    assert_eq!(account.roles, changed.roles);
    assert_eq!(account.libraries, Some(vec![series]));
    assert_eq!(console.sign_in("ben", PASSWORD).await, None);
    assert!(console.sign_in("ben", "Another#456").await.is_some());

    // What is the same is no change, and of a refused one nothing is made.
    let same = Wanted {
        password: None,
        ..changed.clone()
    };
    let done = console.ask(M::PUT, &path, json!(same)).await;
    assert_eq!(done, (200, String::new()));
    let half = Wanted {
        name: "Nobody".into(),
        libraries: Some(vec![Uuid::nil()]),
        ..same.clone()
    };
    let refused = console.ask(M::PUT, &path, json!(half)).await;
    assert_eq!(refused, (400, "One or more libraries do not exist".into()));
    assert_eq!(console.account("ben").await.name, "Benjamin");

    let off = Wanted {
        active: false,
        libraries: None,
        ..same
    };
    let done = console.ask(M::PUT, &path, json!(off)).await;
    assert_eq!(done, (200, String::new()));
    let account = console.account("ben").await;
    assert_eq!((account.active, account.libraries), (false, None));
    assert_eq!(console.sign_in("ben", "Another#456").await, None);

    let gone = console.ask(M::DELETE, &path, json!(null)).await;
    assert_eq!(gone, (200, String::new()));
    let again = console.ask(M::DELETE, &path, json!(null)).await;
    assert_eq!(again.0, 404);
    let again = console.ask(M::PUT, &path, json!(off)).await;
    assert_eq!(again, (404, "There is no such account".into()));

    let rows = recorded(&pool).await?.split_off(start);
    let told = rows.iter().map(|(action, words)| (&**action, &**words));
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            ("user.create", "Created the account ben"),
            (
                "user.update",
                "Changed the account ben: display name, new password, roles"
            ),
            ("user.library_access", "Changed which libraries ben may see"),
            ("user.update", "Deactivated the account ben"),
            ("user.library_access", "Changed which libraries ben may see"),
            ("user.delete", "Deleted the account ben"),
        ]
    );
    let first: Value = sqlx::query_scalar(
        "SELECT after->'library_access' FROM server_changes \
         WHERE action = 'user.create' AND target_name = 'ben'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        first,
        json!({"all_libraries": false, "libraries": ["Films"]})
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_form_undoes_nothing_that_somebody_else_saved_meanwhile(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let [films, series] = [
        library(&pool, "Films").await?,
        library(&pool, "Series").await?,
    ];
    let new = Wanted {
        libraries: Some(vec![films, series]),
        ..ben(&console.people().await)
    };
    let added = console.ask(M::POST, PEOPLE, json!(new)).await;
    assert_eq!(added, (200, String::new()));
    // The other one looks after names and nothing else.
    let other = console.helper().await?;
    let id = console.account("helper").await.id;
    let rbac = &console.state.unit_of_work().rbac;
    rbac.override_user_permission(id, "users:manage_roles", false, id, None)
        .await?;

    let ben = console.account("ben").await;
    let path = person(ben.id);
    let save = async |bearer: &str, form: &Draft| {
        let wanted = json!(form.wanted().unwrap());
        console.send(bearer, M::PUT, &path, wanted).await
    };
    let [mut strict, mut names] = [Draft::of(&ben), Draft::of(&ben)];
    strict.edit(Edit::Library(series, false));
    strict.edit(Edit::Right("sync:join".into(), Some(false)));
    let saved = save(&console.bearer, &strict).await;
    assert_eq!(saved, (200, String::new()));

    let new_name = || Edit::Name("Benjamin".into());
    names.edit(new_name());
    let words = "This account was changed meanwhile: libraries, rights. Look \
                 at it again before you save";
    assert_eq!(save(&other, &names).await, (409, words.into()));
    let ben = console.account("ben").await;
    assert_eq!(ben.name, "Ben Müller");
    let mut names = Draft::of(&ben);
    names.edit(new_name());
    assert_eq!(save(&other, &names).await, (200, String::new()));
    let ben = console.account("ben").await;
    assert_eq!(ben.name, "Benjamin");
    assert_eq!(ben.libraries, Some(vec![films]));
    assert_eq!(ben.exceptions.len(), 1);

    // Of two who save at the same moment, one is too late.
    let [mut one, mut two] = [Draft::of(&ben), Draft::of(&ben)];
    one.edit(Edit::Name("One".into()));
    two.edit(Edit::Name("Two".into()));
    let (first, second) =
        tokio::join!(save(&console.bearer, &one), save(&other, &two));
    let (winner, statuses) = match first.0 {
        200 => ("One", (first.0, second.0)),
        _ => ("Two", (second.0, first.0)),
    };
    assert_eq!(statuses, (200, 409), "{first:?} {second:?}");
    assert_eq!(console.account("ben").await.name, winner);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_account_that_owns_a_library_cannot_be_deleted(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let new = json!(ben(&console.people().await));
    console.ask(Method::POST, PEOPLE, new).await;
    let ben = console.account("ben").await.id;
    sqlx::query(
        "INSERT INTO libraries (id, name, library_type, paths, private_owner_id) \
         VALUES ($1, 'Holidays', 'personal_videos', ARRAY['/media/own'], $2)",
    )
    .bind(Uuid::now_v7())
    .bind(ben)
    .execute(&pool)
    .await?;
    let refused = console.ask(Method::DELETE, &person(ben), json!(null)).await;
    let words = "This account owns a private library and cannot be deleted. \
                 Switch it off instead";
    assert_eq!(refused, (409, words.into()));
    assert_eq!(console.account("ben").await.id, ben);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn somebody_is_signed_out_everywhere_or_on_one_device(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let new = json!(ben(&console.people().await));
    console.ask(M::POST, PEOPLE, new).await;
    let [one, other] = [
        console.sign_in("ben", PASSWORD).await.unwrap(),
        console.sign_in("ben", PASSWORD).await.unwrap(),
    ];
    let ben = console.account("ben").await;
    assert_eq!(ben.devices.len(), 2);
    let address = ben.devices[0].address.as_deref();
    assert_eq!(address, Some("127.0.0.1"));
    let start = recorded(&pool).await?.len();

    // The list has the device that was here last first.
    let of = |device: Uuid| {
        let path = DEVICE.replace("{id}", &ben.id.to_string());
        path.replace("{device}", &device.to_string())
    };
    let last = of(ben.devices[0].id);
    let gone = console.ask(M::DELETE, &last, json!(null)).await;
    assert_eq!(gone, (200, String::new()));
    assert!(console.is_in(&one).await && !console.is_in(&other).await);
    let left = console.account("ben").await.devices;
    let left = left.iter().map(|device| device.id).collect::<Vec<_>>();
    assert_eq!(left, [ben.devices[1].id]);
    let again = console.ask(M::DELETE, &last, json!(null)).await;
    assert_eq!(again, (404, "This device is not there any more".into()));
    let anna = console.account("anna").await.id;
    let path =
        of(ben.devices[1].id).replace(&ben.id.to_string(), &anna.to_string());
    let wrong = console.ask(M::DELETE, &path, json!(null)).await;
    assert_eq!(wrong.0, 404, "it is not one of hers");

    let path = SIGN_OUT.replace("{id}", &ben.id.to_string());
    let out = console.ask(M::POST, &path, json!(null)).await;
    assert_eq!(out, (200, String::new()));
    assert!(!console.is_in(&one).await);
    assert!(console.sign_in("ben", PASSWORD).await.is_some());

    let rows = recorded(&pool).await?.split_off(start);
    let told = rows.iter().map(|(action, words)| (&**action, &**words));
    let name = &ben.devices[0].name;
    let forgot = format!("Signed ben out on {name} and forgot it");
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            ("user.remove_device", &*forgot),
            ("user.sign_out", "Signed ben out everywhere"),
        ]
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nobody_locks_themselves_or_everybody_out(pool: PgPool) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let all = console.people().await;
    let (admin, user) = (role(&all, "admin"), role(&all, "user"));
    let anna = console.account("anna").await;
    let herself = Wanted {
        username: None,
        name: anna.name.clone(),
        password: None,
        roles: anna.roles.clone(),
        libraries: None,
        active: true,
        exceptions: None,
        seen: None,
    };
    let path = person(anna.id);
    let role_less = "You cannot take a role away from yourself";
    for (method, body, words) in [
        (
            M::PUT,
            json!(Wanted {
                active: false,
                ..herself.clone()
            }),
            "You cannot switch your own account off",
        ),
        (
            M::PUT,
            json!(Wanted {
                roles: vec![user],
                ..herself.clone()
            }),
            role_less,
        ),
        (M::DELETE, json!(null), "Cannot delete your own account"),
    ] {
        let refused = console.ask(method, &path, body).await;
        assert_eq!(refused, (400, words.into()));
    }
    let more = Wanted {
        roles: vec![admin, user],
        ..herself.clone()
    };
    let done = console.ask(M::PUT, &path, json!(more)).await;
    assert_eq!(done, (200, String::new()), "another role is no loss");

    // Ben is an administrator as well, but nobody can sign in as Eve.
    for name in ["ben", "eve"] {
        let new = Wanted {
            username: Some(name.into()),
            roles: vec![admin, user],
            ..ben(&all)
        };
        let added = console.ask(M::POST, PEOPLE, json!(new)).await;
        assert_eq!(added, (200, String::new()));
    }
    let eve = console.account("eve").await.id;
    sqlx::query("DELETE FROM user_credentials WHERE user_id = $1")
        .bind(eve)
        .execute(&pool)
        .await?;
    let bearer = console.sign_in("ben", PASSWORD).await.unwrap();
    let demoted = Wanted {
        roles: vec![user],
        ..herself.clone()
    };
    let done = console.send(&bearer, M::PUT, &path, json!(demoted)).await;
    assert_eq!(done, (200, String::new()), "Ben is still there");
    let promoted = json!(Wanted {
        roles: vec![admin],
        ..herself
    });
    let done = console.send(&bearer, M::PUT, &path, promoted).await;
    assert_eq!(done, (200, String::new()));

    // Anna cannot sign in any more either, so Ben is the last one.
    sqlx::query("DELETE FROM user_credentials WHERE user_id = $1")
        .bind(anna.id)
        .execute(&pool)
        .await?;
    let ben = console.account("ben").await;
    let last = "This is the last administrator who can sign in. Make somebody \
                else an administrator first";
    let as_he_is = Wanted {
        username: None,
        name: ben.name.clone(),
        password: None,
        roles: ben.roles.clone(),
        libraries: None,
        active: true,
        exceptions: None,
        seen: None,
    };
    for wanted in [
        Wanted {
            active: false,
            ..as_he_is.clone()
        },
        Wanted {
            roles: vec![user],
            ..as_he_is
        },
    ] {
        let path = person(ben.id);
        let refused = console.ask(M::PUT, &path, json!(wanted)).await;
        assert_eq!(refused, (409, last.into()));
    }
    let still = console.account("ben").await;
    assert_eq!((still.active, still.roles), (true, ben.roles));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_an_administrator_changes_an_administrator(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let helper = console.helper().await?;
    let anna = console.account("anna").await;
    let as_she_is = Wanted {
        username: None,
        name: anna.name.clone(),
        password: None,
        roles: anna.roles.clone(),
        libraries: None,
        active: true,
        exceptions: None,
        seen: None,
    };
    let renamed = Wanted {
        name: "Boss".into(),
        ..as_she_is.clone()
    };
    let off = Wanted {
        active: false,
        ..as_she_is.clone()
    };
    let blind = Wanted {
        libraries: Some(vec![]),
        ..as_she_is.clone()
    };
    let silent = decided("media:stream", false, None);
    let silent = Wanted {
        exceptions: Some(vec![silent]),
        ..as_she_is
    };
    let (path, id) = (person(anna.id), anna.id.to_string());
    let older = |route: &str| route.replace("{id}", &id);
    for (method, path, body) in [
        (M::PUT, path.clone(), json!(renamed)),
        (M::PUT, path.clone(), json!(off)),
        (M::PUT, path.clone(), json!(blind)),
        (M::PUT, path.clone(), json!(silent)),
        (
            M::PUT,
            older(v1::admin::USER_ITEM),
            json!({"display_name": "Boss"}),
        ),
        (
            M::PUT,
            older(v1::admin::USER_CONTENT_ACCESS),
            json!({"all_libraries": false, "library_ids": [],
                "expected_revision": 1}),
        ),
        (
            M::POST,
            older(v1::roles::OVERRIDE_PERMISSION),
            json!({"user_id": id, "permission": "media:stream",
                "granted": false, "reason": null}),
        ),
    ] {
        let refused = console.send(&helper, method, &path, body).await;
        assert_eq!(refused, (403, PROTECTED.into()), "{path}");
    }
    let still = console.account("anna").await;
    assert_eq!((still.name.as_str(), still.active), ("Anna", true));
    assert_eq!(still.libraries, None);
    let done = console.ask(M::PUT, &path, json!(renamed)).await;
    assert_eq!(done, (200, String::new()), "she is one herself");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_an_administrator_signs_an_administrator_out(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let helper = console.helper().await?;
    let television = console.sign_in("anna", PASSWORD).await.unwrap();
    let anna = console.account("anna").await.id.to_string();
    let sessions = v1::admin::USER_SESSIONS.replace("{id}", &anna);
    let sessions: Value = console.get(&sessions).await;
    let one = v1::admin::REVOKE_SESSION
        .replace("{user_id}", &anna)
        .replace("{session_id}", sessions[0]["id"].as_str().unwrap());
    let everywhere = SIGN_OUT.replace("{id}", &anna);
    for (method, path) in [(M::POST, &everywhere), (M::DELETE, &one)] {
        let refused = console.send(&helper, method, path, json!(null)).await;
        assert_eq!(refused, (403, PROTECTED.into()), "{path}");
    }
    assert!(console.is_in(&television).await);
    assert!(console.is_in(&console.bearer).await);
    let done = console.ask(M::POST, &everywhere, json!(null)).await;
    assert_eq!(done, (200, String::new()));
    assert!(!console.is_in(&television).await);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_an_administrator_removes_a_device_of_an_administrator(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let helper = console.helper().await?;
    let television = console.sign_in("anna", PASSWORD).await.unwrap();
    let anna = console.account("anna").await;
    let mut devices = anna.devices.iter();
    let device = devices.find(|one| one.name == "anna's television");
    let path = DEVICE
        .replace("{id}", &anna.id.to_string())
        .replace("{device}", &device.unwrap().id.to_string());
    let gone = json!(null);
    let refused = console
        .send(&helper, Method::DELETE, &path, gone.clone())
        .await;
    assert_eq!(refused, (403, PROTECTED.into()));
    assert!(console.is_in(&television).await);
    let done = console.ask(Method::DELETE, &path, gone).await;
    assert_eq!(done, (200, String::new()));
    assert!(!console.is_in(&television).await);
    Ok(())
}

const FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) \
                       Gecko/20100101 Firefox/146.0";
const SAFARI: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) \
                      AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 \
                      Mobile/15E148 Safari/604.1";

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_browser_is_listed_and_signed_out_like_a_device(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let new = json!(ben(&console.people().await));
    console.ask(M::POST, PEOPLE, new).await;
    let desk = console.browse("ben", FIREFOX, None).await;
    let phone = console.browse("ben", SAFARI, None).await;
    let television = console.sign_in("ben", PASSWORD).await.unwrap();
    let named = |one: &Account, names: &[&str]| {
        let all = one.devices.iter().map(|device| &*device.name);
        assert_eq!(
            all.collect::<BTreeSet<_>>(),
            names.iter().copied().collect()
        );
    };
    let before = console.account("ben").await;
    let all = ["Firefox on Linux", "Safari on iPhone", "ben's television"];
    named(&before, &all);
    let find = |one: &Account, name: &str| {
        let mut all = one.devices.iter();
        all.find(|device| device.name == name).unwrap().clone()
    };
    let safari = find(&before, "Safari on iPhone");
    assert_eq!(safari.platform.as_deref(), Some("ios"));
    assert_eq!(safari.address.as_deref(), Some("127.0.0.1"));
    assert!(before.devices.iter().all(|device| !device.here));

    // Once a day it goes on in another session, and is still the same one.
    let desk = console.browse("ben", FIREFOX, Some(&desk)).await;
    let after = console.account("ben").await;
    named(&after, &all);
    let firefox = find(&before, "Firefox on Linux");
    assert_eq!(find(&after, "Firefox on Linux").id, firefox.id);

    let anna = console.account("anna").await;
    let path = |account: Uuid, device: Uuid| {
        let path = DEVICE.replace("{id}", &account.to_string());
        path.replace("{device}", &device.to_string())
    };
    let start = recorded(&pool).await?.len();
    let hers = path(anna.id, firefox.id);
    let gone = (404, "This device is not there any more".to_owned());
    let wrong = console.ask(M::DELETE, &hers, json!(null)).await;
    assert_eq!(wrong, gone, "it is not one of hers");
    let his = path(before.id, firefox.id);
    let auth = console.state.auth_service();
    let ticket = auth
        .issue_playback_session(before.id, None, Duration::hours(6))
        .await?;
    let ticket = ticket.as_str();
    assert!(auth.validate_session_token(ticket).await.is_ok());
    // Two people can decide the same at the same moment.
    let end = || console.ask(M::DELETE, &his, json!(null));
    let (one, other) = tokio::join!(end(), end());
    let done = (200, String::new());
    assert!(one == done || other == done, "{one:?} {other:?}");
    assert!([&done, &gone].contains(&&one), "{one:?}");
    assert!([&done, &gone].contains(&&other), "{other:?}");
    assert!(!console.browses(&desk).await);
    let goes_on = console.server.post(GO_ON).add_header("cookie", &desk);
    let goes_on = goes_on.add_header(OURS, "1").await;
    assert_eq!(goes_on.status_code(), StatusCode::UNAUTHORIZED);
    assert!(auth.validate_session_token(ticket).await.is_err());
    assert!(console.browses(&phone).await && console.is_in(&television).await);
    named(&console.account("ben").await, &all[1..]);
    let again = console.ask(M::DELETE, &his, json!(null)).await;
    assert_eq!(again, gone);
    let rows = recorded(&pool).await?.split_off(start);
    let ended = ("user.end_session".into(), "Ended a session of ben".into());
    assert_eq!(rows, [ended]);
    let noted = "SELECT before->>'app', before->>'address' FROM server_changes
                 WHERE action = 'user.end_session'";
    let noted: (String, String) =
        sqlx::query_as(noted).fetch_one(&pool).await?;
    assert_eq!(noted, (FIREFOX.into(), "127.0.0.1".into()));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_browser_of_an_administrator_is_theirs_to_sign_out(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let helper = console.helper().await?;
    let browser = console.browse("anna", FIREFOX, None).await;
    let anna = console.account("anna").await;
    // The other one that she has says nothing about itself.
    let here = anna.devices.iter().filter(|device| device.here);
    let here = here.map(|device| &*device.name).collect::<Vec<_>>();
    assert_eq!(here, ["Unknown app"]);
    let mut devices = anna.devices.iter();
    let firefox = devices.find(|one| one.name == "Firefox on Linux").unwrap();
    let looks = console.server.get(PEOPLE).add_header("cookie", &browser);
    let looks = looks.add_header("user-agent", SAFARI).await;
    let all: People = data(looks.json());
    let devices = all.accounts.iter().flat_map(|one| &one.devices);
    let here = devices.filter(|device| device.here);
    let here = here.map(|one| (one.id, &*one.name)).collect::<Vec<_>>();
    let now = "Safari on iPhone";
    assert_eq!(here, [(firefox.id, now)], "it says so at this moment");
    let path = DEVICE
        .replace("{id}", &anna.id.to_string())
        .replace("{device}", &firefox.id.to_string());
    let gone = json!(null);
    let refused = console
        .send(&helper, Method::DELETE, &path, gone.clone())
        .await;
    assert_eq!(refused, (403, PROTECTED.into()));
    assert!(console.browses(&browser).await);
    let done = console.ask(Method::DELETE, &path, gone).await;
    assert_eq!(done, (200, String::new()));
    assert!(!console.browses(&browser).await);
    Ok(())
}

/// A script that knows no better signs in for every question.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_list_of_sign_ins_ends_somewhere(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let new = json!(ben(&console.people().await));
    console.ask(Method::POST, PEOPLE, new).await;
    let id = console.account("ben").await.id;
    // Signing in for real takes a moment each time, on purpose.
    let many = "WITH made AS (
                    INSERT INTO auth_sessions (user_id, session_token_hash,
                        expires_at, last_activity, user_agent)
                    SELECT $1, lpad(n::text, 64, '0'), now() + '1 day',
                           now() - n * interval '1 minute', 'script-' || n
                    FROM generate_series(1, 23) AS n
                    RETURNING id, session_token_hash
                )
                INSERT INTO auth_refresh_tokens (user_id, token_hash,
                    session_id, expires_at, family_id)
                SELECT $1, session_token_hash, id, now() + '30 days',
                       uuidv7()
                FROM made";
    sqlx::query(many).bind(id).execute(&pool).await?;
    let ben = console.account("ben").await;
    assert_eq!((ben.devices.len(), ben.unlisted), (20, 3));
    assert_eq!(ben.devices[0].name, "script-1");
    assert_eq!(ben.devices[19].name, "script-20");
    let path = SIGN_OUT.replace("{id}", &id.to_string());
    console.ask(Method::POST, &path, json!(null)).await;
    let ben = console.account("ben").await;
    assert_eq!((ben.devices, ben.unlisted), (Vec::new(), 0));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_part_of_an_account_needs_its_own_permission(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let films = library(&pool, "Films").await?;
    let all = console.people().await;
    let (admin, user, guest) =
        (role(&all, "admin"), role(&all, "user"), role(&all, "guest"));
    let helpers = [
        ("names", "users:update"),
        ("rights", "users:manage_roles"),
        ("adder", "users:create"),
    ];
    let mut bearers = Vec::new();
    for (name, permission) in helpers {
        let new = Wanted {
            username: Some(name.into()),
            ..ben(&all)
        };
        console.ask(M::POST, PEOPLE, json!(new)).await;
        let id = console.account(name).await.id;
        let rbac = &console.state.unit_of_work().rbac;
        rbac.override_user_permission(id, permission, true, id, None)
            .await?;
        bearers.push(console.sign_in(name, PASSWORD).await.unwrap());
    }
    let [names, rights, adder] = &bearers[..] else {
        panic!()
    };
    console.ask(M::POST, PEOPLE, json!(ben(&all))).await;
    let ben_id = console.account("ben").await.id;
    let path = person(ben_id);
    let as_he_is = Wanted {
        username: None,
        name: "Ben Müller".into(),
        password: None,
        ..ben(&all)
    };
    let renamed = Wanted {
        name: "Benjamin".into(),
        ..as_he_is.clone()
    };
    let some = Wanted {
        libraries: Some(vec![films]),
        ..renamed.clone()
    };
    let other = Wanted {
        roles: vec![guest],
        ..some.clone()
    };
    let boss = Wanted {
        roles: vec![admin],
        ..other.clone()
    };
    let decide = |right, allowed| Wanted {
        exceptions: Some(vec![decided(right, allowed, None)]),
        ..other.clone()
    };
    let scans = decide("libraries:scan", true);
    let alone = decide("sync:join", false);
    let together = decide("sync:join", true);
    let word = Wanted {
        password: Some("Another#456".into()),
        ..other.clone()
    };
    let need =
        |permission: &str| format!("This needs the permission {permission}");
    for (who, wanted, expected) in [
        (rights, &renamed, Err(need("users:update"))),
        (names, &renamed, Ok(())),
        (names, &some, Err(need("users:manage_roles"))),
        (rights, &some, Ok(())),
        (names, &other, Err(need("users:manage_roles"))),
        (rights, &other, Ok(())),
        (
            rights,
            &boss,
            Err("Only an administrator can give or take the administrator \
                 role"
                .into()),
        ),
        (
            names,
            &word,
            Err("Administrator role required to reset a password".into()),
        ),
        (names, &alone, Err(need("users:manage_roles"))),
        (rights, &alone, Ok(())),
        (rights, &together, Ok(())),
        (
            rights,
            &scans,
            Err("You can only give rights that you have yourself, and \
                 libraries:scan is not one of them"
                .into()),
        ),
    ] {
        let (status, said) =
            console.send(who, M::PUT, &path, json!(wanted)).await;
        let expected =
            expected.map_or_else(|why| (403, why), |()| (200, String::new()));
        assert_eq!((status, said), expected, "{wanted:?}");
    }

    // Whoever may only add accounts adds people who watch, and who see no
    // more than they do.
    library(&pool, "Family").await?;
    let who = console.account("adder").await;
    let restricted = Wanted {
        username: None,
        name: who.name,
        password: None,
        libraries: Some(vec![films]),
        ..ben(&all)
    };
    let path = person(who.id);
    let done = console.ask(M::PUT, &path, json!(restricted)).await;
    assert_eq!(done, (200, String::new()));
    let eve = Wanted {
        username: Some("eve".into()),
        ..ben(&all)
    };
    for (wanted, expected) in [
        (
            Wanted {
                roles: vec![admin],
                ..eve.clone()
            },
            403,
        ),
        (
            Wanted {
                exceptions: scans.exceptions,
                ..eve.clone()
            },
            403,
        ),
        (
            Wanted {
                libraries: Some(vec![]),
                ..eve.clone()
            },
            403,
        ),
        (
            Wanted {
                roles: vec![user],
                ..eve
            },
            200,
        ),
    ] {
        let (status, said) =
            console.send(adder, M::POST, PEOPLE, json!(wanted)).await;
        assert_eq!(status, expected, "{said}");
    }
    let old = json!({
        "username": "ida", "display_name": "Ida", "password": PASSWORD,
    });
    let done = console.send(adder, M::POST, v1::admin::USERS, old).await;
    assert_eq!(done, (200, String::new()));
    for name in ["eve", "ida"] {
        let sees = console.account(name).await.libraries;
        assert_eq!(sees, Some(vec![films]), "{name}");
    }

    // Nobody locks themselves out, or lifts what was decided about them.
    let who = console.account("rights").await;
    let herself = Wanted {
        username: None,
        name: who.name.clone(),
        password: None,
        exceptions: Some(vec![
            decided("users:manage_roles", true, None),
            decided("media:stream", false, None),
        ]),
        ..ben(&all)
    };
    let own = person(who.id);
    let refused = console.send(rights, M::PUT, &own, json!(herself)).await;
    let words = "You cannot take a right away from yourself";
    assert_eq!(refused, (400, words.into()));
    let done = console.ask(M::PUT, &own, json!(herself)).await;
    assert_eq!(done, (200, String::new()), "an administrator may");
    let lifted = Wanted {
        exceptions: Some(vec![decided("users:manage_roles", true, None)]),
        ..herself
    };
    let refused = console.send(rights, M::PUT, &own, json!(lifted)).await;
    assert_eq!(refused.0, 403, "{}", refused.1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_right_is_decided_for_one_person_and_left_to_the_roles_again(
    pool: PgPool,
) -> Result<()> {
    use Method as M;

    let console = Console::open(&pool).await?;
    let all = console.people().await;
    let list = console.server.get(v1::roles::PERMISSIONS);
    let list = list.add_header("authorization", &console.bearer).await;
    let list = list.json::<Value>()["data"].clone();
    let mut offered: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["name"].as_str().unwrap().to_owned())
        .collect();
    let mut told: Vec<_> =
        all.rights.iter().map(|right| right.name.clone()).collect();
    offered.sort();
    told.sort();
    assert_eq!(told, offered, "there are words for each right");
    let user = all.roles.iter().find(|role| role.name == "user").unwrap();
    let mut usual = user.rights.clone();
    usual.sort();
    assert_eq!(usual, ["media:stream", "sync:create", "sync:join"]);

    let scan = decided("libraries:scan", true, Some(" helps with the scans "));
    let new = Wanted {
        exceptions: Some(vec![scan]),
        ..ben(&all)
    };
    let added = console.ask(M::POST, PEOPLE, json!(new)).await;
    assert_eq!(added, (200, String::new()));
    let account = console.account("ben").await;
    let by = |exception: Exception| Exception {
        by: Some("Anna".into()),
        ..exception
    };
    let scan = decided("libraries:scan", true, Some("helps with the scans"));
    assert_eq!(account.exceptions, [by(scan.clone())]);
    let bearer = console.sign_in("ben", PASSWORD).await.unwrap();
    let active = async || {
        let request = console.server.get(v1::scan::ACTIVE);
        let answer = request.add_header("authorization", &bearer).await;
        answer.status_code().as_u16()
    };
    assert_eq!(active().await, 200, "it counts");

    // An older console says nothing about rights, and loses none.
    let path = person(account.id);
    let as_he_is = Wanted {
        username: None,
        name: account.name.clone(),
        password: None,
        ..ben(&all)
    };
    let renamed = Wanted {
        name: "Benjamin".into(),
        ..as_he_is
    };
    let done = console.ask(M::PUT, &path, json!(renamed)).await;
    assert_eq!(done, (200, String::new()));
    assert_eq!(console.account("ben").await.exceptions, [by(scan.clone())]);

    let start = recorded(&pool).await?.len();
    let play = decided("media:stream", false, None);
    for (exceptions, then) in [
        (
            vec![scan.clone(), play.clone()],
            vec![by(scan), by(play.clone())],
        ),
        (vec![play.clone()], vec![by(play)]),
        (vec![], vec![]),
        (vec![], vec![]),
    ] {
        let wanted = Wanted {
            exceptions: Some(exceptions),
            ..renamed.clone()
        };
        let done = console.ask(M::PUT, &path, json!(wanted)).await;
        assert_eq!(done, (200, String::new()));
        assert_eq!(console.account("ben").await.exceptions, then);
    }
    assert_eq!(active().await, 403);
    let rows = recorded(&pool).await?.split_off(start);
    let told = rows.iter().map(|(action, words)| (&**action, &**words));
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            ("user.permission", "Denied media:stream for ben"),
            ("user.permission", "Left libraries:scan to the roles of ben"),
            ("user.permission", "Left media:stream to the roles of ben"),
        ]
    );

    let long = "a".repeat(201);
    for (exception, words) in [
        (
            decided("media:delete", true, None),
            "There is no right called media:delete",
        ),
        (
            decided("users:read", true, Some(&long)),
            "Give a shorter reason",
        ),
    ] {
        let exceptions = Some(vec![exception]);
        let wanted = Wanted {
            exceptions,
            ..renamed.clone()
        };
        let refused = console.ask(M::PUT, &path, json!(wanted)).await;
        assert_eq!(refused, (400, words.into()));
    }
    Ok(())
}
