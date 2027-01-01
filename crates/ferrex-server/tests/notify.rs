//! Messages to people, as the programs that carry them get them. What those
//! answer is copied from their documentation.

use anyhow::Result;
use axum::http::StatusCode;
use chrono::{TimeDelta, Utc};
use console::Console;
use fake::Fake;
use ferrex_console::connections::{
    self, By, Connections as View, Trial, WantedTarget, Wish,
};
use ferrex_server::infra::{
    config::store::Store,
    connections::{
        ChangeError, Connections,
        notify::{post, watch},
    },
    needs,
};
use ferrex_settings::{catalog::network, wire};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{fs, sync::Arc, time::Duration};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/fake.rs"]
mod fake;

/// <https://docs.ntfy.sh/subscribe/api/#json-message-format>
const NTFY_TOOK_IT: &str = r#"{"id":"sPs71M8A2T","time":1643935928,
    "expires":1643936928,"event":"message","topic":"mytopic","priority":3,
    "tags":["bell"],"title":"Messages from Ferrex arrive here",
    "message":"This is only a test."}"#;
/// <https://docs.discord.com/developers/resources/webhook#execute-webhook>
const DISCORD_TOOK_IT: &str =
    r#"{"id":"1234567890","type":0,"content":"","embeds":[]}"#;

/// Where browsers find the server.
const ADDRESS: &str = "https://films.example.org";
const OVERVIEW: &str = "https://films.example.org/#overview";

fn wanted(by: By, address: String) -> WantedTarget {
    WantedTarget {
        name: "Phone".into(),
        by,
        address,
        wants: Wish::ALL.into(),
        ..WantedTarget::default()
    }
}

/// Why a message does not arrive, as the test button says it.
async fn why(target: WantedTarget) -> String {
    let home = TempDir::new().unwrap();
    let all = Connections::open(home.path());
    match all.try_target(None, target, None).await {
        Err(ChangeError::Refused(why)) => why,
        other => panic!("{other:?}"),
    }
}

async fn arrives(target: WantedTarget, address: Option<&str>) {
    let home = TempDir::new().unwrap();
    let all = Connections::open(home.path());
    all.try_target(None, target, address).await.unwrap();
}

#[tokio::test]
async fn ntfy_gets_the_message_as_json() {
    let ntfy = Fake::saying(200, NTFY_TOOK_IT).await;
    let topic = format!("{}/mytopic", ntfy.address);
    let token = Some("tk_AgQdq7mVBoFD37zQVN29RhuMzNIz2".into());
    let with_token = WantedTarget {
        password: token,
        ..wanted(By::Ntfy, topic.clone())
    };
    arrives(with_token, Some(ADDRESS)).await;
    let user = ("testuser", "fakepassword");
    let with_password = WantedTarget {
        user: user.0.into(),
        password: Some(user.1.into()),
        ..wanted(By::Ntfy, topic)
    };
    arrives(with_password, None).await;
    let [first, second] = &ntfy.asked()[..] else {
        panic!()
    };
    assert_eq!(first.path, "/", "the topic is not part of the address");
    assert_eq!(first.body["topic"], "mytopic");
    assert_eq!(first.body["title"], "Messages from Ferrex arrive here");
    assert!(first.body["priority"].is_u64() && first.body["tags"].is_array());
    assert_eq!(first.body["click"], OVERVIEW);
    assert_eq!(second.body.get("click"), None);
    let token = "Bearer tk_AgQdq7mVBoFD37zQVN29RhuMzNIz2";
    assert_eq!(first.header("authorization"), token);
    let basic = "Basic dGVzdHVzZXI6ZmFrZXBhc3N3b3Jk";
    assert_eq!(second.header("authorization"), basic);
}

#[tokio::test]
async fn a_message_that_ntfy_does_not_take_says_why() {
    let refusal = r#"{"code":40101,"http":401,"error":"unauthorized",
        "link":"https://ntfy.sh/docs/publish/#authentication"}"#;
    let ntfy = Fake::saying(401, refusal).await;
    let target = wanted(By::Ntfy, format!("{}/mytopic", ntfy.address));
    let said = why(target.clone()).await;
    assert!(said.contains("Enter a name and a password"), "{said}");
    let wrong = WantedTarget {
        password: Some("tk_1".into()),
        ..target
    };
    let said = why(wrong).await;
    assert!(said.contains("does not accept the name"), "{said}");

    let page = "<html>the family's private photos</html>";
    let other = Fake::saying(200, page).await;
    let said = why(wanted(By::Ntfy, format!("{}/a", other.address))).await;
    assert_eq!(said, "What answers there is not ntfy. Check the address");
}

#[tokio::test]
async fn discord_gets_the_message_as_an_embed() {
    let discord = Fake::saying(200, DISCORD_TOOK_IT).await;
    let address = format!(
        "{}/api/webhooks/223704706495545344/3d89bb7",
        discord.address
    );
    arrives(wanted(By::Discord, address.clone()), None).await;
    let asked = discord.asked().remove(0);
    let path = "/api/webhooks/223704706495545344/3d89bb7?wait=true";
    assert_eq!(asked.path, path, "it only says how it went if asked");
    let embed = &asked.body["embeds"][0];
    assert_eq!(embed["title"], "Messages from Ferrex arrive here");
    assert_eq!(embed.get("url"), None);
    assert_eq!(asked.body["allowed_mentions"], json!({"parse": []}));
    arrives(wanted(By::Discord, address), Some(ADDRESS)).await;
    let asked = discord.asked().remove(1);
    assert_eq!(asked.body["embeds"][0]["url"], OVERVIEW);

    let gone = r#"{"message": "Unknown Webhook", "code": 10015}"#;
    let discord = Fake::saying(404, gone).await;
    let address = format!("{}/api/webhooks/2/3d89bb7", discord.address);
    let said = why(wanted(By::Discord, address)).await;
    assert!(
        said.contains("does not know this webhook any more"),
        "{said}"
    );
}

/// People say that Discord takes no link to a name without a dot.
#[tokio::test]
async fn a_link_that_discord_refuses_is_in_the_text() {
    let refusal = r#"{"code": 50035, "message": "Invalid Form Body"}"#;
    let discord = Fake::answering(move |asked| {
        if asked.body["embeds"][0].get("url").is_some() {
            (StatusCode::BAD_REQUEST, refusal.into())
        } else {
            (StatusCode::OK, DISCORD_TOOK_IT.into())
        }
    })
    .await;
    let address = format!("{}/api/webhooks/2/3d89bb7", discord.address);
    arrives(wanted(By::Discord, address), Some("http://nas:3000")).await;
    let asked = discord.asked().remove(1);
    let text = asked.body["embeds"][0]["description"].as_str().unwrap();
    assert!(text.starts_with("This is only a test."), "{text}");
    assert!(text.ends_with("\n\nhttp://nas:3000/#overview"), "{text}");
}

#[tokio::test]
async fn a_webhook_gets_names_that_stay_the_same() {
    let program = Fake::saying(204, "").await;
    let address = format!("{}/hook?from=ferrex", program.address);
    arrives(wanted(By::Webhook, address.clone()), None).await;
    arrives(wanted(By::Webhook, address), Some(ADDRESS)).await;
    let [asked, with_link] = &program.asked()[..] else {
        panic!()
    };
    assert_eq!(asked.path, "/hook?from=ferrex");
    let names: Vec<_> = asked.body.as_object().unwrap().keys().collect();
    let wanted_names =
        ["about", "at", "event", "link", "text", "title", "urgent"];
    assert_eq!(names, wanted_names);
    assert_eq!(asked.body["event"], "test");
    assert_eq!(asked.body["link"], Value::Null);
    assert_eq!(with_link.body["link"], OVERVIEW);

    let program = Fake::saying(500, "a stack trace with secrets").await;
    let said = why(wanted(By::Webhook, program.address.clone())).await;
    let wanted = "What should answer there has a problem of its own (error \
                  500). Try it again in a while. If that does not help, \
                  restart it or look into its log";
    assert_eq!(said, wanted);
}

async fn library(pool: &PgPool, name: &str, kind: &str) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries(id, name, library_type, paths) \
         VALUES ($1, $2, $3, ARRAY['/media/' || $2])",
    )
    .bind(id)
    .bind(name)
    .bind(kind)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn film(pool: &PgPool, library: Uuid, number: i64) -> Result<()> {
    let (id, file) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO media_files \
             (id, library_id, media_id, media_type, file_path, filename, \
              file_size) \
         VALUES ($1, $2, $3, 'movie', '/media/' || $1::text, 'a.mkv', 1)",
    )
    .bind(file)
    .bind(library)
    .bind(id)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO movie_references \
             (id, library_id, file_id, tmdb_id, title) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(library)
    .bind(file)
    .bind(number)
    .bind(format!("Film {number}"))
    .execute(pool)
    .await?;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn new_titles_are_one_message_once_the_scan_is_done(
    pool: PgPool,
) -> Result<()> {
    let program = Fake::saying(200, "{}").await;
    let home = TempDir::new()?;
    let all = Connections::open(home.path());
    all.add_target(wanted(By::Webhook, program.address.clone()))?;
    let films = library(&pool, "Films", "movies").await?;
    film(&pool, films, 1).await?;
    let start = Utc::now();
    watch::titles(&all, &pool, start).await?;
    for number in 2..=24 {
        film(&pool, films, number).await?;
    }
    watch::titles(&all, &pool, start + TimeDelta::seconds(30)).await?;
    assert_eq!(waiting(&all), 0, "more may come");
    let work = "INSERT INTO orchestrator_jobs \
                    (library_id, kind, payload, priority, state, dedupe_key) \
                VALUES ($1, 0, '{}', 1, 'leased', 'a')";
    sqlx::query(work).bind(films).execute(&pool).await?;
    let later = start + TimeDelta::minutes(5);
    watch::titles(&all, &pool, later).await?;
    assert_eq!(waiting(&all), 0, "the scan still goes on");
    sqlx::query("DELETE FROM orchestrator_jobs")
        .execute(&pool)
        .await?;
    watch::titles(&all, &pool, later).await?;
    watch::titles(&all, &pool, later).await?;
    assert_eq!(waiting(&all), 1);

    // The server starts again before the message is sent, and somebody has
    // written down where browsers find it.
    drop(all);
    let address = format!("{} = \"{ADDRESS}\"\n", network::ADDRESS.name());
    fs::write(home.path().join("ferrex.toml"), address)?;
    let settings = Arc::new(Store::open(home.path().into()));
    let all = Connections::open(home.path());
    watch::titles(&all, &pool, later).await?;
    let stop = CancellationToken::new();
    tokio::spawn(post::deliver(all.clone(), settings, stop.clone()));
    let asked = program.wait_for(1).await;
    assert_eq!(asked[0].body["title"], "23 new films");
    assert_eq!(asked[0].body["link"], Value::Null, "a family gets this");
    let text = asked[0].body["text"].as_str().unwrap();
    assert!(text.starts_with("Film 10\nFilm 11\n"), "{text}");
    assert!(text.ends_with("\nand 3 more"), "{text}");
    assert!(!text.contains("Film 1\n"), "it was there before");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(program.asked().len(), 1);
    assert_eq!(waiting(&all), 0);
    stop.cancel();
    Ok(())
}

fn waiting(all: &Connections) -> usize {
    all.now().targets.keys().map(|id| all.delivery(id).1).sum()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_mistake_in_the_file_is_the_same_on_another_line(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (state, all) = (&console.state, console.state.connections());
    fs::create_dir_all(all.path().parent().unwrap())?;
    let stop = CancellationToken::new();
    tokio::spawn(needs::watch(state.clone(), stop.clone()));
    let wrong = async |text: &str| {
        fs::write(all.path(), text).unwrap();
        all.refresh();
        state.needs().look_again().await;
        let needs = state.needs().list(|_| true).into_iter();
        let keys = needs.map(|need| need.key);
        let keys = keys.filter(|key| key.starts_with("connection:"));
        keys.collect::<Vec<_>>()
    };
    let text = "[keys.a]\nname = 5\n";
    let first = wrong(text).await;
    assert_eq!(first.len(), 1);
    let below = wrong(&format!("# For the kitchen.\n{text}")).await;
    assert_eq!(below, first, "otherwise it is told as over, and again");
    stop.cancel();
    Ok(())
}

/// Enters where browsers find the server.
async fn enter_address(console: &Console) {
    let change = json!({"key": network::ADDRESS.name(), "value": ADDRESS});
    let change = json!({"changes": [change]});
    let request = console.server.put(wire::SETTINGS).json(&change);
    let changed = request.add_header("authorization", &console.bearer).await;
    changed.assert_status_ok();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_needs_somebody_leads_to_the_page_that_helps(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    enter_address(&console).await;
    let (state, all) = (&console.state, console.state.connections());
    let program = Fake::saying(200, "{}").await;
    all.add_target(wanted(By::Webhook, program.address.clone()))?;
    let text = fs::read_to_string(all.path())?;
    fs::write(all.path(), text + "\n[keys.a]\nname = 5\n")?;
    all.refresh();
    let stop = CancellationToken::new();
    tokio::spawn(needs::watch(state.clone(), stop.clone()));
    state.needs().look_again().await;
    tokio::spawn(watch::watch(state.clone(), stop.clone()));
    // This server may need somebody for other reasons as well, and one
    // message goes after the other.
    let mut told = None;
    for _ in 0..200 {
        let mut bodies = program.asked().into_iter().map(|one| one.body);
        told = bodies.find(|body| {
            let about = body["about"].as_str().unwrap_or_default();
            about.starts_with("connection:")
        });
        if told.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let told = told.expect("the mistake is told");
    assert_eq!(told["link"], format!("{ADDRESS}/#connections"));
    stop.cancel();
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_console_sets_up_a_place_and_hears_of_sign_ins(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    enter_address(&console).await;
    let program = Fake::saying(200, "{}").await;
    let target = WantedTarget {
        password: Some("a long secret".into()),
        ..wanted(By::Webhook, program.address.clone())
    };
    let server = &console.server;
    let trial = Trial {
        id: None,
        target: target.clone(),
    };
    let request = server.post(connections::TRY_TARGET).json(&trial);
    let tried = request.add_header("authorization", &console.bearer).await;
    tried.assert_status_ok();
    let asked = program.asked().remove(0);
    assert_eq!(asked.header("authorization"), "Bearer a long secret");
    assert_eq!(asked.body["link"], OVERVIEW);
    let request = server.post(connections::TARGETS).json(&target);
    let added = request.add_header("authorization", &console.bearer).await;
    added.assert_status_ok();
    assert!(!added.text().contains("a long secret"));
    let view: View = console.get(connections::CONNECTIONS).await;
    assert!(view.targets[0].has_password);
    assert_eq!(view.targets[0].wants, Wish::ALL);

    let all = console.state.connections();
    let now = Utc::now();
    watch::devices(all, &pool, now + TimeDelta::seconds(5)).await?;
    assert_eq!(waiting(all), 0, "Anna was here before");
    common::create_test_account(server, &console.state, "ben").await?;
    watch::devices(all, &pool, now + TimeDelta::seconds(60)).await?;
    watch::devices(all, &pool, now + TimeDelta::seconds(90)).await?;
    let stop = CancellationToken::new();
    let settings = Arc::clone(console.state.settings_store());
    tokio::spawn(post::deliver(all.clone(), settings, stop.clone()));
    let asked = program.wait_for(2).await;
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].body["title"], "ben signed in on a new device");
    assert_eq!(asked[1].body["event"], "device");
    assert_eq!(asked[1].body["link"], format!("{ADDRESS}/#people"));

    let gone = connections::TARGET.replace("{id}", &view.targets[0].id);
    let request = server.delete(&gone);
    let left = request.add_header("authorization", &console.bearer).await;
    let left: Value = left.json();
    assert_eq!(left["data"]["targets"], json!([]));
    stop.cancel();
    Ok(())
}
