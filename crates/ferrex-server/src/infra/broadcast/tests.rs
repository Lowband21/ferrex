use super::*;
use axum::{Router, http::StatusCode, response::Redirect, routing::get};
use std::sync::Arc;
use tokio::net::TcpListener;

#[derive(Debug)]
struct TestAccount;

#[async_trait]
impl Provider for TestAccount {
    async fn may_watch(&self, _: Uuid, _: Uuid) -> bool {
        true
    }
    async fn directory(&self, _: Uuid) -> Result<Vec<ProviderStation>> {
        Ok(vec![ProviderStation {
            stream: 42,
            name: "Science".into(),
            number: "4.1".into(),
            group: Some("Documentary".into()),
            guide_id: Some("sci".into()),
        }])
    }
    async fn guide(&self, _: Uuid) -> Result<String> {
        Ok(GUIDE.into())
    }
    async fn capacity(&self, _: Uuid) -> Result<(Option<u16>, u16)> {
        Ok((Some(3), 1))
    }
    async fn tune(&self, _: Uuid, _: u64, _: &Audience) -> Result<Reader> {
        Err(Problem::Busy)
    }
}

pub(super) fn account() -> Accounts {
    Arc::new(TestAccount)
}

const GUIDE: &str = r#"<tv>
    <channel id="sci"><display-name>Science</display-name></channel>
    <programme channel="sci" start="20261201100000 +0200" stop="20261201110000 +0200">
        <title>Solar winds</title><desc>Solar weather https://upstream.invalid/play/private-value.ts /live?TOKEN=private-value</desc><category>Series</category><new/>
    </programme>
</tv>"#;

pub(super) async fn serve(app: Router) -> String {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    base
}

#[tokio::test]
async fn dispatcharr_exports_tuner_local_files_and_shared_account() {
    let app=Router::new()
        .route("/output/m3u",get(||async{concat!(
            "#EXTM3U x-tvg-url=\"/output/epg\"\n",
            "#EXTINF:-1 tvg-id=\"wrong\" tvg-chno=\"47\" group-title=\"Facts, Arts\",Science HD\n",
            "/play?key=private-value\n",
            "#EXTINF:-1 tvg-id=\"news\",News\n/play/news\n",
            "#EXTINF:-1 tvg-id=\"skip\",Hidden\n/play/hidden\n",
            "#EXTINF:-1,Not allowed\nfile:///private\n",
            "#EXTINF:-1,Unknown origin\nhttp://unlisted.invalid/feed\n"
        )}))
        .route("/output/epg",get(||async{GUIDE}))
        .route("/hdhr/discover.json",get(||async{r#"{"TunerCount":2,"LineupURL":"/hdhr/lineup.json"}"#}))
        .route("/hdhr/lineup.json",get(||async{r#"[
            {"GuideNumber":"4.1","GuideName":"Science","URL":"/auto/v4.1"},
            {"GuideNumber":"4.2","GuideName":"Movies","URL":"/auto/v4.2","DRM":1}
        ]"#}))
        .route("/bad",get(||async{Redirect::temporary("http://unlisted.invalid/export")}))
        .route("/missing",get(||async{StatusCode::NOT_FOUND}));
    let base = serve(app).await;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().to_str().unwrap();
    std::fs::write(temp.path().join("channels.m3u8"),format!("\u{feff}#EXTM3U\r\n#EXTINF:0 tvg-id='sci',Science, Live\r\n{base}/channel.ts\r\n")).unwrap();
    std::fs::write(temp.path().join("guide.xml"), GUIDE).unwrap();
    let setup = format!(
        r#"
[storage]
directory="{dir}"
[[sources]]
id="dispatch"
kind="m3u"
name="A"
location="{base}/output/m3u"
all_users=true
streams=4
[sources.channels.wrong]
guide_id="sci"
name="Science & nature"
order=10
[sources.channels.skip]
hidden=true
[[sources]]
id="antenna"
kind="hdhomerun"
name="B"
location="{base}/hdhr"
guide="{base}/output/epg"
all_users=true
streams=5
[[sources]]
id="local"
kind="m3u"
name="C"
location="{dir}/channels.m3u8"
guide="{dir}/guide.xml"
origins=["{base}"]
all_users=true
[[sources]]
id="e70af03a-6721-4462-86c3-149358378492"
kind="xtream"
name="D"
all_users=true"#
    );
    let conf = Settings::parse(&setup).unwrap();
    let accounts = account();
    let mut ids = std::collections::HashSet::new();
    for (index, source) in conf.sources.iter().enumerate() {
        let directory = source.refresh(&accounts).await.unwrap();
        assert_eq!(directory.streams, [4, 2, 1, 3][index]);
        assert_eq!(directory.channels.len(), [2, 1, 1, 1][index]);
        let station = &directory.channels.last().unwrap().station;
        assert_eq!(station.programmes.len(), 1);
        assert_eq!(station.programmes[0].title, "Solar winds");
        assert_eq!(
            station.programmes[0].description.as_deref(),
            Some("Solar weather")
        );
        assert!(ids.insert(station.id));
        assert!(
            !serde_json::to_string(station)
                .unwrap()
                .contains("private-value")
        );
        assert!(!format!("{directory:?}").contains("private-value"));
        assert_eq!(
            source
                .refresh(&accounts)
                .await
                .unwrap()
                .channels
                .last()
                .unwrap()
                .station,
            *station
        );
        if index == 0 {
            assert_eq!(station.group.as_deref(), Some("Facts, Arts"));
            assert_eq!(station.name, "Science & nature");
            assert_eq!(directory.skipped, 2);
        }
        if index == 2 {
            assert_eq!(station.name, "Science, Live");
        }
    }
    let broken =
        Settings::parse(&setup.replace("/output/m3u", "/bad")).unwrap();
    assert_eq!(
        broken.sources[0].refresh(&accounts).await.unwrap_err(),
        Problem::Origin
    );
    let missing =
        Settings::parse(&setup.replace("/output/epg", "/missing")).unwrap();
    let directory = missing.sources[1].refresh(&accounts).await.unwrap();
    assert_eq!(directory.channels.len(), 1);
    assert_eq!(directory.guide_problem, Some(Problem::Access));
    assert!(directory.channels[0].station.programmes.is_empty());
}

#[tokio::test]
async fn a_local_hls_file_opens_one_channel_and_never_grants_access_to_local_children()
 {
    let base = serve(
        Router::new()
            .route("/one", get(|| async { "first" }))
            .route("/two", get(|| async { "second" })),
    )
    .await;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("station.m3u8");
    let head = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,";
    std::fs::write(
        &path,
        format!("{head}\n{base}/one\n#EXTINF:4,\n{base}/two\n#EXT-X-ENDLIST\n"),
    )
    .unwrap();
    let setup=Settings::parse(&format!("[storage]\ndirectory='/dvr'\n[[sources]]\nid='file'\nkind='m3u'\nname='Public'\nlocation='{}'\norigins=['{base}']\nall_users=true",path.display())).unwrap();
    let source = &setup.sources[0];
    let accounts = account();
    let data = source.refresh(&accounts).await.unwrap();
    assert_eq!(data.channels.len(), 1);
    let station = &data.channels[0];
    let mut stream =
        feed::Feed::open(source, station, &accounts, &Audience::default())
            .await
            .unwrap();
    assert_eq!(stream.next().await.unwrap().unwrap().data, b"first");
    assert_eq!(stream.next().await.unwrap().unwrap().data, b"second");
    assert!(stream.next().await.unwrap().is_none());
    for (bad, issue) in [
        ("../secret", Problem::Address),
        ("file:///private", Problem::Address),
        ("http://unknown.invalid/tv", Problem::Origin),
    ] {
        std::fs::write(&path, format!("{head}\n{bad}\n#EXT-X-ENDLIST\n"))
            .unwrap();
        let mut stream =
            feed::Feed::open(source, station, &accounts, &Audience::default())
                .await
                .unwrap();
        assert_eq!(stream.next().await.unwrap_err(), issue);
    }
}

#[tokio::test]
async fn correcting_a_shared_identifier_preserves_each_variants_schedule() {
    let base=serve(Router::new().route("/lineup",get(||async{
        "#EXTM3U\n#EXTINF:-1 tvg-id=\"shared\",News SD\n/sd\n#EXTINF:-1 tvg-id=\"shared\",News HD\n/hd"
    })).route("/reordered",get(||async{
        "#EXTM3U\n#EXTINF:-1 tvg-id=\"shared\",NEWS hd\n/hd?key=new\n#EXTINF:-1 tvg-id=\"shared\",News SD\n/sd?key=new"
    }))).await;
    let toml = format!(
        "[storage]\ndirectory='/dvr'\n[[sources]]\nid='antenna'\nkind='m3u'\nname='TV'\nlocation='{base}/lineup'\nall_users=true\n"
    );
    let settings = Settings::parse(&toml).unwrap();
    let original = settings.sources[0].refresh(&account()).await.unwrap();
    let sd = original.channels[0].station.id;
    let hd = original.channels[1].station.id;
    assert_ne!(sd, hd);
    let toml = toml.replace("/lineup", "/reordered");
    let reordered = Settings::parse(&toml).unwrap().sources[0]
        .refresh(&account())
        .await
        .unwrap();
    assert_eq!(reordered.channels[0].station.id, hd);
    assert_eq!(reordered.channels[1].station.id, sd);
    let corrected=Settings::parse(&format!("{toml}[sources.channels.'@{sd}']\nhidden=true\n[sources.channels.'@{hd}']\nname='News'\nnumber='7'")).unwrap();
    let updated = corrected.sources[0].refresh(&account()).await.unwrap();
    assert_eq!(updated.channels.len(), 1);
    let high = &updated.channels[0].station;
    assert_eq!(high.id, hd);
    assert_eq!(high.name, "News");
    assert_eq!(high.number, "7");
}
