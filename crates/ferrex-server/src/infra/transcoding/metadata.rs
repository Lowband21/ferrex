//! RFC 6381 codecs from packaged fMP4, and bounded RFC 8216 bandwidth sampling.
//! Long demand-generated VOD is sampled, not falsely declared fully measured.
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct Rendition {
    pub codecs: BTreeSet<String>,
    pub peak: u64,
    pub average: u64,
    pub complete: bool,
}

pub fn sample_indexes(count: usize) -> Vec<usize> {
    let mut indexes = vec![0, count / 2, count.saturating_sub(1)];
    indexes.sort_unstable();
    indexes.dedup();
    indexes.retain(|i| *i < count);
    indexes
}

/// Samples include actual .m4s container bytes, but not HTTP or init overhead.
/// Each sampled segment is a representative period from the same encoder.
pub fn bandwidth(
    samples: &[(f64, u64)],
    target: f64,
    complete: bool,
) -> Result<(u64, u64)> {
    ensure!(
        !samples.is_empty() && target.is_finite() && target > 0.0,
        "empty measurement"
    );
    let mut peak = 0.0_f64;
    let mut bits = 0.0;
    let mut duration = 0.0;
    for &(seconds, bytes) in samples {
        ensure!(
            seconds.is_finite() && seconds > 0.0 && bytes > 0,
            "invalid sample"
        );
        let rate = bytes as f64 * 8.0 / seconds;
        peak = peak.max(rate);
        bits += bytes as f64 * 8.0;
        duration += seconds;
    }
    if complete {
        // RFC 8216 peak rate includes contiguous sets between 0.5 and 1.5
        // target durations. A tiny last segment must not inflate a complete VOD.
        let mut measured_peak = 0.0_f64;
        for start in 0..samples.len() {
            let mut seconds = 0.0;
            let mut bits = 0.0;
            for &(duration, bytes) in &samples[start..] {
                seconds += duration;
                bits += bytes as f64 * 8.0;
                if seconds > 1.5 * target {
                    break;
                }
                if seconds >= 0.5 * target {
                    measured_peak = measured_peak.max(bits / seconds);
                }
            }
        }
        if measured_peak > 0.0 {
            peak = measured_peak;
        }
    }
    // For incomplete VOD, the maximum sample rate is the representative-period
    // estimate allowed by RFC 8216 4.3.4.2, explicitly labelled in the master.
    ensure!(
        peak.is_finite() && peak < u64::MAX as f64,
        "bitrate overflow"
    );
    Ok((peak.ceil() as u64, (bits / duration).ceil() as u64))
}

fn boxes(mut bytes: &[u8]) -> Result<Vec<([u8; 4], &[u8])>> {
    let mut result = Vec::new();
    while !bytes.is_empty() {
        ensure!(bytes.len() >= 8, "truncated box");
        let size = u32::from_be_bytes(bytes[..4].try_into()?) as usize;
        let kind = bytes[4..8].try_into()?;
        let (size, header) = if size == 1 {
            ensure!(bytes.len() >= 16, "truncated large box");
            (
                usize::try_from(u64::from_be_bytes(bytes[8..16].try_into()?))?,
                16,
            )
        } else if size == 0 {
            (bytes.len(), 8)
        } else {
            (size, 8)
        };
        ensure!(size >= header && size <= bytes.len(), "invalid box size");
        result.push((kind, &bytes[header..size]));
        ensure!(result.len() <= 4096, "too many boxes");
        bytes = &bytes[size..];
    }
    Ok(result)
}

pub fn codecs(init: &[u8]) -> Result<BTreeSet<String>> {
    ensure!(init.len() <= 4 * 1024 * 1024, "oversized init");
    let mut result = BTreeSet::new();
    visit(init, 0, &mut result)?;
    ensure!(!result.is_empty(), "no packaged sample descriptions");
    Ok(result)
}
fn visit(bytes: &[u8], depth: u8, result: &mut BTreeSet<String>) -> Result<()> {
    ensure!(depth <= 8, "box nesting limit");
    for (kind, payload) in boxes(bytes)? {
        match &kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                visit(payload, depth + 1, result)?
            }
            b"stsd" => {
                ensure!(payload.len() >= 8 && payload[0] == 0, "invalid stsd");
                let count = u32::from_be_bytes(payload[4..8].try_into()?);
                let entries = boxes(&payload[8..])?;
                ensure!(
                    count as usize == entries.len() && count <= 16,
                    "invalid sample count"
                );
                for (kind, sample) in entries {
                    result.insert(sample_codec(kind, sample)?);
                }
            }
            _ => {}
        }
    }
    Ok(())
}
fn configuration<'a>(
    sample: &'a [u8],
    offset: usize,
    kind: &[u8; 4],
) -> Result<&'a [u8]> {
    ensure!(sample.len() >= offset, "truncated sample entry");
    boxes(&sample[offset..])?
        .into_iter()
        .find(|(name, _)| name == kind)
        .map(|(_, payload)| payload)
        .context("missing codec configuration")
}
fn sample_codec(kind: [u8; 4], sample: &[u8]) -> Result<String> {
    match &kind {
        b"avc1" | b"avc3" => {
            let config = configuration(sample, 78, b"avcC")?;
            ensure!(config.len() >= 4 && config[0] == 1, "invalid avcC");
            Ok(format!(
                "{}.{:02X}{:02X}{:02X}",
                std::str::from_utf8(&kind)?,
                config[1],
                config[2],
                config[3]
            ))
        }
        b"hvc1" | b"hev1" => {
            let config = configuration(sample, 78, b"hvcC")?;
            ensure!(config.len() >= 13 && config[0] == 1, "invalid hvcC");
            let space = ["", "A", "B", "C"][usize::from(config[1] >> 6)];
            let compatibility =
                u32::from_be_bytes(config[2..6].try_into()?).reverse_bits();
            let tier = if config[1] & 32 == 0 { "L" } else { "H" };
            let mut value = format!(
                "{}.{space}{}.{compatibility:X}.{tier}{}",
                std::str::from_utf8(&kind)?,
                config[1] & 31,
                config[12]
            );
            let constraints = &config[6..12];
            if let Some(last) = constraints.iter().rposition(|b| *b != 0) {
                for byte in &constraints[..=last] {
                    value.push_str(&format!(".{byte:02X}"));
                }
            }
            Ok(value)
        }
        b"ac-3" => {
            configuration(sample, 28, b"dac3")?;
            Ok("ac-3".into())
        }
        b"ec-3" => {
            configuration(sample, 28, b"dec3")?;
            Ok("ec-3".into())
        }
        b"mp4a" => {
            let config = configuration(sample, 28, b"esds")?;
            ensure!(config.len() >= 4, "invalid esds");
            let mut data = &config[4..];
            let (tag, es) = descriptor(&mut data)?;
            ensure!(tag == 3 && es.len() >= 3, "invalid ES descriptor");
            let flags = es[2];
            let mut offset = 3;
            if flags & 128 != 0 {
                offset += 2;
            }
            if flags & 64 != 0 {
                offset +=
                    1 + usize::from(*es.get(offset).context("invalid ES URL")?);
            }
            if flags & 32 != 0 {
                offset += 2;
            }
            let mut data = es.get(offset..).context("truncated ES")?;
            let (tag, decoder) = descriptor(&mut data)?;
            ensure!(
                tag == 4 && decoder.len() >= 13 && decoder[0] == 0x40,
                "unsupported audio decoder"
            );
            let mut data = &decoder[13..];
            let (tag, audio) = descriptor(&mut data)?;
            ensure!(
                tag == 5 && audio.len() >= 2,
                "missing AudioSpecificConfig"
            );
            let mut object = u16::from(audio[0] >> 3);
            if object == 31 {
                object = 32
                    + (u16::from(audio[0] & 7) << 3)
                    + u16::from(audio[1] >> 5);
            }
            ensure!(object > 0, "invalid audio object type");
            Ok(format!("mp4a.40.{object}"))
        }
        _ => bail!("unsupported packaged codec"),
    }
}
fn descriptor<'a>(data: &mut &'a [u8]) -> Result<(u8, &'a [u8])> {
    let tag = *data.first().context("missing descriptor")?;
    *data = &data[1..];
    let mut size = 0usize;
    for _ in 0..4 {
        let byte = *data.first().context("truncated descriptor size")?;
        *data = &data[1..];
        size = (size << 7) | usize::from(byte & 127);
        if byte & 128 == 0 {
            ensure!(size <= data.len(), "truncated descriptor payload");
            let payload = &data[..size];
            *data = &data[size..];
            return Ok((tag, payload));
        }
    }
    bail!("invalid descriptor size")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn atom(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut data = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        data.extend(name);
        data.extend(payload);
        data
    }
    #[test]
    fn codec_strings_come_from_actual_sample_configuration() {
        let mut avc = vec![0; 78];
        avc.extend(atom(b"avcC", &[1, 100, 0, 40]));
        assert_eq!(sample_codec(*b"avc1", &avc).unwrap(), "avc1.640028");
        let mut hevc = vec![0; 78];
        hevc.extend(atom(
            b"hvcC",
            &[1, 1, 0x60, 0, 0, 0, 0xb0, 0, 0, 0, 0, 0, 93],
        ));
        assert_eq!(sample_codec(*b"hvc1", &hevc).unwrap(), "hvc1.1.6.L93.B0");
        let mut payload = vec![0, 0, 0, 0, 0, 0, 0, 1];
        payload.extend(atom(b"avc1", &avc));
        assert_eq!(
            codecs(&atom(
                b"moov",
                &atom(
                    b"trak",
                    &atom(
                        b"mdia",
                        &atom(
                            b"minf",
                            &atom(b"stbl", &atom(b"stsd", &payload))
                        )
                    )
                )
            ))
            .unwrap(),
            BTreeSet::from(["avc1.640028".into()])
        );
        assert!(codecs(&[0, 0, 0, 100, b'm', b'o', b'o', b'v']).is_err());
    }
    #[test]
    fn samples_are_bounded_and_include_start_middle_and_tail() {
        assert_eq!(sample_indexes(2), vec![0, 1]);
        assert_eq!(sample_indexes(100), vec![0, 50, 99]);
        assert_eq!(
            bandwidth(&[(6.0, 600_000), (6.0, 1_200_000)], 6.0, true).unwrap(),
            (1_600_000, 1_200_000)
        );
    }
    #[tokio::test]
    #[ignore = "requires FFmpeg/libx264; run through the media queue check"]
    async fn real_remux_and_audio_conversion_master_matches_packaged_codecs() {
        use super::super::{
            WorkerConfig, probe, renditions,
            session::{NewSession, Sessions},
        };
        use ferrex_model::playback_plan::{Capabilities, VideoSupport};
        use tokio::process::Command;
        use tokio_util::sync::CancellationToken;
        use uuid::Uuid;
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.mkv");
        let output = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=640x360:rate=24:duration=18",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=18",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-map",
                "1:a:0",
                "-map",
                "1:a:0",
                "-c:v",
                "libx264",
                "-threads",
                "2",
                "-pix_fmt",
                "yuv420p",
                "-profile:v",
                "high",
                "-level:v",
                "3.0",
                "-g",
                "48",
                "-c:a:0",
                "flac",
                "-c:a:1",
                "ac3",
                "-c:a:2",
                "eac3",
                "-metadata:s:a:0",
                "language=eng",
                "-metadata:s:a:0",
                "title=English converted FLAC",
                "-metadata:s:a:1",
                "language=spa",
                "-metadata:s:a:1",
                "title=Spanish copied AC3",
                "-metadata:s:a:2",
                "language=deu",
                "-metadata:s:a:2",
                "title=German copied EAC3",
            ])
            .arg(&source)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let config = WorkerConfig {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
            device: "/absent".into(),
            cache: directory.path().join("cache"),
        };
        let description =
            probe::inspect(&config.ffprobe, &source, &Default::default())
                .await
                .unwrap();
        let capabilities = Capabilities {
            version: 1,
            containers: vec!["mp4".into()],
            video: vec![VideoSupport {
                codec: "h264".into(),
                profiles: vec!["High".into()],
                max_width: 1920,
                max_height: 1080,
                max_bit_depth: 8,
                hdr: false,
            }],
            audio: vec!["aac".into(), "ac3".into(), "eac3".into()],
            max_audio_channels: 8,
            subtitles: vec![],
            hls_fmp4: true,
        };
        let plan =
            renditions::negotiate(&description, &capabilities, &[]).unwrap();
        let source_digest = {
            use sha2::{Digest, Sha256};
            format!(
                "{:x}",
                Sha256::digest(tokio::fs::read(&source).await.unwrap())
            )
        };
        let sessions = Sessions::default();
        let cancellation = CancellationToken::new();
        let session = sessions
            .create(
                &config,
                NewSession {
                    capabilities,
                    source,
                    media: Uuid::new_v4(),
                    owner: Uuid::new_v4(),
                    plan,
                    description,
                },
                cancellation.clone(),
            )
            .await
            .unwrap();
        let started = std::time::Instant::now();
        let master = session
            .measured_playlist("index.m3u8", str::to_owned)
            .await
            .unwrap();
        assert!(master.contains("avc1.64001E"), "{master}");
        assert!(master.contains("mp4a.40.2"), "{master}");
        assert!(
            master.contains("ac-3") && master.contains("ec-3"),
            "{master}"
        );
        assert_eq!(session.audio.len(), 3);
        assert!(master.contains("VALUE=\"complete\""), "{master}");
        assert!(!master.contains("128000000"), "{master}");
        let mut outputs = vec![(String::new(), &session.segments)];
        outputs.extend(session.audio.iter().map(|audio| {
            (format!("audio-{:06}-", audio.index), &audio.segments)
        }));
        for (prefix, segments) in outputs {
            let mut bytes = session
                .asset(&format!("{prefix}init-000000.mp4"))
                .await
                .unwrap();
            for index in 0..segments.len() {
                bytes.extend(
                    session
                        .asset(&format!("{prefix}segment-{index:06}.m4s"))
                        .await
                        .unwrap(),
                );
            }
            let file = directory.path().join(format!("{prefix}decoded.mp4"));
            tokio::fs::write(&file, bytes).await.unwrap();
            let decoded = Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-i"])
                .arg(&file)
                .args(["-f", "null", "-"])
                .output()
                .await
                .unwrap();
            assert!(
                decoded.status.success(),
                "{}",
                String::from_utf8_lossy(&decoded.stderr)
            );
        }
        println!(
            "measured master and decoded all packaged segments in {:?}:\n{}",
            started.elapsed(),
            master
        );
        if let Some(path) = std::env::var_os("FERREX_MEDIA_FIXTURES_OUT") {
            export_native_fixture(
                &session,
                &source_digest,
                std::path::Path::new(&path),
            )
            .await
            .unwrap();
        }
        cancellation.cancel();
    }

    /// Reusable native acceptance input from the real Session path, never a
    /// separately authored approximation of its playlists or media segments.
    /// The caller packages this synthetic output with its queue source receipt.
    async fn export_native_fixture(
        session: &super::super::session::Session,
        source_digest: &str,
        root: &std::path::Path,
    ) -> Result<()> {
        use sha2::{Digest, Sha256};
        use std::collections::BTreeMap;
        ensure!(root.is_absolute(), "fixture output must be absolute");
        // Refuse replacing any existing artifact directory.
        tokio::fs::create_dir(root).await?;
        let prefix = "server-hls-";
        let mut files = BTreeMap::new();
        let mut playlists =
            vec!["index.m3u8".to_owned(), "video.m3u8".to_owned()];
        playlists.extend(
            session
                .audio
                .iter()
                .map(|audio| format!("audio-{:06}-index.m3u8", audio.index)),
        );
        for name in playlists {
            let text = session
                .measured_playlist(&name, |asset| format!("{prefix}{asset}"))
                .await?;
            files.insert(format!("{prefix}{name}"), text.into_bytes());
        }
        let mut outputs = vec![(String::new(), &session.segments)];
        outputs.extend(session.audio.iter().map(|audio| {
            (format!("audio-{:06}-", audio.index), &audio.segments)
        }));
        for (rendition, segments) in outputs {
            let init = format!("{rendition}init-000000.mp4");
            files
                .insert(format!("{prefix}{init}"), session.asset(&init).await?);
            for index in 0..segments.len() {
                let name = format!("{rendition}segment-{index:06}.m4s");
                files.insert(
                    format!("{prefix}{name}"),
                    session.asset(&name).await?,
                );
            }
        }
        let cases: Vec<_> = files.iter().map(|(name, bytes)| serde_json::json!({
            "file": name, "sha256": format!("{:x}", Sha256::digest(bytes)), "bytes": bytes.len(),
            "kind": "server_packaged_hls"
        })).collect();
        let version = tokio::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .await?;
        ensure!(version.status.success(), "FFmpeg version query failed");
        let manifest = serde_json::json!({
            "generator": "ferrex-server-session-native-fixture",
            "recipe": "infra::transcoding::metadata::tests::real_remux_and_audio_conversion_master_matches_packaged_codecs",
            "entry": "server-hls-index.m3u8", "cases": cases,
            "source_description": session.description, "plan": session.plan,
            "source_sha256": source_digest,
            "ffmpeg": String::from_utf8_lossy(&version.stdout),
            "physical_acceptance": "not_run"
        });
        for (name, bytes) in files {
            tokio::fs::write(root.join(name), bytes).await?;
        }
        tokio::fs::write(
            root.join("server-hls.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )
        .await?;
        Ok(())
    }
}
