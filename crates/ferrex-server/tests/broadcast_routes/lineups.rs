//! Two providers can advertise identical XMLTV identifiers and station names.
//! Keep both visible, in the same order at every client page size.
use super::*;
use std::{collections::HashSet, fmt::Write as _, fs, path::Path};

fn install(root: &Path, home: &Path, origin: &str) -> Result<()> {
    let folder = root.join("dvr");
    fs::create_dir(&folder)?;
    fs::create_dir_all(home)?;
    let mut config = format!("[storage]\ndirectory='{}'\n", folder.display());
    let anchor = Utc::now().timestamp() - 60;
    let instant = |at| {
        chrono::DateTime::from_timestamp(at, 0)
            .unwrap()
            .format("%Y%m%d%H%M%S +0000")
            .to_string()
    };
    for source in 0..2 {
        let m3u = root.join(format!("lineup-{source}.m3u"));
        let guide = root.join(format!("listings-{source}.xml"));
        let mut list = String::from("#EXTM3U\n");
        let mut xml = String::from("<tv>");
        for i in 1..=150 {
            let id = format!("s{i}");
            writeln!(
                list,
                "#EXTINF:-1 tvg-id=\"{id}\" tvg-chno=\"{i}\",Station {i}\n{origin}/{source}/{i}"
            )?;
            write!(
                xml,
                "<channel id='{id}'><display-name>Station {i}</display-name></channel>"
            )?;
            for slot in 0..36 {
                let at = anchor + slot * 300;
                let start = instant(at);
                let end = if slot == 0 {
                    String::new()
                } else {
                    format!(" stop='{}'", instant(at + 300))
                };
                let title = if (source, i, slot) == (1, 150, 35) {
                    "Lanterns"
                } else {
                    "Bulletin"
                };
                write!(
                    xml,
                    "<programme channel='{id}' start='{start}'{end}>\
                     <title>{title}</title></programme>"
                )?;
            }
        }
        xml.push_str("</tv>");
        fs::write(&m3u, list)?;
        fs::write(&guide, xml)?;
        writeln!(
            config,
            "[[sources]]
id='roof{source}'
kind='m3u'
name='Receiver {source}'
location='{}'
guide='{}'
origins=['{origin}']
all_users=true",
            m3u.display(),
            guide.display()
        )?;
    }
    fs::write(home.join("live-tv.toml"), config)?;
    Ok(())
}

async fn page(server: &TestServer, auth: &str, query: &str) -> Guide {
    payload(
        server
            .get(&format!("/api/v1/live/guide?{query}"))
            .add_header("authorization", auth)
            .await,
    )
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn paging_and_search_keep_matching_stations_distinct(
    pool: PgPool,
) -> Result<()> {
    let (server, state, temp) = serve(
        common::build_test_app_with_hooks(pool, &NoopStartupHooks).await?,
    )?;
    let (owner, token) =
        common::create_test_account(&server, &state, "epg-viewer").await?;
    common::give_role(&state, owner, "admin").await?;
    let auth = format!("Bearer {token}");
    // All guide data is local. Browsing must never open a video connection.
    let receiver = TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", receiver.local_addr()?);
    install(temp.path(), state.settings_store().home(), &origin)?;
    let stop = CancellationToken::new();
    let runner = broadcast::start(&state, stop.clone())
        .await
        .context("recorder supervisor")?;
    let first = tokio::time::timeout(Duration::from_secs(35), async {
        loop {
            let g = guide(&server, &auth).await;
            if !g.initializing && g.total == 300 {
                break g;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .context("two local lineups and XMLTV guides")?;
    assert_eq!(first.channels.len(), 40);
    assert_eq!(first.sources.len(), 2);
    assert!(!serde_json::to_string(&first)?.contains(&origin));

    let mut order = Vec::new();
    for limit in [16, 32, 40] {
        let mut stations = Vec::new();
        for offset in (0..300).step_by(limit) {
            let query = format!("offset={offset}&limit={limit}");
            let g = page(&server, &auth, &query).await;
            assert_eq!(g.total, 300);
            assert_eq!(g.channels.len(), limit.min(300 - offset));
            for ch in g.channels {
                stations.push(ch.id);
                let p = &ch.programmes;
                assert_eq!(p.len(), 36);
                assert!(p[0].end_inferred && !p[1].end_inferred);
                assert_eq!(p[0].end, p[1].start);
            }
        }
        if order.is_empty() {
            assert_eq!(stations.iter().collect::<HashSet<_>>().len(), 300);
            order = stations;
        } else {
            assert_eq!(stations, order);
        }
    }
    let dense = page(&server, &auth, "q=Bulletin&offset=288&limit=16").await;
    assert_eq!((dense.total, dense.channels.len()), (300, 12));
    assert!(dense.channels.iter().all(|c| c.programmes.len() == 32));
    let last = page(&server, &auth, "q=Lanterns").await;
    assert_eq!(last.total, 1);
    let hit = &last.channels[0];
    assert_eq!(hit.programmes.len(), 1);
    let second = first
        .sources
        .iter()
        .find(|s| s.name == "Receiver 1")
        .unwrap();
    assert_eq!(hit.source, second.id);
    assert!(order.contains(&hit.id));

    let pin = |hidden| Command::Preference {
        channel: hit.id,
        preference: Preference {
            favourite: true,
            hidden,
            order: Some(1),
        },
    };
    change(&server, &auth, pin(false)).await;
    assert_eq!(guide(&server, &auth).await.channels[0].id, hit.id);
    assert_eq!(page(&server, &auth, "favourites=true").await.total, 1);
    change(&server, &auth, pin(true)).await;
    assert_eq!(page(&server, &auth, "q=Lanterns").await.total, 0);
    let other = page(&server, &auth, "q=Station%20150").await;
    assert_eq!(other.total, 1);
    assert_eq!(other.channels[0].name, hit.name);
    assert_ne!(other.channels[0].source, hit.source);
    let hidden = page(&server, &auth, "q=Lanterns&show_hidden=true").await;
    assert_eq!(hidden.channels[0].id, hit.id);
    stop.cancel();
    runner.await?;
    assert!(
        tokio::time::timeout(Duration::from_millis(100), receiver.accept())
            .await
            .is_err()
    );
    Ok(())
}
