//! A browser signs in with cookies, and only our own pages can use them.

use anyhow::Result;
use axum::{
    body::Body,
    http::{
        HeaderValue, Request, StatusCode,
        header::{COOKIE, SET_COOKIE},
    },
};
use axum_test::TestResponse;
use console::{Console, data};
use ferrex_console::{
    browser::{ENROLL, GO_ON, LOGIN, OURS, Person, SESSION},
    health,
};
use ferrex_core::api::routes::v1;
use ferrex_server::infra::http_app::create_app;
use serde_json::json;
use sqlx::PgPool;
use std::time::Duration;
use tokio::time::sleep;
use tower::ServiceExt;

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
    // A phone begins a name with a capital letter.
    let login = json!({"username": "Anna", "password": "Password#123"});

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
    let first = cookies(&answer);
    let foreign = server.post(ENROLL).add_header("cookie", &first).await;
    foreign.assert_status(StatusCode::UNAUTHORIZED);
    let ours_only = server
        .post(ENROLL)
        .add_header("cookie", &first)
        .add_header(OURS, &ours)
        .await;
    ours_only.assert_status_ok();
    assert_eq!(ours_only.headers()["cache-control"], "no-store");
    let anna = data::<Person>(answer.json());
    assert_eq!(anna.name, "Anna");
    assert!(anna.access.is_administrator());

    let who = server.get(SESSION).add_header("cookie", &first).await;
    assert_eq!(data::<Person>(who.json()), anna);
    // A proxy in front of the server may ask for a password of its own.
    let proxied = server.get(SESSION).add_header("cookie", &first);
    let proxied = proxied.add_header("authorization", "Basic YTpi").await;
    proxied.assert_status_ok();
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
    // An in-flight retry using the original cookie cannot revive the
    // sign-in, even during the window for concurrent renewals.
    let stale = renew().await;
    stale.assert_status(StatusCode::UNAUTHORIZED);
    assert_eq!(cookies(&stale), "");
    // By the time this refusal arrives the browser may have new cookies.
    let late = server.post(GO_ON).add_header("cookie", &second);
    let late = late.add_header(OURS, &ours).await;
    assert_eq!(late.status_code(), StatusCode::UNAUTHORIZED);
    assert_eq!(cookies(&late), "");
    Ok(())
}

/// Waits until the server waits for a lock of the test.
async fn until_it_waits(pool: &PgPool) -> Result<()> {
    let waits = "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE \
                 datname = current_database() AND wait_event_type = 'Lock')";
    while !sqlx::query_scalar::<_, bool>(waits).fetch_one(pool).await? {
        sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}

/// A renewal works only once, so a browser that never hears what came of it
/// comes again with the same one. That is no theft.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_lost_answer_does_not_end_a_sign_in(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let server = &console.server;
    let ours = HeaderValue::from_static("1");
    let login = json!({"username": "anna", "password": "Password#123"});
    let login = server.post(LOGIN).add_header(OURS, &ours).json(&login);
    let first = cookies(&login.await);
    let renew = |has: &str| {
        let next = server.post(GO_ON).add_header("cookie", has);
        next.add_header(OURS, &ours)
    };
    let who = |has: &str| server.get(SESSION).add_header("cookie", has);

    // The browser goes away at the worst moment, when the database is about
    // to write down that the renewal is used up. A server drops whatever it
    // does for a browser that has gone away.
    sqlx::raw_sql(
        "CREATE FUNCTION wait_for_test() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN PERFORM pg_advisory_xact_lock(1); RETURN NULL; END $$;
         CREATE CONSTRAINT TRIGGER at_the_end
             AFTER UPDATE ON auth_refresh_tokens
             DEFERRABLE INITIALLY DEFERRED
             FOR EACH ROW EXECUTE FUNCTION wait_for_test()",
    )
    .execute(&pool)
    .await?;
    let mut held = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(1)")
        .execute(&mut *held)
        .await?;
    let request = Request::post(GO_ON)
        .header(COOKIE, &first)
        .header(OURS, "1")
        .body(Body::empty())?;
    tokio::select! {
        _ = create_app(console.state.clone(), false).oneshot(request) => {
            panic!("nothing is written down yet")
        }
        waits = until_it_waits(&pool) => waits?,
    }
    held.commit().await?;
    let next = renew(&first).await;
    next.assert_status_ok();
    let second = cookies(&next);
    who(&second).await.assert_status_ok();
    let lost = "SELECT count(*) FROM auth_refresh_tokens \
                WHERE revoked_reason = 'answer_lost'";
    let lost: i64 = sqlx::query_scalar(lost).fetch_one(&pool).await?;
    assert_eq!(lost, 1, "it was used up, and nobody had what came of it");

    // The answer fails, but the renewal is used up all the same.
    let lose = "ALTER TABLE user_permissions RENAME TO lost";
    sqlx::query(lose).execute(&pool).await?;
    let broken = renew(&second).await;
    let find = "ALTER TABLE lost RENAME TO user_permissions";
    sqlx::query(find).execute(&pool).await?;
    assert_eq!(broken.status_code(), StatusCode::INTERNAL_SERVER_ERROR);
    let third = cookies(&broken);
    who(&third).await.assert_status_ok();
    let again = renew(&second).await;
    again.assert_status_ok();
    assert_eq!(cookies(&again), third);

    // Where nobody remembers what came of it, it is a theft, and that ends
    // the sign-in.
    let (_, used_up) = second.split_once("ferrex_renewal=").unwrap();
    let theft = json!({"refresh_token": used_up});
    let theft = server.post(v1::auth::REFRESH).json(&theft).await;
    assert_eq!(theft.status_code(), StatusCode::UNAUTHORIZED);
    let end = renew(&third).await;
    assert_eq!(end.status_code(), StatusCode::UNAUTHORIZED);
    Ok(())
}
