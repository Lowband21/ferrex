//! A browser signs in with cookies, and only our own pages can use them.

use anyhow::Result;
use axum::http::{HeaderValue, StatusCode, header::SET_COOKIE};
use axum_test::TestResponse;
use console::{Console, data};
use ferrex_console::{
    browser::{GO_ON, LOGIN, OURS, Person, SESSION},
    health,
};
use serde_json::json;
use sqlx::PgPool;

mod common;
#[path = "fixtures/console.rs"]
mod console;

/// What a browser would send along next time.
fn cookies(answer: &TestResponse) -> String {
    let all = answer.headers().get_all(SET_COOKIE).iter();
    let pairs = all.map(|cookie| {
        let cookie = cookie.to_str().unwrap();
        cookie.split(';').next().unwrap().to_owned()
    });
    pairs.collect::<Vec<_>>().join("; ")
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_browser_signs_in_goes_on_and_leaves(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let server = &console.server;
    let ours = HeaderValue::from_static("1");
    let login = json!({"username": "anna", "password": "Password#123"});

    let foreign = server.post(LOGIN).json(&login).await;
    assert_eq!(foreign.status_code(), StatusCode::FORBIDDEN);
    let wrong = json!({"username": "anna", "password": "guess"});
    let wrong = server
        .post(LOGIN)
        .add_header(OURS, &ours)
        .json(&wrong)
        .await;
    assert_eq!(wrong.status_code(), StatusCode::UNAUTHORIZED);
    assert_eq!(cookies(&wrong), "");

    let answer = server
        .post(LOGIN)
        .add_header(OURS, &ours)
        .json(&login)
        .await;
    answer.assert_status_ok();
    assert!(!answer.text().contains("token"), "no script may see it");
    let anna = Person {
        name: "Anna".into(),
        looks_after: true,
    };
    let first = cookies(&answer);
    assert_eq!(data::<Person>(answer.json()), anna);

    let who = server.get(SESSION).add_header("cookie", &first).await;
    assert_eq!(data::<Person>(who.json()), anna);
    // A page of another program can make the browser send its cookies.
    let look = || server.post(health::LOOK_AGAIN).add_header("cookie", &first);
    let foreign = look().await;
    assert_eq!(foreign.status_code(), StatusCode::UNAUTHORIZED);
    let own = look().add_header(OURS, &ours).await;
    assert!(own.status_code().is_success(), "{}", own.text());

    let renew = || {
        let next = server.post(GO_ON).add_header("cookie", &first);
        next.add_header(OURS, &ours)
    };
    let next = renew().await;
    next.assert_status_ok();
    let second = cookies(&next);
    assert_ne!(first, second);
    // Another page of the same browser noticed it at the same moment.
    let other = renew().await;
    other.assert_status_ok();
    assert_eq!(cookies(&other), second);
    let who = server.get(SESSION).add_header("cookie", &second).await;
    who.assert_status_ok();

    let leave = server.delete(SESSION).add_header("cookie", &second);
    let leave = leave.add_header(OURS, &ours).await;
    assert_eq!(leave.status_code(), StatusCode::NO_CONTENT);
    assert_eq!(cookies(&leave), "ferrex_session=; ferrex_renewal=");
    let who = server.get(SESSION).add_header("cookie", &second).await;
    assert_eq!(who.status_code(), StatusCode::UNAUTHORIZED);
    Ok(())
}
