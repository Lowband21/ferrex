//! A real scan, a checked handle, embedded subtitle rendering, and a
//! playback permission change while the server still has encoded pieces.
use super::{
    Console, Kind, LIBRARIES, LIBRARY, Libraries, Method, New, StatusCode,
    Value, data, fs, json, wanted, with_presets,
};
use anyhow::Result;
use ferrex_core::{
    api::{
        routes::v1::catalog as routes,
        types::{ApiResponse, catalog::*},
    },
    database::repositories::catalog::{
        CatalogFeatures, CatalogSource, PostgresCatalogRepository,
    },
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy, catalog::MediaTools,
        orchestration::catalog::CatalogScanner,
    },
};
use sqlx::PgPool;
use std::{path::Path, process::Command, time::Duration};

fn film(folder: &Path) -> Result<()> {
    let font = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../design/assets/fonts/Inter.ttf");
    fs::write(
        folder.join("labels.ass"),
        r#"[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Test,Inter,58,&H000000FF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:00:08.50,Test,,0,0,0,,{\pos(32,28)}North
Dialogue: 1,0:00:01.00,0:00:06.00,Test,,0,0,0,,{\pos(280,271)\1c&HFFFF00&\2c&HFF0000&\k180}Up{\k320}hill
Dialogue: 2,0:00:02.00,0:00:07.00,Test,,0,0,0,,{\an7\pos(502,20)\1c&H00FF00&\p1}m 0 0 l 32 0 32 60 0 60
"#,
    )?;
    let output = Command::new("ffmpeg")
        .current_dir(folder)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=black:size=640x360:rate=24",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-i",
            "labels.ass",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:s",
            "-t",
            "9",
            "-c:v",
            "mpeg4",
            "-threads",
            "1",
            "-c:a",
            "aac",
            "-c:s",
            "ass",
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:a:0",
            "language=jpn",
            "-attach",
        ])
        .arg(font)
        .args([
            "-metadata:s:t:0",
            "mimetype=application/x-truetype-font",
            "Beacon - 01.mkv",
        ])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "exercises FFmpeg H.264, libass and an attached typeface"]
async fn catalog_embedded_subtitles(pool: PgPool) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let anime = root.join("library");
    fs::create_dir_all(&anime)?;
    film(&anime)?;
    let script = fs::read_to_string(anime.join("labels.ass"))?;
    fs::write(
        anime.join("Beacon - 01.en.signs.forced.ass"),
        script.replace("North", "West").replace("32,28", "354,201"),
    )?;
    let plain = anime.join("Subs/Beacon - 01.ja.sdh.srt");
    fs::create_dir_all(plain.parent().unwrap())?;
    fs::write(&plain, "1\n00:00:00,000 --> 00:00:07,500\nDirection\n\n")?;
    fs::write(anime.join("Beacon - 010.en.ass"), &script)?;
    fs::write(anime.join("Beacon - 01.en.nfo.srt.bak"), "not subtitles")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        anime.join("labels.ass"),
        anime.join("Beacon - 01.cn.ass"),
    )?;
    let console: Console = with_presets(&pool, &root, None, true).await?;
    let scanner = CatalogScanner::new(
        PostgresCatalogRepository::new(pool.clone()).with_features(
            CatalogFeatures {
                anime: true,
                ..Default::default()
            },
        ),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let mut library = wanted("Animation", &[&anime]);
    library.kind = Kind::Anime;
    let (status, reply) = console
        .send(
            Method::POST,
            LIBRARIES,
            json!(New {
                library,
                scan: false
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let all: Libraries = data(reply);
    let id = all.all[0].id;
    let library = LibraryId(id);
    let report = scanner
        .full(&CatalogSource {
            id: library,
            family: LibraryFamily::MixedVideo,
            roots: vec![anime],
            watch: false,
        })
        .await?;
    assert_eq!((report.published, report.awaiting_review), (0, 1));
    super::approve_anime(&console, id, 1).await?;
    let post = |path: &str| {
        console
            .server
            .post(path)
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
    };
    let page = post(routes::PAGE)
        .json(&PageRequest {
            library,
            filter: Some(CatalogFilter {
                view: "episodes".into(),
                query: String::new(),
            }),
            limit: 10,
            cursor: None,
        })
        .await
        .json::<ApiResponse<CatalogReply<Page>>>()
        .data
        .unwrap()
        .value;
    let target = page.entries[0].target;
    let open = OpenRequest {
        target,
        edition: None,
        rendition: None,
        presentation: Presentation::Video,
        outputs: Outputs {
            audio: true,
            video: true,
            ..Outputs::default()
        },
    };
    let plan = post(routes::OPEN)
        .json(&open)
        .await
        .json::<ApiResponse<CatalogReply<OpenPlan>>>()
        .data
        .unwrap()
        .value;
    let m = plan.manifest;
    let part = &m.parts[0];
    let resource = ResourceRequest {
        lease_id: plan.lease.unwrap().id,
        target,
        edition: m.edition,
        rendition: m.rendition,
        part: part.id,
        manifest_revision: m.revision,
        asset_revision: part.asset_revision,
    };
    let root_path = resource.path();
    let get = |suffix: &str| {
        console
            .server
            .get(&format!("{root_path}/hls/{suffix}"))
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
    };
    let read = |suffix: &str| {
        get(suffix).add_header(LEASE_HEADER, resource.lease_id.to_string())
    };
    get("options").await.assert_status(StatusCode::NOT_FOUND);
    let text = |piece: &str| {
        console
            .server
            .get(&format!("{root_path}/subtitles{piece}"))
            .add_header("authorization", &console.bearer)
            .add_header(VERSION_HEADER, VERSION)
    };
    text("").await.assert_status(StatusCode::NOT_FOUND);
    let files = |piece: &str| {
        text(piece).add_header(LEASE_HEADER, resource.lease_id.to_string())
    };
    let list = files("").await;
    list.assert_status_ok();
    assert!(!list.text().contains("Beacon") && !list.text().contains("Subs/"));
    let list = list.json::<Vec<Value>>();
    assert_eq!(
        list.len(),
        2,
        "only matched and checked file subtitles qualify"
    );
    let picked = list.iter().find(|file| file["format"] == "ass").unwrap();
    assert_eq!(picked["language"], "eng");
    assert_eq!(picked["forced"], true);
    let red = format!("/{}", picked["id"].as_str().unwrap());
    assert_eq!(red.len(), 65);
    files("/labels.ass")
        .await
        .assert_status(StatusCode::NOT_FOUND);
    text(&red).await.assert_status(StatusCode::NOT_FOUND);
    assert!(files(&red).await.text().contains("354,201"));
    let other = list.iter().find(|file| file["format"] == "srt").unwrap();
    assert_eq!(other["hearing_impaired"], true);
    let route = format!("/{}", other["id"].as_str().unwrap());
    assert!(files(&route).await.text().contains("Direction"));
    let offered = read("options").await;
    offered.assert_status_ok();
    let options = offered.json::<Value>();
    assert_eq!(options["fonts"], 1);
    assert_eq!(options["subtitles"][0]["number"], 3);
    assert_eq!(options["subtitles"][0]["codec"], "ass");
    assert_eq!(options["subtitles"].as_array().unwrap().len(), 3);
    let side_number = picked["number"].as_u64().unwrap();
    assert!(
        options["subtitles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|one| one == picked)
    );
    assert!((0x4000_0000..=i32::MAX as u64).contains(&side_number));
    fs::write(&plain, "a different file now")?;
    files(&route).await.assert_status(StatusCode::NOT_FOUND);
    read("360/2/27/main.m3u8")
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    let master = read("360/2/3/main.m3u8").await;
    master.assert_status_ok();
    assert!(master.text().contains("v0.m3u8"));
    assert!(!master.text().contains(&resource.lease_id.to_string()));
    for (index, track) in [(3, "a0"), (3, "v0"), (side_number, "v0")] {
        let prefix = format!("360/2/{index}/{track}");
        let list = read(&format!("{prefix}.m3u8")).await;
        list.assert_status_ok();
        assert!(list.text().contains(&format!("{track}-0.m4s")));
        let head = read(&format!("{prefix}.mp4")).await;
        head.assert_status_ok();
        let piece = read(&format!("{prefix}-0.m4s")).await;
        piece.assert_status_ok();
        assert!(piece.as_bytes().len() > 80);
        if track == "v0" {
            let path = root.join("check.mp4");
            fs::write(
                &path,
                [&head.as_bytes()[..], &piece.as_bytes()[..]].concat(),
            )?;
            let frame = Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-i"])
                .arg(&path)
                .args([
                    "-frames:v",
                    "1",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgb24",
                    "pipe:1",
                ])
                .output()?;
            assert!(
                frame.status.success(),
                "{}",
                String::from_utf8_lossy(&frame.stderr)
            );
            assert_eq!(frame.stdout.len(), 640 * 360 * 3);
            let pixels = frame
                .stdout
                .chunks_exact(3)
                .enumerate()
                .filter(|(_, rgb)| rgb[0] > 128 && rgb[1] < 85 && rgb[2] < 85)
                .map(|(i, _)| i)
                .collect::<Vec<_>>();
            assert!(pixels.len() > 500, "red ASS glyphs missing");
            assert!(
                if index == 3 {
                    pixels.iter().all(|i| i % 640 < 280 && i / 640 < 122)
                } else {
                    pixels.iter().all(|i| i % 640 >= 330 && i / 640 >= 185)
                },
                "ASS position lost"
            );

            // Read the tail first as a seek would, then decode the sequence
            // including the transitions across fragment boundaries.
            let playlist = list.text();
            let names = playlist
                .lines()
                .filter(|name| {
                    name.starts_with("v0-") && name.ends_with(".m4s")
                })
                .collect::<Vec<_>>();
            assert!(names.len() >= 2, "{playlist}");
            let mut later = Vec::new();
            for name in names.iter().skip(1).rev() {
                let chunk = read(&format!("360/2/{index}/{name}")).await;
                chunk.assert_status_ok();
                later.push(chunk.as_bytes().to_vec());
            }
            let mut encoded = fs::read(&path)?;
            for part in later.into_iter().rev() {
                encoded.extend(part);
            }
            fs::write(&path, encoded)?;
            check_layers(&path)?;
        }
    }
    let path = LIBRARY.replace("{id}", &id.to_string());
    assert_eq!(
        console.send(Method::DELETE, &path, json!({})).await.0,
        StatusCode::OK
    );
    files(&red).await.assert_status(StatusCode::NOT_FOUND);
    files("").await.assert_status(StatusCode::NOT_FOUND);
    read("360/2/3/v0-0.m4s")
        .await
        .assert_status(StatusCode::NOT_FOUND);
    super::console::finish_server(console, pool).await
}

/// Check both successive text colors, an independently positioned sign,
/// and the clear frame after all three layers end.
fn check_layers(path: &Path) -> Result<()> {
    let sample = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args([
            "-vf", "fps=2", "-threads", "1", "-f", "rawvideo", "-pix_fmt",
            "rgb24", "pipe:1",
        ])
        .output()?;
    assert!(
        sample.status.success(),
        "{}",
        String::from_utf8_lossy(&sample.stderr)
    );
    let frames = sample
        .stdout
        .chunks_exact(640 * 360 * 3)
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), 18);
    let layers = |n: usize| {
        let mut count = [0_u32; 4];
        for (i, rgb) in frames[n].chunks_exact(3).enumerate() {
            let (x, y) = (i % 640, i / 640);
            let (r, g, b) = (rgb[0], rgb[1], rgb[2]);
            if r > 145 && g < 80 && b < 80 {
                count[0] += 1
            }
            if r < 80 && g > 145 && b < 80 {
                assert!(
                    (498..539).contains(&x) && (16..85).contains(&y),
                    "sign drift at {x},{y}"
                );
                count[1] += 1;
            }
            if y >= 266 && b > 135 && r < 80 {
                if g > 135 {
                    count[2] += 1
                }
                if g < 80 {
                    count[3] += 1
                }
            }
        }
        count
    };
    let opening = layers(0);
    let early = layers(4); // 2.25 s
    let late = layers(8); // 4.25 s
    let cleared = layers(12);
    assert_eq!(&opening[1..], &[0, 0, 0]);
    assert!(
        early[0] > 500 && early[1] > 1000 && early[2] > 150 && early[3] > 150,
        "{early:?}"
    );
    assert!(
        late[0] > 500
            && late[1] > 1000
            && late[2] > early[2] + 100
            && late[3] < 12,
        "{late:?}"
    );
    assert!(
        cleared[0] > 500 && cleared[1] > 1000 && cleared[2] + cleared[3] == 0,
        "{cleared:?}"
    );
    assert_eq!(layers(17), [0, 0, 0, 0]);
    println!(
        "ASS sign and timed fill: early {early:?}, late {late:?}, cleared {cleared:?}"
    );
    Ok(())
}
