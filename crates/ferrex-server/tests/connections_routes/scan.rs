//! The provider, scanner, credit index and discovery routes must agree about
//! which episode a guest was in and which titles belong to a followed credit.

use super::{scanned::Scanned, tmdb::Tmdb};
use anyhow::{Context, Result};
use ferrex_console::libraries::Kind;
use ferrex_core::{
    api::{
        routes::v1::discovery::{CONNECTIONS, INTERESTS},
        types::connections::{ConnectionResponse, InterestUpdate},
    },
    database::repositories::media::PostgresMediaRepository,
    domain::scan::orchestration::missing::MissingMediaSettler,
    types::LibraryId,
};
use ferrex_model::{EpisodeID, MediaID};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{fs, sync::Arc, time::Duration};
use uuid::Uuid;

fn actor(id: i64, name: &str, work: i64) -> Value {
    json!({
        "id": id, "name": name, "original_name": name, "adult": false,
        "gender": 0, "known_for_department": "Acting", "popularity": 1.0,
        "profile_path": null, "credit_id": format!("{work}-{id}"),
        "cast_id": id, "order": 0, "character": "Visitor",
    })
}

/// One guest per episode. Only the regular connects them. The first guest
/// also appears in two films, one of which will arrive later.
fn credits(tmdb: &Tmdb) {
    let mut replies = tmdb.extra.lock().unwrap();
    for film in [91961, 91962] {
        replies.insert(
            format!("/movie/{film}/credits"),
            json!({"id":film,"cast":[actor(21,"Devi Shore",film)],"crew":[]}),
        );
    }
    let mut cast = Vec::new();
    for (number, id, name) in [(1, 21, "Devi Shore"), (2, 24, "Mark Heath")] {
        let episode = 919740100 + number;
        replies.insert(
            format!("/tv/91974/season/1/episode/{number}/credits"),
            json!({
                "id": episode, "cast": [actor(29,"Robin Parks",episode)],
                "guest_stars": [actor(id,name,episode)], "crew": [],
            }),
        );
        let mut guest = actor(id, name, episode);
        guest["roles"] = json!([{
            "character":"Visitor","episode_count":1,
            "credit_id":guest["credit_id"],
        }]);
        guest["total_episode_count"] = json!(1);
        cast.push(guest);
    }
    replies.insert(
        "/tv/91974/aggregate_credits".into(),
        json!({"id":91974,"cast":cast,"crew":[]}),
    );
}

async fn titles(shelf: &Scanned, query: &Value) -> Result<Vec<String>> {
    let response: ConnectionResponse =
        shelf.post(CONNECTIONS, query.clone()).await?;
    let mut titles = response
        .groups
        .into_iter()
        .flat_map(|group| group.items)
        .filter(|card| card.open.is_some())
        .map(|card| card.title)
        .collect::<Vec<_>>();
    titles.sort();
    Ok(titles)
}

async fn following(shelf: &Scanned, source: &Value) -> Result<Vec<String>> {
    let page = json!({"source":source,"view":"following"});
    let saved: ConnectionResponse = shelf.post(CONNECTIONS, page).await?;
    let [group] = saved.groups.as_slice() else {
        anyhow::bail!("expected one followed credit");
    };
    let query = serde_json::to_value(&group.actions[0].request)?;
    titles(shelf, &query).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn followed_cast_and_episode_paths_use_current_scanned_credits(
    pool: PgPool,
) -> Result<()> {
    let mut shelf = Scanned::open(&pool, &[]).await?;
    credits(&shelf.tmdb);
    shelf
        .add(Kind::Films, &["Night Train Home (1961)/film.mkv"])
        .await?;
    let episodes = [
        "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
        "Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
    ];
    shelf.add(Kind::Series, &episodes).await?;
    shelf.rest().await?;
    let calls = || shelf.tmdb.asked.lock().unwrap().len();
    let after_scan = calls();
    let together = json!({"source":{"person":21},"other":{"person":24}});
    assert_eq!(titles(&shelf, &together).await?, ["Harbour Lights"]);
    let mut trace = together;
    trace["view"] = json!("trace");
    let path: ConnectionResponse =
        shelf.post(CONNECTIONS, trace.clone()).await?;
    assert_eq!(path.coverage.episodes_with_guests, 2);
    let chain = &path.groups[0].items;
    assert_eq!(chain.len(), 5);
    assert_eq!(chain[2].title, "Robin Parks");
    let episodes: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, series_id, season_id FROM episode_references ORDER BY episode_number",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(episodes.len(), 2);
    for (index, (id, series, season)) in [1, 3].into_iter().zip(episodes) {
        let link = chain[index].open.as_ref().context("episode link")?;
        assert_eq!(link.media_id, MediaID::Episode(EpisodeID(id)));
        assert_eq!(link.library_id, shelf.libraries[1]);
        assert_eq!(link.series_id, Some(series));
        assert_eq!(link.season_id, Some(season));
    }

    let film: Uuid = sqlx::query_scalar("SELECT id FROM movie_references")
        .fetch_one(&pool)
        .await?;
    let source = json!({"work":{"Movie":film}});
    let root: ConnectionResponse =
        shelf.post(CONNECTIONS, json!({"source":source})).await?;
    let follow = root
        .groups
        .iter()
        .find(|g| g.title.contains("Devi Shore"))
        .and_then(|g| g.interest.as_ref())
        .context("the guest links the film and the series")?;
    let _: InterestUpdate =
        shelf.post(INTERESTS, serde_json::to_value(follow)?).await?;
    assert_eq!(following(&shelf, &source).await?, ["Harbour Lights"]);
    assert_eq!(
        calls(),
        after_scan,
        "reading credits contacted the provider"
    );

    let file = shelf.folder.join("Films/Quiet Water/Quiet Water.mkv");
    fs::create_dir_all(file.parent().unwrap())?;
    super::scanned::film(&file, 2)?;
    shelf.scan().await?;
    let with_arrival = ["Harbour Lights", "Quiet Water"];
    assert_eq!(following(&shelf, &source).await?, with_arrival);

    // Use the same confirmed-deletion path as a library manager. An
    // ordinary rescan alone keeps missing files during the grace period.
    let away = shelf.folder.join("parked.mkv");
    fs::rename(&file, &away)?;
    let media = Arc::new(PostgresMediaRepository::new(pool.clone()));
    let settler = MissingMediaSettler::new(media, Duration::from_secs(900));
    let library = LibraryId(shelf.libraries[0]);
    let removed = settler
        .settle_deleted(
            library,
            std::slice::from_ref(&file),
            chrono::Utc::now(),
        )
        .await?;
    assert_eq!(removed.tombstoned, 1);
    assert_eq!(following(&shelf, &source).await?, ["Harbour Lights"]);
    fs::rename(&away, &file)?;
    shelf.scan().await?;
    assert_eq!(following(&shelf, &source).await?, with_arrival);
    let again: ConnectionResponse = shelf.post(CONNECTIONS, trace).await?;
    assert_eq!(again.groups, path.groups);
    Ok(())
}
