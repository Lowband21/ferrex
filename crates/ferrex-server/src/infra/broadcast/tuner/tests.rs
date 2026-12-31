use super::*;
#[tokio::test]
async fn direct_hls_preserves_bytes_and_clock_resets_across_reload_and_recovery()
 {
    use crate::infra::broadcast::{
        Settings,
        disk::tests::temporary,
        tests::{account, serve},
    };
    use axum::{Router, routing::get};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let pages = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let (reloads, hits) = (pages.clone(), reads.clone());
    let address=serve(Router::new()
        .route("/stations",get(||async{"#EXTM3U\n#EXTINF:-1,Fixture\n/feed\n"}))
        .route("/feed",get(move ||{
            let first=reloads.fetch_add(1,Ordering::SeqCst)==0;
            async move {
                if first{
                    "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:4\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\nexpired\n#EXTINF:1,\n5.ts\n#EXT-X-DISCONTINUITY\n#EXTINF:1,\n6.ts\n#EXTINF:1,\n7.ts\n"
                }else{
                    "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:6\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n6.ts\n#EXTINF:1,\n7.ts\n#EXTINF:1,\n8.ts\n#EXT-X-ENDLIST\n"
                }
            }
        }))
        .route("/{part}",get(move |axum::extract::Path(name):axum::extract::Path<String>|{
            hits.fetch_add(1,Ordering::SeqCst);
            async move {
                let mut bytes=vec![0;376];
                for packet in bytes.chunks_exact_mut(188){
                    packet[0]=0x47;
                    packet[3]=0x10;
                    packet[4]=name.as_bytes()[0];
                }
                bytes
            }
        }))).await;
    let settings=Settings::parse(&format!("[storage]\ndirectory='/dvr'\n[[sources]]\nid='fixture'\nkind='m3u'\nname='Fixture'\nlocation='{address}/stations'\nall_users=true")).unwrap();
    let source = &settings.sources[0];
    let (_tmp, disk) = temporary();
    let engine = Engine {
        disk,
        ffmpeg: "/no/converter/installed".into(),
        accounts: account(),
        stop: CancellationToken::new(),
    };
    let channels = source.refresh(&engine.accounts).await.unwrap();
    let window = Window::default();
    let dir = engine.disk.buffer(Uuid::new_v4());
    fs::create_dir(&dir).await.unwrap();
    pass(
        &engine,
        source,
        &channels.channels[0],
        &dir,
        &window,
        &Lifetime::default(),
    )
    .await
    .unwrap();
    assert_eq!(pages.load(Ordering::SeqCst), 2);
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    // Reconnecting to the same final playlist must neither append
    // duplicate material nor request the same transport bytes twice.
    pass(
        &engine,
        source,
        &channels.channels[0],
        &dir,
        &window,
        &Lifetime::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(reads.load(Ordering::SeqCst), 4);
    let capture = engine.disk.ensure_capture(Uuid::new_v4()).await.unwrap();
    let parts = window.read().parts.clone();
    assert_eq!(parts.len(), 4);
    for (i, p) in parts.iter().enumerate() {
        assert_eq!(fs::read(&p.path).await.unwrap()[4], b'5' + i as u8);
        assert_eq!(p.at, parts[0].at + i as i64 * 1000);
        p.keep(&capture, p.serial, false).await.unwrap();
    }
    let mut timeline = Timeline::default();
    for part in Part::recover(&capture).await.unwrap() {
        timeline.push(part)
    }
    assert!(!timeline.interrupted);
    let manifest = timeline.manifest(Uuid::new_v4(), true).unwrap();
    assert_eq!(manifest.matches("#EXT-X-DISCONTINUITY\n").count(), 1);
    timeline.trim(2000, u64::MAX);
    assert!(
        timeline
            .manifest(Uuid::new_v4(), false)
            .unwrap()
            .contains("#EXT-X-DISCONTINUITY-SEQUENCE:1\n")
    );
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires FFmpeg and FFprobe"]
async fn separate_audio_renditions_survive_live_playback_and_publication() {
    use crate::infra::broadcast::{
        Settings,
        capture::finalize,
        disk::tests::temporary,
        tests::{account, serve},
    };
    use axum::{Router, routing::get};

    async fn sample(source: &str, encode: &[&str]) -> Vec<u8> {
        let out = Command::new("ffmpeg")
            .args([
                "-v", "error", "-nostdin", "-f", "lavfi", "-i", source, "-t",
                "7",
            ])
            .args(encode)
            .args(["-f", "mpegts", "pipe:1"])
            .output()
            .await
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }
    let video = sample(
        "testsrc2=size=256x144:rate=20",
        &["-c:v", "mpeg2video", "-g", "20"],
    )
    .await;
    let video_clock = captions::pts(&video).expect("video PTS");
    let first = sample("anullsrc=r=48000:cl=mono", &["-c:a", "aac"]).await;
    let second = sample("anullsrc=r=48000:cl=stereo", &["-c:a", "aac"]).await;
    let media = |name: &str| {
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:7\n#EXTINF:7,\n{name}.ts\n#EXT-X-ENDLIST"
        )
    };
    let base=serve(Router::new()
        .route("/list",get(||async{"#EXTM3U\n#EXTINF:0,Film night\n/master\n#EXTINF:0,Direct\n/direct"}))
        .route("/master",get(||async{concat!(
            "#EXTM3U\n",
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"dub\",NAME=\"Spanish\",LANGUAGE=\"es\",URI=\"es\"\n",
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"unrelated\",NAME=\"Other\",URI=\"http://unlisted.invalid/\"\n",
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"dub\",NAME=\"English\",LANGUAGE=\"en-US\",DEFAULT=YES,URI=\"en\"\n",
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"cc\",NAME=\"French\",LANGUAGE=\"fr\",URI=\"fr\"\n",
            "#EXT-X-STREAM-INF:BANDWIDTH=800000,AUDIO=\"dub\",SUBTITLES=\"cc\"\nvideo"
        )}))
        .route("/direct",get(||async {concat!(
            "#EXTM3U\n",
            "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"cc\",NAME=\"French\",LANGUAGE=\"fr\",URI=\"fr\"\n",
            "#EXT-X-STREAM-INF:BANDWIDTH=800000,SUBTITLES=\"cc\"\nvideo"
        )}))
        .route("/fr",get(||async {"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:781\n#EXT-X-TARGETDURATION:7\n#EXTINF:7,\nfr.vtt\n#EXT-X-ENDLIST"}))
        .route("/fr.vtt",get(move||async move{format!("WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:{video_clock},LOCAL:00:00:00.000\n\n00:00:00.350 --> 00:00:04.100\n<i>Bonjour</i>\n\n")}))
        .route("/video",get(move ||async move{media("video")}))
        .route("/en",get(move ||async move{media("en")}))
        .route("/es",get(move ||async move{media("es")}))
        .route("/video.ts",get(move ||async move{video}))
        .route("/en.ts",get(move ||async move{first}))
        .route("/es.ts",get(move ||async move{second}))).await;
    let settings=Settings::parse(&format!("[storage]\ndirectory='/dvr'\n[[sources]]\nid='film'\nkind='m3u'\nname='Film'\nlocation='{base}/list'\nall_users=true")).unwrap();
    let source = &settings.sources[0];
    let (_tmp, disk) = temporary();
    let engine = Engine {
        disk,
        ffmpeg: "ffmpeg".into(),
        accounts: account(),
        stop: CancellationToken::new(),
    };
    let channels = source.refresh(&engine.accounts).await.unwrap();
    let direct_dir = engine.disk.buffer(Uuid::new_v4());
    fs::create_dir(&direct_dir).await.unwrap();
    let direct = Window::default();
    pass(
        &engine,
        source,
        &channels
            .channels
            .iter()
            .find(|ch| ch.station.name == "Direct")
            .unwrap(),
        &direct_dir,
        &direct,
        &Lifetime::default(),
    )
    .await
    .unwrap();
    let direct_part = direct.read().parts[0].clone();
    let text = captions::webvtt(&direct_part, "fra").await;
    assert!(
        text.contains("00:00:00.350 --> 00:00:04.100\nBonjour"),
        "{text}"
    );
    for mode in [CaptureMode::Copy, CaptureMode::Compatible] {
        let mut source = source.clone();
        source.mode = mode;
        let window = Window::default();
        let id = Uuid::new_v4();
        let dir = engine.disk.buffer(id);
        fs::create_dir(&dir).await.unwrap();
        pass(
            &engine,
            &source,
            channels
                .channels
                .iter()
                .find(|ch| ch.station.name == "Film night")
                .unwrap(),
            &dir,
            &window,
            &Lifetime::default(),
        )
        .await
        .unwrap();
        let parts = window.read().parts.clone();
        assert!(!parts.is_empty(), "{mode:?}");
        let key = Uuid::new_v4();
        let master = window.read().master(key, Some(60));
        assert!(
            master.contains("LANGUAGE=\"fr\"")
                && master.contains("text0.m3u8?key=")
                && master.contains("&cursor=60")
                && master.contains("stream.m3u8?key=")
                && !master.contains(&base),
            "{master}"
        );
        assert!(captions::webvtt(&parts[0], "fra").await.contains("Bonjour"));
        let timeline =
            window.read().rendition(key, true, None, Some(0)).unwrap();
        assert!(timeline.contains("0.0.vtt?key="));
        let folder = engine.disk.ensure_capture(id).await.unwrap();
        for p in &parts {
            p.keep(&folder, p.serial, false).await.unwrap();
        }
        let finished =
            finalize(&engine.disk, &engine.ffmpeg, id).await.unwrap();
        assert!(finished.duration_ms >= 6000);
        assert!(!finished.omitted_subtitles);
        let cues = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(engine.disk.final_path(id))
            .args(["-map", "0:s:0", "-f", "srt", "pipe:1"])
            .output()
            .await
            .unwrap();
        assert!(
            cues.status.success()
                && String::from_utf8_lossy(&cues.stdout).contains("Bonjour"),
            "{mode:?}"
        );
        for path in [&parts[0].path, &engine.disk.final_path(id)] {
            let data = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_type,codec_name:stream_tags=language",
                    "-of",
                    "json",
                ])
                .arg(path)
                .output()
                .await
                .unwrap();
            let info: serde_json::Value =
                serde_json::from_slice(&data.stdout).unwrap();
            let streams = info["streams"].as_array().unwrap();
            let tracks = streams
                .iter()
                .filter(|s| s["codec_type"] == "audio")
                .map(|s| s["tags"]["language"].as_str().unwrap_or("???"))
                .collect::<Vec<_>>();
            assert_eq!(tracks, ["eng", "spa"], "{info}");
            let codec = if mode == CaptureMode::Copy {
                "mpeg2video"
            } else {
                "h264"
            };
            assert!(streams.iter().any(|s| s["codec_name"] == codec), "{info}");
        }
    }
}

#[tokio::test]
async fn a_due_recording_only_reclaims_live_only_tunes_and_spares_shared_viewers()
 {
    use crate::infra::broadcast::{
        Settings, capture::Capture, disk::tests::temporary, tests::account,
    };
    let settings=Settings::parse("[storage]\ndirectory='/dvr'\n[[sources]]\nid='dd408699-79fd-4719-8483-5bcd597ea3aa'\nname='Test'\nkind='xtream'\nall_users=true").unwrap();
    let source = &settings.sources[0];
    let (_root, disk) = temporary();
    let engine = Arc::new(Engine {
        disk,
        ffmpeg: "unused".into(),
        accounts: account(),
        stop: CancellationToken::new(),
    });
    let first = source
        .refresh(&engine.accounts)
        .await
        .unwrap()
        .channels
        .remove(0);
    let [a, b, c, d, e, f]: [Channel; 6] = std::array::from_fn(|_| {
        let mut row = first.clone();
        row.station.id = Uuid::new_v4();
        row
    });
    let hub = Hub::default();
    let view = |ch: &Channel| hub.tune(&engine, source, ch, 3, Uuid::new_v4());
    let single = view(&a).unwrap();
    let pair = [view(&b).unwrap(), view(&b).unwrap()];
    let shared = view(&c).unwrap();
    let wanted = HashSet::new();
    let reserve = |ch: &Channel| {
        hub.switch(
            &engine,
            source,
            ch,
            3,
            Consumer {
                id: Uuid::new_v4(),
                owner: Uuid::new_v4(),
            },
            Use::Recording(&wanted),
        )
    };
    let recording = reserve(&c).unwrap();
    assert!(Arc::ptr_eq(&shared.window, &recording.window));
    let _c = Capture::begin(&engine.disk, Uuid::new_v4(), recording)
        .await
        .unwrap();
    assert!(matches!(view(&d), Err(Problem::Busy)));
    let _d = Capture::begin(&engine.disk, Uuid::new_v4(), reserve(&d).unwrap())
        .await
        .unwrap();
    assert!(single.lifetime.release.is_cancelled());
    assert!(!pair[0].lifetime.release.is_cancelled());
    assert_eq!(hub.used(source.id), 3);
    let _e = Capture::begin(&engine.disk, Uuid::new_v4(), reserve(&e).unwrap())
        .await
        .unwrap();
    assert!(pair.iter().all(|t| t.lifetime.release.is_cancelled()));
    assert!(matches!(reserve(&f), Err(Problem::Busy)));
    assert!(!shared.lifetime.release.is_cancelled());
    assert!(shared.recording());
    assert_eq!(hub.used(source.id), 3);
    engine.stop.cancel();
}

#[tokio::test]
async fn quota_stops_at_a_closed_segment_and_restart_keeps_the_playable_prefix()
{
    let (_tmp, disk) = super::super::disk::tests::temporary();
    let buffer = disk.buffer(Uuid::new_v4());
    fs::create_dir(&buffer).await.unwrap();
    let mut window = Timeline::default();
    for serial in 0..3 {
        let path = buffer.join(format!("{serial}.ts"));
        fs::write(&path, [serial as u8; 128]).await.unwrap();
        window.push(Part {
            captions: None,
            serial,
            path,
            millis: 4000,
            bytes: 128,
            gap: false,
            discontinuity: false,
            at: serial as i64 * 4000,
        });
    }
    let tap = Arc::new(Tap {
        window: Arc::new(RwLock::new(window)),
        source: Uuid::new_v4(),
        captures: AtomicUsize::new(0),
        lifetime: Lifetime::default(),
    });
    let id = Uuid::new_v4();
    let mut capture = super::super::capture::Capture::begin(
        &disk,
        id,
        tap.clone().subscribe(Uuid::new_v4()),
    )
    .await
    .unwrap();
    let quota = disk.policy.quota();
    let storage = disk.status(quota - 255);
    assert_eq!(storage.available, 255);
    assert_eq!(
        capture
            .collect(0, 12, storage.available, async { true })
            .await,
        Err(Problem::Storage)
    );
    assert_eq!(capture.window.read().bytes, 128);
    assert_eq!(tap.window.read().bytes, 384);
    assert_eq!(disk.status(quota).available, 0);
    assert!(disk.status(quota).problem.unwrap().contains("quota"));
    drop(capture);
    fs::remove_dir_all(buffer).await.unwrap();
    let parts = Part::recover(&disk.capture(id)).await.unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(fs::read(&parts[0].path).await.unwrap(), [0; 128]);
}

/// Android's Media3 tests parse these exact outputs. No actual playback
/// grant or upstream address belongs in a portable fixture.
#[test]
fn decoder_playlists_keep_the_same_target_when_a_long_part_expires() {
    let key = Uuid::nil();
    let mut window = Timeline::default();
    window.languages.push("eng".into());
    let mut at = 1_771_099_200_000i64;
    for (serial, millis) in [3000u64, 9700, 3300, 3200, 3500, 3000, 2900]
        .into_iter()
        .enumerate()
    {
        window.push(Part {
            serial: serial as u64,
            at,
            millis,
            bytes: millis * 200,
            gap: false,
            discontinuity: serial == 3,
            captions: None,
            path: "/private/unnamed".into(),
        });
        at += millis as i64;
    }
    assert_eq!(
        window.manifest(key, true).unwrap(),
        include_str!("../../../../tests/fixtures/broadcast/growing.m3u8")
    );
    assert_eq!(window.trim(16_000, u64::MAX).len(), 2);
    assert_eq!(window.start_ms, 12700);
    assert_eq!(
        window.master(key, None),
        include_str!("../../../../tests/fixtures/broadcast/index.m3u8")
    );
    assert_eq!(
        window.manifest(key, false).unwrap(),
        include_str!("../../../../tests/fixtures/broadcast/live.m3u8")
    );
    assert_eq!(
        window.rendition(key, false, None, Some(0)).unwrap(),
        include_str!("../../../../tests/fixtures/broadcast/text0.m3u8")
    );
}

#[test]
fn rolling_playlists_advance_and_growing_playlists_start_at_zero() {
    let mut w = Timeline::default();
    for serial in 0..6 {
        w.push(Part {
            captions: None,
            serial,
            bytes: 100,
            millis: 3500,
            gap: serial == 3,
            discontinuity: false,
            at: serial as i64 * 3500,
            path: format!("/private/{serial}").into(),
        });
    }
    let key = Uuid::new_v4();
    let growing = w.manifest(key, true).unwrap();
    assert!(growing.contains("TYPE:EVENT"));
    assert!(growing.contains("OFFSET=0"));
    assert!(!growing.contains("ENDLIST"));
    assert!(!growing.contains("private"));
    assert_eq!(w.trim(10500, 1000).len(), 3);
    let rolling = w.manifest(key, false).unwrap();
    assert!(rolling.contains("#EXT-X-MEDIA-SEQUENCE:3"));
    assert!(rolling.contains("#EXT-X-DISCONTINUITY\n"));
    assert!(!rolling.contains("OFFSET=0"));
    assert!(w.part(2).is_none());
    assert_eq!(w.part(5).unwrap().serial, 5);
    assert_eq!(w.trim(10500, 150).len(), 2);
    assert_eq!((w.bytes, w.start_ms), (100, 17500));
    assert_eq!(closed("p-0000000001.ts,1.123,5.124", "p"), Some((1, 4001)));
    assert_eq!(closed("../1.ts,0.0,99.0", "p"), None);
}

#[tokio::test]
async fn a_rotated_index_and_a_failed_remux_leave_only_tracked_buffer_files() {
    let (_tmp, disk) = super::super::disk::tests::temporary();
    let buffer = disk.buffer(Uuid::new_v4());
    fs::create_dir(&buffer).await.unwrap();
    let part = |n| buffer.join(format!("feed-{n:010}.ts"));
    let other = buffer.join("other-0000000002.ts");
    let foreign = buffer.join("feed-extra.ts");
    for n in 0..7 {
        fs::write(part(n), [n as u8]).await.unwrap();
    }
    for name in [&other, &foreign] {
        fs::write(name, b"unrelated").await.unwrap();
    }
    let captured = disk
        .ensure_capture(Uuid::new_v4())
        .await
        .unwrap()
        .join("kept.ts");
    fs::hard_link(part(1), &captured).await.unwrap();
    discard_segments(&disk, &buffer, "feed", 2..4).await;
    discard_segments(&disk, &buffer, "feed", 5..).await;
    for n in 0..7 {
        assert_eq!(part(n).exists(), matches!(n, 0 | 1 | 4));
    }
    assert_eq!(fs::read(&captured).await.unwrap(), [1]);
    assert!(other.exists() && foreign.exists());
    let marker = disk.root().join(".ferrex");
    fs::rename(marker, disk.root().join(".off")).await.unwrap();
    discard_segments(&disk, &buffer, "feed", 0..).await;
    assert!(part(4).exists());
}

#[tokio::test]
async fn a_recovered_capture_serves_the_original_part_numbers_after_a_hole() {
    let (_tmp, disk) = super::super::disk::tests::temporary();
    let folder = disk.ensure_capture(Uuid::new_v4()).await.unwrap();
    for i in [1, 3, 4] {
        let name = format!("{i:010}-3000-0-{}.ts", i * 3000);
        fs::write(folder.join(name), [i as u8]).await.unwrap();
    }
    let mut recovered = Timeline::default();
    for part in Part::recover(&folder).await.unwrap() {
        recovered.push(part);
    }
    let body = recovered.manifest(Uuid::nil(), true).unwrap();
    assert_eq!(body.matches("#EXT-X-DISCONTINUITY\n").count(), 2);
    assert!(body.contains("\n3.ts?"));
    assert!(recovered.part(2).is_none());
    for n in [1, 3, 4] {
        let part = recovered.part(n).unwrap();
        assert_eq!(fs::read(&part.path).await.unwrap(), [n as u8]);
    }
    assert_eq!(recovered.next(), 5);
    fs::write(folder.join("0000000003-3000-1-9000.ts"), [7u8])
        .await
        .unwrap();
    assert!(matches!(
        Part::recover(&folder).await,
        Err(Problem::Storage)
    ));
}
