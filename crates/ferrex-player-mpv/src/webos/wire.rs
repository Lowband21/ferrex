//! LG BUFFERSTREAM declarations and access-unit framing. Time on this
//! interface is in nanoseconds from the current decoder's random access point.
use super::{Error, Stream};
use crate::packet::Format;
use serde_json::{Value, json};
use std::ffi::CString;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Picture {
    pub codec: &'static str,
    pub size: (u32, u32),
    fps: (u32, u32),
    pub signal: super::hdr::Signal,
    inspect: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sound {
    pub codec: &'static str,
    rate: u32,
    channels: u32,
    aac: Option<Aac>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Aac {
    profile: u8,
    index: u8,
    layout: u8,
}

const RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000,
    11025, 8000, 7350,
];

impl Aac {
    fn from(f: Format<'_>) -> Option<Self> {
        let (profile, index, layout) = if let [a, b, ..] = f.extra {
            // AudioSpecificConfig in an MP4 or Matroska track.
            (a >> 3, ((a & 7) << 1) | (b >> 7), (b >> 3) & 15)
        } else {
            let index = RATES.iter().position(|&r| r == f.rate)? as u8;
            (2, index, if f.channels == 8 { 7 } else { f.channels as u8 })
        };
        if !(1..=4).contains(&profile)
            || index as usize >= RATES.len()
            || !(1..=7).contains(&layout)
        {
            return None;
        }
        Some(Self {
            profile,
            index,
            layout,
        })
    }

    fn adts(self, data: &[u8]) -> Result<Vec<u8>, Error> {
        let n = data
            .len()
            .checked_add(7)
            .filter(|&n| n <= 8191)
            .ok_or(Error::Format)?;
        let mut framed = Vec::with_capacity(n);
        framed.extend_from_slice(&[
            0xff,
            0xf1,
            (self.profile - 1) << 6 | self.index << 2 | self.layout >> 2,
            (self.layout & 3) << 6 | (n >> 11) as u8,
            (n >> 3) as u8,
            ((n & 7) as u8) << 5 | 0x1f,
            0xfc,
        ]);
        framed.extend_from_slice(data);
        Ok(framed)
    }
}

impl Picture {
    pub fn from(f: Format<'_>) -> Result<Self, Error> {
        let codec = match f.codec {
            "h264" => "H264",
            "hevc" => "H265",
            "av1" => "AV1",
            "vp9" => "VP9",
            _ => return Err(Error::Format),
        };
        let size = f.size;
        if size.0.max(size.1) > 4096
            || !(1..=2304).contains(&size.0.min(size.1))
        {
            return Err(Error::Format);
        }
        let rate = if f.fps.is_finite() && f.fps > 0. {
            f.fps
        } else {
            24.
        };
        let limit = if codec == "H265" { 120.01 } else { 60.01 };
        if !(0.001..=limit).contains(&rate) {
            return Err(Error::Format);
        }
        let fps = if (rate - rate.round()).abs() < 0.0001 {
            (rate.round() as u32, 1)
        } else {
            ((rate * 1001.).round() as u32, 1001)
        };
        Ok(Self {
            codec,
            size,
            fps,
            signal: super::hdr::Signal::from(f)?,
            inspect: codec == "H265"
                && f.vision.0 == 0
                && matches!(f.transfer, 0 | 2 | 16 | 18),
        })
    }

    pub fn inspect(&mut self, unit: &[u8]) {
        if self.inspect {
            self.signal = self.signal.with_headers(unit);
            self.inspect = false;
        }
    }
}

impl Sound {
    pub fn from(f: Format<'_>) -> Result<Self, Error> {
        let (codec, aac) = match f.codec {
            "aac" => ("AAC", Some(Aac::from(f).ok_or(Error::Format)?)),
            "ac3" => ("AC3", None),
            // "EAC3" accepts the feed but produces no sound on the C6H.
            "eac3" => ("AC3 PLUS", None),
            _ => return Err(Error::Format),
        };
        if !(1..=8).contains(&f.channels) || !(8000..=96000).contains(&f.rate) {
            return Err(Error::Format);
        }
        Ok(Self {
            codec,
            rate: f.rate,
            channels: f.channels,
            aac,
        })
    }

    pub fn frame(self, data: &[u8]) -> Result<Vec<u8>, Error> {
        if let Some(aac) = self.aac {
            // MPEG-TS already carries ADTS. Match the length too, since
            // the sync bits can occur at the start of a raw access unit.
            let framed = data.len() >= 7
                && data[0] == 0xff
                && data[1] & 0xf6 == 0xf0
                && (usize::from(data[3] & 3) << 11
                    | usize::from(data[4]) << 3
                    | usize::from(data[5] >> 5))
                    == data.len();
            if !framed {
                return aac.adts(data);
            }
        }
        Ok(data.to_vec())
    }
}

pub(super) fn load(
    app: &str,
    id: &str,
    video: Option<Picture>,
    audio: Option<Sound>,
) -> Result<CString, Error> {
    if video.is_none() && audio.is_none() {
        return Err(Error::Format);
    }
    let mut contents = json!({"provider":"Ferrex","format":"RAW","codec":{},
        "esInfo":{"seperatedPTS":true,"adaptiveResolution":true,"pauseAtDecodeTime":false,"ptsToDecode":0}});
    if let Some(v) = video {
        v.signal.declare(&mut contents);
        contents["codec"]["video"] = json!(v.codec);
        let es = &mut contents["esInfo"];
        es["videoWidth"] = json!(v.size.0);
        es["videoHeight"] = json!(v.size.1);
        es["videoFpsValue"] = json!(v.fps.0);
        es["videoFpsScale"] = json!(v.fps.1);
    }
    if let Some(a) = audio {
        contents["codec"]["audio"] = json!(a.codec);
        if let Some(adts) = a.aac {
            contents["aacInfo"] = json!({
                "channels":a.channels, "format":"adts",
                "profile":adts.profile, "frequency":if a.rate.is_multiple_of(1000) {json!(a.rate/1000)} else {json!(a.rate as f64/1000.)},
            });
        }
    }
    let (w, h, rate) = video.map_or((0, 0, 0), |v| {
        (v.size.0, v.size.1, v.fps.0.div_ceil(v.fps.1))
    });
    let payload = json!({"args":[{"mediaTransportType":"BUFFERSTREAM","option":{
        "appId":app,"windowId":id,"queryPosition":false,"needAudio":audio.is_some(),
        "transmission":{"contentsType":"LIVE"},
        "externalStreamingInfo":{
            "contents":contents,"streamQualityInfo":true,"restartStreaming":false,
            "totalStreamSize":256,"bufferingCtrInfo":{
                "preBufferByte":0,"bufferMinLevel":0,"bufferMaxLevel":0,
                "qBufferLevelAudio":0,"qBufferLevelVideo":0,
                "srcBufferLevelAudio":{"minimum":0,"maximum":524288},
                "srcBufferLevelVideo":{"minimum":0,"maximum":6291456}
            }
        },
        "adaptiveStreaming":{"audioOnly":video.is_none(),"maxWidth":w.max(3840),"maxHeight":h.max(2160),"maxFrameRate":rate.max(60)}
    }}]});
    CString::new(payload.to_string()).map_err(|_| Error::Format)
}

pub(super) fn feed(stream: Stream, nanos: u64, data: &[u8]) -> CString {
    let kind = match stream {
        Stream::Video => 1,
        Stream::Audio => 2,
    };
    // The decoder expects a hexadecimal pointer as a JSON string.
    CString::new(format!(
        r#"{{"pts":{nanos},"esData":{kind},"bufferSize":{},"bufferAddr":"{:p}"}}"#,
        data.len(),data.as_ptr()
    )).expect("numeric JSON")
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply {
    Ok,
    Full,
    Starting,
}
pub(super) fn reply(bytes: &[u8]) -> Option<Reply> {
    let value = serde_json::from_slice::<Value>(bytes).ok();
    let word = if let Some(ref value) = value {
        value.as_str().or_else(|| {
            ["status", "result", "returnValue"]
                .iter()
                .find_map(|key| value[key].as_str())
        })?
    } else {
        std::str::from_utf8(bytes).ok()?
    };
    Some(match word {
        "Ok" => Reply::Ok,
        "BufferFull" | "Pending" => Reply::Full,
        "NotReady" | "NotLoaded" | "InvalidState" => Reply::Starting,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture<'a>(codec: &'a str) -> Format<'a> {
        Format {
            codec,
            extra: &[],
            size: (3840, 2160),
            fps: 24000. / 1001.,
            rate: 48000,
            channels: 2,
            primaries: 2,
            transfer: 2,
            matrix: 2,
            vision: (0, 0),
            full_range: false,
            mastering: Default::default(),
        }
    }
    #[test]
    fn capabilities_and_fractional_rates_reach_the_decoder() {
        for (name, id) in [
            ("h264", "H264"),
            ("hevc", "H265"),
            ("av1", "AV1"),
            ("vp9", "VP9"),
        ] {
            let picture = Picture::from(fixture(name)).unwrap();
            for (sound, tag) in
                [("ac3", "AC3"), ("eac3", "AC3 PLUS"), ("aac", "AAC")]
            {
                let audio = Sound::from(fixture(sound)).unwrap();
                let message =
                    load("test", "plane", Some(picture), Some(audio)).unwrap();
                let json: Value =
                    serde_json::from_slice(message.as_bytes()).unwrap();
                let content = &json["args"][0]["option"]["externalStreamingInfo"]
                    ["contents"];
                assert_eq!(content["codec"]["video"], id);
                assert_eq!(content["codec"]["audio"], tag);
                assert_eq!(content["esInfo"]["videoFpsValue"], 24000);
                assert_eq!(content["esInfo"]["videoFpsScale"], 1001);
                assert_eq!(content["esInfo"]["videoHeight"], 2160);
                assert!(content["esInfo"]["seperatedPTS"].as_bool().unwrap());
            }
        }
        assert_eq!(Picture::from(fixture("mpeg2video")), Err(Error::Format));
        assert_eq!(Sound::from(fixture("mp2")), Err(Error::Format));
        assert_eq!(Sound::from(fixture("truehd")), Err(Error::Format));
    }

    #[test]
    fn raw_aac_gets_one_header_and_compressed_dolby_is_untouched() {
        let mut f = fixture("aac");
        f.extra = &[0x11, 0x90];
        let audio = Sound::from(f).unwrap();
        let data = [0x10, 0x20, 0x30, 0x40];
        let framed = audio.frame(&data).unwrap();
        assert_eq!(&framed[..7], &[0xff, 0xf1, 0x4c, 0x80, 1, 0x7f, 0xfc]);
        assert_eq!(&framed[7..], &data);
        assert_eq!(audio.frame(&framed).unwrap(), framed);
        assert_eq!(audio.frame(&vec![1; 8192]), Err(Error::Format));
        let ddp = Sound::from(fixture("eac3")).unwrap();
        assert_eq!(ddp.frame(&data).unwrap(), data);
    }
    #[test]
    fn feedback_is_closed_to_unknown_codes() {
        assert_eq!(reply(b"Ok"), Some(Reply::Ok));
        assert_eq!(reply(br#"{"status":"BufferFull"}"#), Some(Reply::Full));
        assert_eq!(reply(br#""Pending""#), Some(Reply::Full));
        assert_eq!(reply(br#"{"result":"NotReady"}"#), Some(Reply::Starting));
        assert_eq!(reply(b"Unknown"), None);
        assert_eq!(reply(b"{}"), None);
    }
}
