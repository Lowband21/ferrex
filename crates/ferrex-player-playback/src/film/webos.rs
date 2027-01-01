//! The packet player can open only a subset of the codecs in the TV table.
//! Report the intersection. The window stays 1080p while the video plane
//! on the supported C6H panel is UHD.
use super::*;
use std::{fs, io::Read};

pub(super) fn report(ceiling: (u32, u32)) -> FilmDevice {
    let table = ferrex_player_mpv::webos::video_limits();
    // This target is the HDR C6H. A missing UHD decoder must not result
    // in a promise of Dolby Vision on a different display.
    device(ceiling, table, table[1][0] >= 3840, receiver())
}

// A receiver may change between films. Keep only the advertised speaker
// count, never names, serials, addresses or raw descriptors. With no
// readable ELD, rely on the 5.1 decoder verified on the TV. The TV handles
// the final mix. A codec in the table alone cannot prove passthrough.
fn receiver() -> Option<u16> {
    let mut channels = None;
    for card in 0..4 {
        let Ok(folder) = fs::read_dir(format!("/proc/asound/card{card}"))
        else {
            continue;
        };
        for item in folder.flatten().take(64) {
            if !item.file_name().as_encoded_bytes().starts_with(b"eld#") {
                continue;
            }
            let Ok(input) = fs::File::open(item.path()) else {
                continue;
            };
            let mut text = String::new();
            if input.take(8192).read_to_string(&mut text).is_ok() {
                channels = channels.max(speakers(&text));
            }
        }
    }
    channels
}

fn speakers(text: &str) -> Option<u16> {
    let mut valid = false;
    let mut connected = false;
    let mut channels = None;
    for row in text.lines() {
        let mut fields = row.split_ascii_whitespace();
        let (Some(key), Some(value)) = (fields.next(), fields.next()) else {
            continue;
        };
        match key {
            "monitor_present" => connected = value == "1",
            "eld_valid" => valid = value == "1",
            key if key.starts_with("sad") && key.ends_with("_channels") => {
                channels = channels.max(
                    value.parse::<u16>().ok().filter(|v| (1..=8).contains(v)),
                );
            }
            _ => {}
        }
    }
    if valid && connected { channels } else { None }
}

fn device(
    ceiling: (u32, u32),
    table: [[u32; 3]; 4],
    hdr: bool,
    speakers: Option<u16>,
) -> FilmDevice {
    let codecs = [
        (
            "h264",
            8,
            &["Baseline", "Constrained Baseline", "Main", "High"][..],
        ),
        ("hevc", 10, &["Main", "Main 10"][..]),
        ("av1", 10, &["Main"][..]),
        ("vp9", 10, &["Profile 0", "Profile 2"][..]),
    ];
    let video: Vec<_> = codecs
        .into_iter()
        .zip(table)
        .filter_map(|((codec, bit_depth, profiles), [w, h, rate])| {
            if w == 0 || h == 0 || rate == 0 {
                return None;
            }
            let fps = rate.min(if codec == "hevc" { 120 } else { 60 });
            Some(FilmVideoSupport {
                codec: codec.into(),
                profiles: profiles.iter().copied().map(str::to_owned).collect(),
                tags: vec![],
                max_width: w.min(4096).min(ceiling.0),
                max_height: h.min(2304).min(ceiling.1),
                max_frame_rate: Some(f64::from(fps)),
                frame_rate_limit: Some(fps),
                // The hardware table provides no transport bit rate. Bandwidth is
                // negotiated separately with the server for the current connection.
                max_bit_rate: None,
                bit_depth,
                chroma: vec![FilmChroma::C420],
                dolby_vision: if hdr && codec == "hevc" {
                    vec![5, 7, 8]
                } else {
                    vec![]
                },
            })
        })
        .collect();
    let audio: Vec<_> = [("aac", 2), ("ac3", 6), ("eac3", 8)]
        .into_iter()
        .map(|(codec, max_channels)| FilmAudioSupport {
            codec: codec.into(),
            max_channels,
            passthrough: false,
        })
        .collect();
    let stream = FilmStreamSupport {
        video: video.iter().map(|v| v.codec.clone()).collect(),
        audio: audio.iter().map(|a| a.codec.clone()).collect(),
        audio_tracks: true,
        subtitles: false,
        adaptive: false,
    };
    let player = FilmPlayer {
        name: PLAYER.into(),
        containers: ["matroska", "mp4", "mpegts", "m2ts", "flv", "ogg"]
            .map(str::to_owned)
            .into(),
        video,
        audio,
        subtitles: [
            "subrip",
            "ass",
            "ssa",
            "mov_text",
            "webvtt",
            "hdmv_pgs_subtitle",
            "dvd_subtitle",
            "dvb_subtitle",
        ]
        .map(str::to_owned)
        .into(),
        subtitle_files: vec![FilmSubtitleFormat::Ass, FilmSubtitleFormat::Srt],
        hdr: if hdr {
            vec![FilmHdr::Hdr10, FilmHdr::Hlg, FilmHdr::DolbyVision]
        } else {
            vec![]
        },
        tone_maps: vec![],
        deinterlaces: true,
        stream: Some(stream),
    };
    FilmDevice {
        players: vec![player],
        screen: FilmScreen {
            width: 3840,
            height: 2160,
        },
        audio_channels: speakers.unwrap_or(6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const C6H: [[u32; 3]; 4] = [
        [4096, 2304, 60],
        [4096, 2304, 120],
        [4096, 2304, 60],
        [4096, 2304, 60],
    ];

    #[test]
    fn measured_device_is_the_planners_input() {
        let expected: FilmDevice = serde_json::from_str(include_str!(
            "../../../ferrex-model/tests/fixtures/webos-26.json"
        ))
        .unwrap();
        assert_eq!(device(SIZES[0], C6H, true, None), expected);
    }
    #[test]
    fn refusals_and_smaller_panels_narrow_the_report() {
        let mut table = C6H;
        table[2] = [0; 3];
        let d = device((1920, 1080), table, false, Some(2));
        assert_eq!(d.audio_channels, 2);
        let p = &d.players[0];
        assert!(p.hdr.is_empty());
        assert_eq!(p.video.len(), 3);
        assert!(p.video.iter().all(|v| v.max_width <= 1920
            && v.max_height <= 1080
            && v.dolby_vision.is_empty()));
        assert_eq!(p.stream.as_ref().unwrap().video, ["h264", "hevc", "vp9"]);
    }
    #[test]
    fn only_a_valid_connected_receiver_describes_sound() {
        assert_eq!(
            speakers("monitor_present 1\neld_valid 0\nsad0_channels 8"),
            None
        );
        assert_eq!(
            speakers("monitor_present 0\neld_valid 1\nsad0_channels 8"),
            None
        );
        assert_eq!(
            speakers(
                "monitor_present 1\neld_valid 1\nsad0_channels 2\nsad1_channels 6\nsad2_channels 12"
            ),
            Some(6)
        );
    }
}
