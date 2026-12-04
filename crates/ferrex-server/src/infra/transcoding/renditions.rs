//! Audio variants use ordinary HLS rendition groups so native track controls work.
use super::probe::Description;
use ferrex_model::playback_plan::{Capabilities, Operation, Plan, Refusal};

/// Negotiate against the actual selected rendition, including speaker layout
/// and sample rate that the portable version-1 capability model cannot express.
/// Keep this check shared by the plan endpoint and session admission.
pub fn negotiate(
    description: &Description,
    capabilities: &Capabilities,
    encoders: &[Operation],
) -> Result<Plan, Refusal> {
    let plan = ferrex_model::playback_plan::negotiate(
        &description.selected,
        capabilities,
        true,
        encoders,
    )?;
    if !plan.direct && description.audio_index.is_some() {
        let selected = audio(description, capabilities)
            .into_iter()
            .find(|track| track.default)
            .ok_or(Refusal::NoAudioFormat)?;
        if selected.operation != plan.audio {
            return Err(Refusal::NoAudioFormat);
        }
    }
    Ok(plan)
}

#[derive(Debug, Clone)]
pub struct Audio {
    pub index: u32,
    pub sample_rate: u32,
    pub priming_seconds: f64,
    pub segments: Vec<super::timeline::Segment>,
    pub operation: Operation,
    pub channels: u16,
    pub language: Option<String>,
    pub title: String,
    pub default: bool,
}
pub fn audio(
    description: &Description,
    capabilities: &Capabilities,
) -> Vec<Audio> {
    if description.audio_index.is_none() {
        return vec![];
    }
    description
        .tracks
        .iter()
        .filter_map(|track| {
            if track.kind != "audio" {
                return None;
            }
            let channels = track.channels?;
            let rate = track.sample_rate?;
            if ![
                8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000,
                64000, 88200, 96000,
            ]
            .contains(&rate)
            {
                return None;
            }
            if channels > 2
                && track
                    .channel_layout
                    .as_deref()
                    .is_none_or(|layout| layout == "unknown")
            {
                return None;
            }
            if channels == 0
                || channels > capabilities.max_audio_channels
                || channels > 8
            {
                return None;
            }
            let operation =
                if matches!(track.codec.as_str(), "aac" | "ac3" | "eac3")
                    && capabilities.audio.contains(&track.codec)
                {
                    Operation::Copy
                } else if capabilities.audio.iter().any(|c| c == "aac")
                    && matches!(
                        (channels, track.channel_layout.as_deref()),
                        (1, None | Some("mono"))
                            | (2, None | Some("stereo"))
                            | (6, Some("5.1"))
                    )
                {
                    // Other multichannel layouts require AAC program-config
                    // elements whose speaker mapping is not reliably retained by
                    // native decoders. Refuse instead of relabeling or downmixing.
                    Operation::Aac
                } else {
                    return None;
                };
            Some(Audio {
                index: track.index,
                sample_rate: rate,
                priming_seconds: 0.0,
                segments: vec![],
                operation,
                channels,
                language: track.language.clone(),
                title: track
                    .title
                    .clone()
                    .unwrap_or_else(|| format!("Audio {}", track.index)),
                default: Some(track.index) == description.audio_index,
            })
        })
        .collect()
}
/// HLS quoted strings cannot contain quotes, CR or LF. Limit source metadata too.
pub fn quoted(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\\')
        .take(100)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_aac_speaker_mapping_is_refused_but_passthrough_is_retained() {
        let description = super::super::probe::parse(serde_json::json!({
            "format":{"duration":"18","format_name":"mp4"},
            "streams":[
                {"index":0,"codec_type":"video","codec_name":"h264","profile":"High","pix_fmt":"yuv420p","width":640,"height":360,"avg_frame_rate":"24/1"},
                {"index":1,"codec_type":"audio","codec_name":"ac3","channels":6,"sample_rate":"48000","channel_layout":"5.1(side)"}
            ]
        }), &Default::default()).unwrap();
        let mut client = Capabilities {
            version: 1,
            containers: vec![],
            video: vec![],
            audio: vec!["aac".into()],
            max_audio_channels: 8,
            subtitles: vec![],
            hls_fmp4: true,
        };
        assert!(audio(&description, &client).is_empty());
        client.audio.push("ac3".into());
        assert_eq!(audio(&description, &client)[0].operation, Operation::Copy);
        let mut standard = description;
        standard.tracks[1].channel_layout = Some("5.1".into());
        client.audio = vec!["aac".into()];
        assert_eq!(audio(&standard, &client)[0].operation, Operation::Aac);
    }
}

#[cfg(test)]
mod negotiation_tests {
    use super::*;
    use ferrex_model::playback_plan::VideoSupport;

    #[test]
    fn selected_audio_refusal_precedes_worker_start_without_hiding_alternates()
    {
        let mut source = super::super::probe::parse(serde_json::json!({
            "format":{"duration":"18","format_name":"matroska"},
            "streams":[
                {"index":0,"codec_type":"video","codec_name":"h264","profile":"High","pix_fmt":"yuv420p","width":640,"height":360,"avg_frame_rate":"24/1"},
                {"index":1,"codec_type":"audio","codec_name":"flac","channels":6,"sample_rate":"48000","channel_layout":"5.1(side)"},
                {"index":2,"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000","channel_layout":"stereo"}
            ]
        }), &Default::default()).unwrap();
        let mut client = Capabilities {
            version: 1,
            containers: vec![],
            video: vec![VideoSupport {
                codec: "h264".into(),
                profiles: vec!["High".into()],
                max_width: 1920,
                max_height: 1080,
                max_bit_depth: 8,
                hdr: false,
            }],
            audio: vec!["aac".into()],
            max_audio_channels: 8,
            subtitles: vec![],
            hls_fmp4: true,
        };
        assert_eq!(
            negotiate(&source, &client, &[]),
            Err(Refusal::NoAudioFormat)
        );
        // A playable alternate must not silently replace the explicitly selected track.
        assert_eq!(audio(&source, &client).len(), 1);
        source.tracks[1].channel_layout = Some("5.1".into());
        assert_eq!(
            negotiate(&source, &client, &[]).unwrap().audio,
            Operation::Aac
        );
        source.tracks[1].sample_rate = Some(192000);
        assert_eq!(
            negotiate(&source, &client, &[]),
            Err(Refusal::NoAudioFormat)
        );
        // Existing local-decoder clients can still direct-play this source.
        client.containers.push("matroska".into());
        client.containers.push("mkv".into());
        client.audio.push("flac".into());
        assert!(negotiate(&source, &client, &[]).unwrap().direct);
    }
}
