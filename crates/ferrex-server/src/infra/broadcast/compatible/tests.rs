use super::*;
use crate::infra::broadcast::captions;
use tokio::{fs, process::Command};

async fn sample(folder: &Path, serial: u64, video: &str, audio: &str) -> Part {
    let output = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=25",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-t",
            "3",
            "-c:v",
            video,
            "-g",
            "25",
            "-threads:v",
            "2",
            "-c:a",
            audio,
            "-output_ts_offset",
        ])
        .arg((serial * 3).to_string())
        .args(["-muxdelay", "0", "-f", "mpegts", "pipe:1"])
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let path = folder.join(format!("source-{serial}.ts"));
    fs::write(&path, &output.stdout).await.unwrap();
    Part {
        path,
        serial,
        millis: 3000,
        bytes: output.stdout.len() as u64,
        at: 0,
        captions: None,
        gap: false,
        discontinuity: false,
    }
}

#[tokio::test]
async fn one_screen_converts_two_parts_and_keeps_the_recording_and_clock() {
    let dir = tempfile::tempdir().unwrap();
    let tools = Tools::new("ffmpeg", "ffprobe");
    let screen = Copy::default();
    let mut transport = Vec::new();
    for serial in [100, 101] {
        let part = sample(dir.path(), serial, "mpeg2video", "mp2").await;
        let original = fs::read(&part.path).await.unwrap();
        let (a, b) = tokio::join!(
            screen.part(&tools, &part),
            screen.part(&tools, &part)
        );
        let bytes = a.unwrap().unwrap();
        assert_eq!(bytes, b.unwrap().unwrap());
        assert_eq!(
            captions::pts(&bytes).unwrap(),
            captions::pts(&original).unwrap()
        );
        assert_eq!(original, fs::read(&part.path).await.unwrap());
        assert_eq!(
            probe(&tools, &part.path).await.unwrap().change(),
            Some(Change {
                video: true,
                audio: vec![0]
            })
        );
        let path = dir.path().join("copy.ts");
        fs::write(&path, &bytes).await.unwrap();
        let tracks = probe(&tools, &path).await.unwrap();
        assert_eq!(
            tracks
                .streams
                .iter()
                .map(|s| s.codec_name.as_str())
                .collect::<Vec<_>>(),
            ["h264", "aac"]
        );
        transport.extend_from_slice(&bytes);
    }
    let joined = dir.path().join("joined.ts");
    fs::write(&joined, transport).await.unwrap();
    let mut cmd = tools.ffprobe();
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-count_frames",
        "-show_entries",
        "stream=nb_read_frames",
        "-of",
        "json",
    ])
    .arg(joined);
    let facts = Tools::output(cmd, 16 * 1024, Duration::from_secs(5))
        .await
        .unwrap();
    let facts: serde_json::Value = serde_json::from_slice(&facts).unwrap();
    assert_eq!(facts["streams"][0]["nb_read_frames"], "150");
}

#[tokio::test]
async fn a_supported_channel_keeps_its_bytes_and_other_sound_keeps_the_picture()
{
    let dir = tempfile::tempdir().unwrap();
    let tools = Tools::new("ffmpeg", "ffprobe");
    let screen = Copy::default();
    let native = sample(dir.path(), 10, "libx264", "aac").await;
    assert!(screen.part(&tools, &native).await.unwrap().is_none());
    let old = sample(dir.path(), 11, "libx264", "mp2").await;
    assert_eq!(
        probe(&tools, &old.path).await.unwrap().change(),
        Some(Change {
            video: false,
            audio: vec![0]
        })
    );
    let bytes = screen.part(&tools, &old).await.unwrap().unwrap();
    let copy = dir.path().join("copy.ts");
    fs::write(&copy, &bytes).await.unwrap();
    async fn video(tools: &Tools, path: &Path) -> Vec<u8> {
        let mut cmd = tools.ffmpeg();
        cmd.args(["-v", "error", "-i"])
            .arg(path)
            .args(["-map", "0:v", "-c", "copy", "-f", "h264", "pipe:1"]);
        Tools::output(cmd, 1024 * 1024, Duration::from_secs(5))
            .await
            .unwrap()
    }
    assert_eq!(video(&tools, &old.path).await, video(&tools, &copy).await);
    assert!(probe(&tools, &copy).await.unwrap().change().is_none());
}

#[test]
fn incompatible_tracks_are_counted_among_audio_only() {
    let tracks: Tracks = serde_json::from_value(serde_json::json!({"streams":[
        {"codec_type":"video","codec_name":"hevc"},
        {"codec_type":"audio","codec_name":"eac3","channels":6},
        {"codec_type":"subtitle","codec_name":"dvb_subtitle"},
        {"codec_type":"audio","codec_name":"mp2"},
        {"codec_type":"audio","codec_name":"aac","channels":8},
        {"codec_type":"audio","codec_name":"ac3","channels":6}
    ]}))
    .unwrap();
    assert_eq!(
        tracks.change(),
        Some(Change {
            video: false,
            audio: vec![1, 2]
        })
    );
}
