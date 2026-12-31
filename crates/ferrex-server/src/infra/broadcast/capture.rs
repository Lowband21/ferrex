//! A durable, seekable recording consists of closed segments until the last
//! chunk has been remuxed. Live buffer expiry cannot invalidate these links.
use super::{
    Problem, Result, captions,
    disk::{Disk, Part},
    tuner::{Hub, Subscription, Timeline, Window},
};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{fs, io::AsyncWriteExt, process::Command};
use uuid::Uuid;

pub(super) struct Capture {
    tap: Subscription,
    folder: PathBuf,
    next: Option<u64>,
    draining: Option<Instant>,
    pub window: Window,
}

impl Capture {
    pub async fn begin(
        disk: &Disk,
        id: Uuid,
        tap: Subscription,
    ) -> Result<Self> {
        let folder = disk.ensure_capture(id).await?;
        let mut history = Timeline::default();
        for part in Part::recover(&folder).await? {
            history.push(part);
        }
        tap.attach();
        Ok(Self {
            tap,
            folder,
            next: None,
            draining: None,
            window: Arc::new(parking_lot::RwLock::new(history)),
        })
    }

    pub fn issue(&self) -> Option<Problem> {
        self.tap.window.read().problem
    }

    /// Give the converter a chance to flush rather than truncating every
    /// recording at the previous keyframe. A shared tuner stays open for
    /// its viewers. A stalled source must never hold the schedule hostage.
    pub fn drained(&mut self, hub: &Hub, end: i64, keep_tuned: bool) -> bool {
        if self.draining.is_none() {
            self.draining = Some(Instant::now());
            if !keep_tuned {
                hub.drain(&self.tap);
            }
        }
        let ready = self.tap.window.read();
        if ready.ended && self.next.unwrap_or(0) >= ready.next() {
            return true;
        }
        if self
            .window
            .read()
            .parts
            .back()
            .is_some_and(|p| p.at + p.millis as i64 >= end * 1000)
            || ready.parts.front().is_some_and(|p| p.at >= end * 1000)
        {
            return true;
        }
        if self
            .draining
            .is_some_and(|s| s.elapsed() >= Duration::from_secs(12))
        {
            self.window.write().interrupted = true;
            return true;
        }
        false
    }

    pub async fn collect(
        &mut self,
        start: i64,
        end: i64,
        available: u64,
        authorized: impl Future<Output = bool>,
    ) -> Result<()> {
        let after = self.next.unwrap_or(0);
        let (target, ready) = {
            let current = self.tap.window.read();
            let parts = current
                .parts
                .iter()
                .filter(|p| {
                    p.serial >= after
                        && p.at + p.millis as i64 > start * 1000
                        && p.at < end * 1000
                })
                .cloned()
                .collect::<Vec<_>>();
            (current.target_seconds, parts)
        };
        // Authorize the specific batch after it closes. A shared upstream
        // can reconnect for another viewer after this account loses access.
        // No lookups on an idle tick and no new hard links after a denial.
        if !ready.is_empty() && !authorized.await {
            return Err(Problem::Login);
        }
        let mut left = available;
        for p in ready {
            if p.usage() > left {
                return Err(Problem::Storage);
            }
            let serial = self.window.read().next();
            let gap = self.next.map_or(serial > 0, |n| n != p.serial);
            let part = p.keep(&self.folder, serial, gap).await?;
            {
                let mut window = self.window.write();
                window.target_seconds = window.target_seconds.max(target);
                window.push(part);
            }
            self.next = Some(p.serial + 1);
            left -= p.usage();
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.tap.detach();
        self.window.write().ended = true;
    }
}

#[derive(Debug, Clone)]
pub(super) struct Finished {
    pub bytes: u64,
    pub duration_ms: u64,
    first_ms: i64,
    end_ms: i64,
    interrupted: bool,
    pub omitted_subtitles: bool,
    pub inspection: Option<ferrex_model::playback::facts::MediaFacts>,
}

impl Finished {
    /// A booking made after airtime may still have the whole programme
    /// on a shared tuner. Judge the journal's actual coverage, allowing
    /// the same eight seconds for acquisition and segment boundaries.
    pub fn shortfall(&self, start: i64, end: i64) -> Option<&'static str> {
        let start = start.saturating_mul(1000);
        let end = end.saturating_mul(1000);
        let expected = end.saturating_sub(start).max(0) as u64;
        if self.first_ms > start.saturating_add(8000) {
            Some("The beginning was outside the available live buffer.")
        } else if self.end_ms < end.saturating_sub(8000) {
            Some("The recording ended before the broadcast finished.")
        } else if self.interrupted
            || self.duration_ms.saturating_add(8000) < expected
        {
            Some("Part of the broadcast was unavailable.")
        } else {
            None
        }
    }
}

/// Retrying after a crash can reuse a previously completed atomic install.
/// There is no overwrite operation, including for coincident titles.
pub(super) async fn finalize(
    disk: &Disk,
    ffmpeg: &Path,
    id: Uuid,
) -> Result<Finished> {
    let _guard = disk.remux.lock().await;
    let folder = disk.ensure_capture(id).await?;
    // A killed remux can leave an unpublished file taking up all the
    // remaining space. Only remove this job's generated temporary names.
    let mut entries =
        fs::read_dir(&folder).await.map_err(|_| Problem::Storage)?;
    while let Some(file) =
        entries.next_entry().await.map_err(|_| Problem::Storage)?
    {
        if file
            .file_name()
            .to_str()
            .and_then(|s| s.strip_prefix("finish-"))
            .and_then(|s| s.strip_suffix(".mkv"))
            .is_some_and(|s| Uuid::parse_str(s).is_ok())
            && file.file_type().await.is_ok_and(|meta| meta.is_file())
        {
            fs::remove_file(file.path())
                .await
                .map_err(|_| Problem::Storage)?;
        }
    }
    let parts = Part::recover(&folder).await?;
    let path = disk.final_path(id);
    if !matches!(fs::symlink_metadata(disk.root().join("media")).await,Ok(m) if m.is_dir())
    {
        return Err(Problem::Storage);
    }
    let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
        return Err(Problem::Signal);
    };
    let duration_ms = parts.iter().map(|p| p.millis).sum::<u64>();
    let interrupted = parts.iter().any(|p| p.gap);
    let warning = folder.join("no-captions");
    if !disk.install(id, None).await? {
        // A prior attempt may have crashed between the subtitle fallback
        // and the atomic install. The next mux determines its own warning.
        if let Err(e) = fs::remove_file(&warning).await
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(Problem::Storage);
        }
        let needed = parts.iter().map(Part::usage).sum::<u64>();
        if disk.writable() < needed {
            return Err(Problem::Storage);
        }
        let temp = folder.join(format!("finish-{}.mkv", Uuid::new_v4()));
        let result = tokio::select! {
            result=tokio::time::timeout(Duration::from_secs(3600),async {
                let result=remux(&parts,ffmpeg,&temp,true).await;
                if result!=Err(Problem::Converter){return result}
                // Some receivers mix video with teletext streams that the
                // Matroska muxer cannot represent. Rescue the picture and
                // sound and make the loss visible to the recording owner.
                let _=fs::remove_file(&temp).await;
                remux(&parts,ffmpeg,&temp,false).await?;
                fs::File::create_new(&warning).await.map_err(|_|Problem::Storage)?;
                Ok(())
            })=>
                result.unwrap_or(Err(Problem::Converter)),
            _=async {
                while disk.writable()>0 {tokio::time::sleep(Duration::from_millis(250)).await}
            }=>Err(Problem::Storage)
        };
        let install = match result {
            Ok(()) if disk.writable() > 0 => {
                disk.install(id, Some(&temp)).await.map(|_| ())
            }
            Ok(()) => Err(Problem::Storage),
            error => error,
        };
        let _ = fs::remove_file(&temp).await;
        install?;
    }
    let meta = fs::symlink_metadata(&path)
        .await
        .map_err(|_| Problem::Storage)?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(Problem::Signal);
    }
    Ok(Finished {
        inspection: None,
        bytes: meta.len(),
        first_ms: first.at,
        end_ms: last.at.saturating_add(last.millis as i64),
        duration_ms,
        interrupted,
        omitted_subtitles: fs::try_exists(&warning).await.unwrap_or(false),
    })
}

async fn remux(
    parts: &[Part],
    ffmpeg: &Path,
    output: &Path,
    subtitles: bool,
) -> Result<()> {
    let tracks = if subtitles {
        captions::recorded(parts)
    } else {
        Vec::new()
    };
    let mut child = Command::new(ffmpeg);
    child
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .args([
            "-hide_banner",
            "-loglevel",
            if tracks.len() == 2 { "quiet" } else { "error" },
            "-nostdin",
            "-n",
            "-fflags",
            "+genpts+discardcorrupt",
            "-dts_delta_threshold",
            "1",
            "-protocol_whitelist",
            "pipe",
            "-f",
            "mpegts",
            "-i",
            "pipe:0",
        ]);
    let mut inputs = Vec::new();
    for n in 1..=tracks.len() {
        inputs.push(super::tuner::auxiliary(&mut child, n)?);
        child.args([
            "-protocol_whitelist",
            "pipe",
            "-f",
            "webvtt",
            "-i",
            &format!("pipe:{n}"),
        ]);
    }
    child.args([
        "-map",
        "0:v:0",
        "-map",
        "0:a?",
        "-map_metadata:g",
        "-1",
        "-map_chapters",
        "-1",
        "-c",
        "copy",
    ]);
    for (i, lang) in tracks.iter().enumerate() {
        child.args([
            "-map",
            &format!("{}:s:0", i + 1),
            &format!("-c:s:{i}"),
            "subrip",
            &format!("-metadata:s:s:{i}"),
            &format!("language={lang}"),
        ]);
    }
    if subtitles {
        child.args(["-map", "0:s?"]);
    }
    child
        .args(["-avoid_negative_ts", "make_zero", "-f", "matroska"])
        .arg(output);
    let mut process = child.spawn().map_err(|_| Problem::Converter)?;
    drop(child);
    let mut writer = process.stdin.take().ok_or(Problem::Converter)?;
    let text = futures_util::future::try_join_all(
        tracks
            .iter()
            .zip(inputs)
            .map(|(lang, input)| captions::write_track(parts, lang, input)),
    );
    let video = async move {
        for part in parts {
            let mut file = fs::File::open(&part.path)
                .await
                .map_err(|_| Problem::Storage)?;
            tokio::io::copy(&mut file, &mut writer)
                .await
                .map_err(|_| Problem::Converter)?;
        }
        writer.shutdown().await.map_err(|_| Problem::Converter)?;
        drop(writer);
        Ok::<_, Problem>(())
    };
    tokio::try_join!(text, video)?;
    if !process.wait().await.is_ok_and(|s| s.success()) {
        return Err(Problem::Converter);
    }
    fs::File::open(output)
        .await
        .map_err(|_| Problem::Storage)?
        .sync_all()
        .await
        .map_err(|_| Problem::Storage)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::broadcast::{
        Settings,
        tests::{account, serve},
        tuner::{Engine, Hub},
    };
    use axum::{Router, routing::get};
    use tokio_util::sync::CancellationToken;

    #[test]
    fn buffered_recording_uses_the_captured_window_instead_of_booking_time() {
        let mut capture = Finished {
            bytes: 1024,
            duration_ms: 62_000,
            first_ms: 99_000,
            end_ms: 161_000,
            interrupted: false,
            omitted_subtitles: false,
            inspection: None,
        };
        assert_eq!(capture.shortfall(100, 160), None);
        assert!(capture.shortfall(85, 145).unwrap().contains("beginning"));
        assert!(capture.shortfall(120, 180).unwrap().contains("ended"));
        capture.interrupted = true;
        assert!(capture.shortfall(100, 160).is_some());
        capture.interrupted = false;
        capture.duration_ms = 40_000;
        assert!(capture.shortfall(100, 160).is_some());
    }

    /// A synthetic eight-pixel square with alternating display and clear
    /// commands. Encode a DVB subtitle stream from the bitmap fixture so
    /// both the live transport and the final container exercise real cues.
    fn graphics() -> Vec<u8> {
        let mut sup = Vec::new();
        let mut segment = |pts: u32, kind: u8, payload: &[u8]| {
            sup.extend_from_slice(b"PG");
            sup.extend_from_slice(&pts.to_be_bytes());
            sup.extend_from_slice(&[0, 0, 0, 0, kind]);
            sup.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            sup.extend_from_slice(payload);
        };
        for n in 0..4 {
            let pts = 45000 + n * 270000;
            segment(
                pts,
                0x16,
                &[
                    1, 64, 0, 180, 0x10, 0, 0, 0x80, 0, 0, 1, 0, 1, 0, 0, 0,
                    80, 0, 120,
                ],
            );
            segment(pts, 0x17, &[1, 0, 0, 80, 0, 120, 0, 8, 0, 8]);
            segment(
                pts,
                0x14,
                &[0, 0, 0, 16, 128, 128, 0, 1, 235, 128, 128, 255],
            );
            let mut object = vec![0, 1, 0, 0xc0, 0, 0, 84, 0, 8, 0, 8];
            object.extend([1, 1, 1, 1, 1, 1, 1, 1, 0, 0].repeat(8));
            segment(pts, 0x15, &object);
            segment(pts, 0x80, &[]);
            segment(
                pts + 135000,
                0x16,
                &[1, 64, 0, 180, 0x10, 0, 1, 0, 0, 0, 0],
            );
            segment(pts + 135000, 0x80, &[]);
        }
        sup
    }

    #[tokio::test]
    #[ignore = "requires the FFmpeg and FFprobe binaries"]
    async fn one_real_transport_can_feed_a_screen_and_a_recoverable_recording()
    {
        let (dir, disk) = super::super::disk::tests::temporary();
        let captions = dir.path().join("pattern.sup");
        fs::write(&captions, graphics()).await.unwrap();
        let generated = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=20",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=sample_rate=48000",
                "-fix_sub_duration",
                "-f",
                "sup",
                "-i",
            ])
            .arg(captions)
            .args([
                "-t",
                "13",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "1:a",
                "-map",
                "2:s",
                "-c:s",
                "dvbsub",
                "-metadata:s:s:0",
                "language=eng",
                "-metadata:s:a:0",
                "language=fra",
                "-metadata:s:a:1",
                "language=deu",
                "-metadata",
                "service_name=private-service",
                "-c:v",
                "mpeg2video",
                "-threads",
                "1",
                "-g",
                "10",
                "-c:a",
                "mp2",
                "-f",
                "mpegts",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(
            generated.status.success(),
            "{}",
            String::from_utf8_lossy(&generated.stderr)
        );
        let ts = generated.stdout;
        let address = serve(
            Router::new()
                .route(
                    "/live",
                    get(move || {
                        let data = ts.clone();
                        async move {
                            // A linear source does not end just because the
                            // timer ends. Keep the input pipe open until drain.
                            let (mut write, read) = tokio::io::duplex(65536);
                            tokio::spawn(async move {
                                if write.write_all(&data).await.is_ok() {
                                    tokio::time::sleep(Duration::from_secs(30))
                                        .await;
                                }
                            });
                            axum::body::Body::from_stream(
                                tokio_util::io::ReaderStream::new(read),
                            )
                        }
                    }),
                )
                .route(
                    "/stations",
                    get(|| async { "#EXTM3U\n#EXTINF:-1,Local test\n/live\n" }),
                ),
        )
        .await;
        let settings=Settings::parse(&format!("[storage]\ndirectory='/dvr'\n[[sources]]\nid='test'\nkind='m3u'\nname='Fixture'\nlocation='{address}/stations'\nall_users=true")).unwrap();
        let source = &settings.sources[0];
        let engine = Arc::new(Engine {
            disk,
            ffmpeg: "ffmpeg".into(),
            accounts: account(),
            stop: CancellationToken::new(),
        });
        let channels = source.refresh(&engine.accounts).await.unwrap();
        let channel = &channels.channels[0];
        let hub = Hub::default();
        let screen = hub
            .tune(&engine, source, channel, 1, Uuid::new_v4())
            .unwrap();
        let id = Uuid::new_v4();
        let recorder = hub.tune(&engine, source, channel, 1, id).unwrap();
        assert!(Arc::ptr_eq(&recorder.window, &screen.window));
        assert_eq!(hub.used(source.id), 1);
        let mut capture =
            Capture::begin(&engine.disk, id, recorder).await.unwrap();
        drop(screen);
        for _ in 0..100 {
            capture
                .collect(0, 4_000_000_000, u64::MAX, async { true })
                .await
                .unwrap();
            if capture.window.read().duration_ms >= 9_000 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        {
            let mut denied = Capture::begin(
                &engine.disk,
                Uuid::new_v4(),
                capture.tap.clone(),
            )
            .await
            .unwrap();
            assert!(matches!(
                denied
                    .collect(0, 4_000_000_000, u64::MAX, async { false })
                    .await,
                Err(Problem::Login)
            ));
            assert!(denied.window.read().parts.is_empty());
            assert!(Part::recover(&denied.folder).await.unwrap().is_empty());
        }
        // Nothing but closing the converter input now can commit its
        // short final part. A missed flush loses at least a second.
        assert!(capture.window.read().duration_ms < 12_900);
        for _ in 0..50 {
            capture
                .collect(0, 4_000_000_000, u64::MAX, async { true })
                .await
                .unwrap();
            if capture.drained(&hub, 4_000_000_000, false) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(hub.used(source.id), 0);
        let window = capture.window.clone();
        assert!(
            window.read().duration_ms >= 12_900,
            "{:?}, {:?}",
            window.read(),
            capture.issue()
        );
        let growing = window.read().manifest(Uuid::new_v4(), true).unwrap();
        assert!(growing.contains("0.ts?key=") && !growing.contains("ENDLIST"));
        drop(capture);
        assert_eq!(hub.used(source.id), 0);
        assert!(
            window
                .read()
                .manifest(Uuid::new_v4(), true)
                .unwrap()
                .contains("ENDLIST")
        );
        let done = finalize(&engine.disk, &engine.ffmpeg, id).await.unwrap();
        assert_eq!(
            done.bytes,
            finalize(&engine.disk, &engine.ffmpeg, id)
                .await
                .unwrap()
                .bytes
        );
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,codec_name:stream_tags=language:format_tags=title,service_name",
                "-of",
                "csv=p=0",
            ])
            .arg(engine.disk.final_path(id))
            .output()
            .await
            .unwrap();
        assert!(probe.status.success());
        let tracks = String::from_utf8(probe.stdout).unwrap();
        // Match the type field. The codec name itself can be mpeg2video.
        let count = |kind: &str| {
            tracks
                .lines()
                .filter(|row| row.split(',').nth(1) == Some(kind))
                .count()
        };
        assert_eq!(count("audio"), 2, "{tracks}");
        assert_eq!(count("video"), 1, "{tracks}");
        for expected in [
            "mp2,audio,fra",
            "mp2,audio,deu",
            "dvb_subtitle,subtitle,eng",
        ] {
            assert!(tracks.contains(expected), "{tracks}");
        }
        assert!(!tracks.contains("private-service"));
        let cues = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "s",
                "-show_entries",
                "packet=pts_time",
                "-of",
                "csv=p=0",
            ])
            .arg(engine.disk.final_path(id))
            .output()
            .await
            .unwrap();
        assert!(
            cues.status.success()
                && String::from_utf8_lossy(&cues.stdout).lines().count() >= 4,
            "missing subtitle packets"
        );
    }
}
